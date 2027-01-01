// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// From zstream-rt, commit 4f65d5d5 (Apache-2.0). Changed for rattle_flate2: crate names.
//! A gzip decoder (RFC 1952) that can stop anywhere and go on later. A file may have many members.
//!
//! In contracts a `Gunzip` is a function: it maps the bytes that are still to come, up to the end of the file, to
//! the output that is still to come. A new one is `specs.gunzip`.

use crate::twin::crc32::Crc32;
use crate::twin::zinflate::{Inflate, Status as Stop};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// All of the input is taken, and all that it decodes to so far is written. If the file ends here,
    /// `is_complete` says whether it is whole.
    NeedInput,
    /// All of `out` is written, and there may be more.
    NeedOutput,
    /// The file is malformed.
    Invalid,
    /// The checksum or the length at the end of a member isn't that of its output.
    /// All before it was well formed, but may be damaged as well as this.
    Mismatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// How many bytes of the input it took
    pub read: usize,
    /// How many bytes of the output it wrote
    pub wrote: usize,
    pub status: Status,
}

/// What the next byte is.
#[derive(Clone, Copy)]
pub enum Mode {
    /// Byte `.0` of the ten that every header has. If that is 0 and `.1`, the file may end here.
    Fixed(usize, bool),
    ExtraLow,
    /// The high byte of the extra field's length, after the low one
    ExtraHigh(usize),
    /// One of so many bytes of the extra field
    Extra(usize),
    Name,
    Comment,
    /// Byte `.0` of the header's checksum
    HeaderCrc(usize),
    Body,
    /// Byte `.0` of the output's checksum and length
    Trailer(usize),
    Bad,
    /// Bad, and only the output's checksum or length was wrong
    Wrong,
}

const EXTRA: u8 = 4;
const NAME: u8 = 8;
const COMMENT: u8 = 16;
const HEADER_CRC: u8 = 2;

pub struct State {
    mode: Mode,
    flags: u8,
    /// Of the header so far, or of the member's output so far
    crc: Crc32,
    /// The length of the member's output so far, modulo 2^32
    size: u32,
    body: Inflate,
}

pub struct Gunzip {
    state: State,
}

impl Gunzip {
    pub fn new() -> Gunzip
    {
        Gunzip {
            state: State {
                mode: Mode::Fixed(0, false),
                flags: 0,
                crc: Crc32::new(),
                size: 0,
                body: Inflate::new(),
            },
        }
    }

    /// Starts a new file, in the same memory.
    pub fn reset(&mut self)
    {
        self.state.mode = Mode::Fixed(0, false);
        self.state.flags = 0;
        self.state.crc = Crc32::new();
    }

    /// Whether the file may end here.
    pub fn is_complete(&self) -> bool
    {
        match self.state.mode {
            Mode::Fixed(0, any) => any,
            _ => false,
        }
    }

    /// Goes on with the next bytes of the file, until these, the room in `out` or a valid file runs out.
    pub fn feed(&mut self, input: &[u8], out: &mut [u8]) -> Progress
    {
        self.state.feed(input, out)
    }
}

impl State {
    fn feed(&mut self, input: &[u8], out: &mut [u8]) -> Progress
    {
        let (mut read, mut wrote) = (0, 0);
        'parts: loop {
            let status = match self.mode {
                Mode::Bad => Status::Invalid,
                Mode::Wrong => Status::Mismatch,
                Mode::Body => {
                    let part = self.body.feed(input.split_at(read).1, out.split_at_mut(wrote).1);
                    let written = out.split_at(wrote).1.split_at(part.wrote).0;
                    self.crc.update(written);
                    self.size = self.size.wrapping_add((part.wrote % 0x1_0000_0000) as u32);
                    read += part.read;
                    wrote += part.wrote;
                    match part.status {
                        Stop::NeedInput => Status::NeedInput,
                        Stop::NeedOutput => Status::NeedOutput,
                        Stop::Done => {
                            self.mode = Mode::Trailer(0);
                            continue;
                        }
                        Stop::Invalid => {
                            self.mode = Mode::Bad;
                            Status::Invalid
                        }
                    }
                }
                _ => {
                    if read < input.len() {
                        self.byte(input[read]);
                        read += 1;
                        continue;
                    }
                    Status::NeedInput
                }
            };
            return Progress { read, wrote, status };
        }
    }

    /// Takes one byte that isn't a member's body.
    fn byte(&mut self, byte: u8)
    {
        let in_header = match self.mode {
            Mode::HeaderCrc(_) | Mode::Trailer(_) => false,
            _ => true,
        };
        if in_header {
            self.crc.update(&[byte]);
        }
        self.mode = match self.mode {
            Mode::Fixed(at, _) => {
                if at == 3 {
                    self.flags = byte;
                }
                if !fits(at, byte) {
                    Mode::Bad
                } else if at < 9 {
                    Mode::Fixed(at + 1, false)
                } else if has(self.flags, EXTRA) {
                    Mode::ExtraLow
                } else {
                    self.after_extra()
                }
            }
            Mode::ExtraLow => Mode::ExtraHigh(byte as usize),
            Mode::ExtraHigh(low) => {
                let left = low + 256 * byte as usize;
                if left == 0 { self.after_extra() } else { Mode::Extra(left) }
            }
            Mode::Extra(left) => if left == 1 { self.after_extra() } else { Mode::Extra(left - 1) },
            Mode::Name => if byte == 0 { self.after_name() } else { Mode::Name },
            Mode::Comment => if byte == 0 { self.after_comment() } else { Mode::Comment },
            Mode::HeaderCrc(at) => {
                if byte != ((self.crc.value() >> (8 * at)) % 256) as u8 {
                    Mode::Bad
                } else if at == 0 {
                    Mode::HeaderCrc(1)
                } else {
                    self.start_body()
                }
            }
            Mode::Trailer(at) => {
                let number = if at < 4 { self.crc.value() } else { self.size };
                if byte != ((number >> (8 * (at % 4))) % 256) as u8 {
                    Mode::Wrong
                } else if at < 7 {
                    Mode::Trailer(at + 1)
                } else {
                    self.crc = Crc32::new();
                    Mode::Fixed(0, true)
                }
            }
            mode => mode,
        };
    }

    fn after_extra(&mut self) -> Mode
    {
        if has(self.flags, NAME) { Mode::Name } else { self.after_name() }
    }

    fn after_name(&mut self) -> Mode
    {
        if has(self.flags, COMMENT) { Mode::Comment } else { self.after_comment() }
    }

    fn after_comment(&mut self) -> Mode
    {
        if has(self.flags, HEADER_CRC) { Mode::HeaderCrc(0) } else { self.start_body() }
    }

    fn start_body(&mut self) -> Mode
    {
        self.crc = Crc32::new();
        self.size = 0;
        self.body.reset();
        Mode::Body
    }
}

/// Whether `byte` may be byte `at` of a header
fn fits(at: usize, byte: u8) -> bool
{
    match at {
        0 => byte == 0x1f,
        1 => byte == 0x8b,
        2 => byte == 8,
        3 => byte < 32,
        _ => true,
    }
}

/// Whether the bit of the flags with the value `bit` is set
fn has(flags: u8, bit: u8) -> bool
{
    flags / bit % 2 == 1
}
