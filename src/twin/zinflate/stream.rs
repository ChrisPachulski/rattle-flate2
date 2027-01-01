// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// From zstream-rt, commit 4f65d5d5 (Apache-2.0). Changed for rattle_flate2: crate names, fault and what goes with it.
//! The decoder with its window, from which the output is handed out. While nothing before `out` can be reached, `out`
//! itself is the window.

use crate::twin::shim::Zeroed;
use crate::twin::bytes::put;
use crate::twin::common::Code;
use crate::twin::zinflate::bits::Bits;
use crate::twin::zinflate::decode::{Fault, Flow, MOST, Mode, NEXT, PART, SMALL, State, WINDOW};
use crate::twin::symbols::Tables;

/// How far back a match may reach
const REACH: usize = 1 << 15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// All of the input is taken, and all that it decodes to so far is written. The stream isn't over.
    NeedInput,
    /// All of `out` is written, and there may be more.
    NeedOutput,
    /// The stream is over. What was not read isn't part of it.
    Done,
    /// The stream is malformed.
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// How many bytes of the input it took
    pub read: usize,
    /// How many bytes of the output it wrote
    pub wrote: usize,
    pub status: Status,
}

pub struct Inflate {
    state: State,
    window: Vec<u8>,
}

impl Inflate {
    pub fn new() -> Inflate
    {
        Inflate {
            state: State {
                bits: Bits { word: 0, count: 0 },
                mode: Mode::Head,
                last: false,
                tables: Tables::new(),
                given: [0; 19],
                lengths: [0; 316],
                end: 0,
                sent: 0,
                fault: Fault::Nothing,
            },
            window: Vec::new(),
        }
    }

    /// Starts a new stream, in the same memory.
    pub fn reset(&mut self)
    {
        self.state.bits = Bits { word: 0, count: 0 };
        self.state.mode = Mode::Head;
        self.state.end = 0;
        self.state.sent = 0;
        self.state.fault = Fault::Nothing;
    }

    /// After `Status::Invalid`, why. Nothing is proved about this.
    pub fn fault(&self) -> Fault {
        self.state.fault
    }

    /// After `Fault::First`, the lengths of that code, in the order of the header
    pub fn first_lengths(&self) -> &[u8] {
        &self.state.given
    }

    /// After `Fault::Codes`, the lengths of both codes
    pub fn code_lengths(&self) -> &[u8] {
        &self.state.lengths
    }

    /// Goes on with the next bytes of the stream, until these, the room in `out` or the stream runs out.
    pub fn feed(&mut self, input: &[u8], out: &mut [u8]) -> Progress
    {
        self.state.feed(&mut self.window, input, out)
    }
}

impl State {
    fn feed(&mut self, window: &mut Vec<u8>, input: &[u8], out: &mut [u8]) -> Progress
    {
        let mut at = 0;
        let (mut flow, mut wrote) = self.direct(window, input, &mut at, out);
        'turns: loop {
            wrote += self.send(window, out, wrote);
            if self.sent < self.end {
                return Progress { read: at, wrote, status: Status::NeedOutput };
            }
            match flow {
                Flow::Short => return Progress { read: at, wrote, status: Status::NeedInput },
                Flow::Stop => {
                    let status = match self.mode {
                        Mode::Done => Status::Done,
                        _ => Status::Invalid,
                    };
                    return Progress { read: at, wrote, status };
                }
                _ => {}
            }
            wrote += self.pass(window, input, &mut at, out, wrote);
            self.slide(window, MOST);
            flow = self.run(window.as_mut_slice(), PART, input, &mut at);
        }
    }

    /// Decodes straight into `out` for as long as it can, if no output came before, and gives how much that is. The
    /// window gets only what a match can reach, and nothing if the stream stops.
    fn direct(&mut self, window: &mut Vec<u8>, input: &[u8], at: &mut usize, out: &mut [u8]) -> (Flow, usize)
    {
        if self.end > 0 || out.len() < MOST {
            return (Flow::Go, 0);
        }
        let part = out.len();
        let flow = self.run(out, part, input, at);
        let wrote = self.end;
        if let Flow::Stop = flow {
            self.end = 0;
            self.sent = 0;
            return (flow, wrote);
        }
        let kept = wrote.min(REACH);
        if window.len() < kept + MOST {
            *window = Vec::zeroed(size_for(kept + MOST));
        }
        put(window, 0, out.split_at(wrote - kept).1.split_at(kept).0);
        self.end = kept;
        self.sent = kept;
        (flow, wrote)
    }

    /// Hands out what the window has, as far as `out` has room, and gives how much that is.
    fn send(&mut self, window: &[u8], out: &mut [u8], wrote: usize) -> usize
    {
        let n = (self.end - self.sent).min(out.len() - wrote);
        put(out, wrote, window.split_at(self.sent).1.split_at(n).0);
        self.sent += n;
        n
    }

    /// Makes room for `count` bytes in the window, and keeps what a match can reach.
    fn slide(&mut self, window: &mut Vec<u8>, count: usize)
    {
        if window.len() - self.end < count {
            let kept = self.end.min(REACH);
            let from = self.end - kept;
            if window.len() < WINDOW {
                let mut wider = Vec::zeroed(size_for(kept + count));
                put(&mut wider, 0, window.split_at(from).1.split_at(kept).0);
                *window = wider;
            } else {
                window.copy_within(from..self.end, 0);
            }
            self.end = kept;
            self.sent = kept;
        }
    }

    /// Takes stored blocks from the input straight to `out`, and gives how much that is. The window gets only what a match
    /// can reach, and nothing if the stream ends with them.
    fn pass(&mut self, window: &mut Vec<u8>, input: &[u8], at: &mut usize, out: &mut [u8], start: usize) -> usize
    {
        let Mode::Raw(mut left) = self.mode else { return 0 };
        // It can't take more than this, and a small block needs no large window.
        let most = (input.len() - *at).min(out.len() - start).min(REACH).max(MOST);
        self.slide(window, most);
        let mut last = self.last;
        let mut wrote = start;
        'blocks: loop {
            let n = left.min(input.len() - *at).min(out.len() - wrote);
            put(out, wrote, input.split_at(*at).1.split_at(n).0);
            *at += n;
            wrote += n;
            left -= n;
            if left > 0 || last {
                break;
            }
            let Some((next, len)) = stored(input.split_at(*at).1) else { break };
            last = next;
            left = len;
            *at += 5;
        }
        self.last = last;
        self.mode = Mode::Raw(left);
        let kept = if last && left == 0 { 0 } else { (wrote - start).min(REACH) };
        put(window, self.end, out.split_at(wrote - kept).1.split_at(kept).0);
        self.end += kept;
        self.sent = self.end;
        wrote - start
    }

    /// Steps until one can't go on, or until there are `part` bytes to hand out.
    fn run(&mut self, window: &mut [u8], part: usize, input: &[u8], at: &mut usize) -> Flow
    {
        'steps: loop {
            self.bursts(window, part, input, at);
            let flow = self.step(window, input, at);
            let Flow::Go = flow else { return flow };
            if self.end - self.sent >= part {
                return Flow::Go;
            }
        }
    }
}

/// How large a window is made that has to hold `count` bytes
fn size_for(count: usize) -> usize
{
    if count <= SMALL {
        SMALL
    } else if count <= NEXT {
        NEXT
    } else {
        WINDOW
    }
}

/// Whether the stored block that `bytes` start with is the last, and its length. It is `None` if they start with
/// anything else, or are too few.
fn stored(bytes: &[u8]) -> Option<(bool, usize)>
{
    let (head, _) = bytes.split_first_chunk::<5>()?;
    let len = head[1] as usize + 256 * head[2] as usize;
    let check = head[3] as usize + 256 * head[4] as usize;
    if head[0] % 8 < 2 && len + check == 0xffff { Some((head[0] % 2 == 1, len)) } else { None }
}
