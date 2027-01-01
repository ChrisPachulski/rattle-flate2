// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// From zstream-rt, commit 4f65d5d5 (Apache-2.0). Changed for rattle_flate2: crate names, entitle, drive.
//! An encoder of the gzip (RFC 1952) and the zlib format (RFC 1950) that takes its input and gives its output in parts.
//!
//! It writes one gzip member or one zlib stream: a header, what `Deflate` gives, and a trailer.
//! In contracts an `Encoder` stands for what it may have taken and given so far, as `Deflate` does. After `Done`, the
//! reference decoder gives back what it took.

use crate::twin::shim::Zeroed;
use crate::twin::adler32::Adler32;
use crate::twin::bytes::put;
use crate::twin::crc32::Crc32;
use crate::twin::zdeflate::Deflate;

pub use crate::twin::zdeflate::{Ask, Progress, Status};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// It names no system, and a file and a time only after `describe`.
    Gzip,
    Zlib,
}

/// What the end of a stream says of the input so far
pub(crate) enum Sums {
    /// The CRC, and the length modulo 2^32
    Gzip(Crc32, u32),
    Zlib(Adler32),
}

/// The most bytes of a trailer
const TAIL: usize = 8;

pub struct Encoder {
    format: Format,
    body: Deflate,
    sums: Sums,
    // The header, which has `long` bytes, and once the body is over the trailer. Those from `sent` on are to be handed out.
    edge: Vec<u8>,
    long: usize,
    sent: usize,
    is_over: bool,
}

impl Encoder {
    /// Level 1 is the fastest. Those from 6 to 10 take longer and usually give fewer bytes. 0 is the same as 1, those from 2
    /// to 5 as 6, and higher ones as 10.
    pub fn new(format: Format, level: u8) -> Encoder
    {
        let mut edge = Vec::with_capacity(18);
        put_header(&mut edge, format);
        let long = edge.len();
        Encoder { format, body: Deflate::new(level), sums: Sums::new(format), edge, long, sent: 0, is_over: false }
    }

    /// Starts a new stream of the same format, in the same memory. The header is again as from `new`.
    pub fn reset(&mut self)
    {
        self.body.reset();
        self.sums = Sums::new(self.format);
        put_header(&mut self.edge, self.format);
        self.long = self.edge.len();
        self.sent = 0;
        self.is_over = false;
    }

    /// Puts a file's name and the time of its last change into the header of a gzip member, before the first `feed`. The
    /// name should be in Latin-1 and without folders, and an empty one is left out. The time is in seconds since 1970, and
    /// 0 stands for none. If the name has a zero byte, which would end it, this changes nothing and returns `false`.
    pub fn describe(&mut self, name: &[u8], time: u32) -> bool
    {
        if name.contains(&0) {
            return false;
        }
        let [a, b, c, d] = time.to_le_bytes();
        let is_named = name.len() > 0;
        self.edge.clear();
        self.edge.extend_from_bytes(&[0x1f, 0x8b, 8, if is_named { 8 } else { 0 }, a, b, c, d, 0, 255]);
        if is_named {
            self.edge.extend_from_bytes(name);
            self.edge.push(0);
        }
        self.long = self.edge.len();
        self.sent = 0;
        true
    }

    /// Chooses all the fields of a gzip header, before the first `feed`. `has` says whether there is an extra field, a name
    /// and a comment. `hint` is XFL, and `system` is OS. If the header can't hold them, because the name or the comment has a
    /// zero byte or the extra field is longer than 65535 bytes, this changes nothing and returns `false`.
    pub fn entitle(
        &mut self,
        has: (bool, bool, bool),
        extra: &[u8],
        name: &[u8],
        comment: &[u8],
        time: u32,
        hint: u8,
        system: u8,
    ) -> bool
    {
        if name.contains(&0) || comment.contains(&0) || extra.len() > 65535 {
            return false;
        }
        let [a, b, c, d] = time.to_le_bytes();
        let size = (extra.len() as u16).to_le_bytes();
        self.edge.clear();
        self.edge.extend_from_bytes(&[0x1f, 0x8b, 8, marks(has.0, has.1, has.2), a, b, c, d, hint, system]);
        put_field(&mut self.edge, has.0, &size, extra);
        put_field(&mut self.edge, has.1, name, &[0]);
        put_field(&mut self.edge, has.2, comment, &[0]);
        self.long = self.edge.len();
        self.sent = 0;
        true
    }

    /// Goes on with the next bytes of the input, until these or the room in `out` run out, and then does what
    /// is asked. After `NeedOutput`, call it again with the rest of the input and the same `ask`. After `Done` it takes nothing
    /// more, until `reset`.
    pub fn feed(&mut self, input: &[u8], out: &mut [u8], ask: Ask) -> Progress
    {
        let (first, is_all) = self.send(out, 0);
        if !is_all {
            return Progress { read: 0, wrote: first, status: Status::NeedOutput };
        }
        if self.is_over {
            return Progress { read: 0, wrote: first, status: Status::Done };
        }
        let part = self.body.feed(input, out.split_at_mut(first).1, ask);
        self.sums.update(input.split_at(part.read).0);
        let (read, wrote) = (part.read, first + part.wrote);
        if !matches!(part.status, Status::Done) {
            return Progress { read, wrote, status: part.status };
        }
        let (tail, len) = self.sums.trailer();
        self.sent = self.edge.len();
        self.edge.extend_from_bytes(tail.split_at(len).0);
        self.is_over = true;
        let (last, is_all) = self.send(out, wrote);
        Progress { read, wrote: wrote + last, status: if is_all { Status::Done } else { Status::NeedOutput } }
    }

    /// Does what `feed` does. But if that only got to the end of a flush that an earlier call had no room for, it goes on
    /// with what this call asks. So after `Ask::End` the stream is over, or `out` is full.
    pub fn drive(&mut self, input: &[u8], out: &mut [u8], ask: Ask) -> Progress
    {
        let first = self.feed(input, out, ask);
        let Status::Flushed = first.status else { return first };
        if first.read == input.len() {
            if !matches!(ask, Ask::End) {
                return first;
            }
        }
        let second = self.feed(input.split_at(first.read).1, out.split_at_mut(first.wrote).1, ask);
        Progress { read: first.read + second.read, wrote: first.wrote + second.wrote, status: second.status }
    }

    /// Hands out the bytes of the header or trailer that are due, as far as `out` has room. Gives how many
    /// that is, and whether it is all.
    fn send(&mut self, out: &mut [u8], wrote: usize) -> (usize, bool)
    {
        let n = (self.edge.len() - self.sent).min(out.len() - wrote);
        put(out, wrote, self.edge.split_at(self.sent).1.split_at(n).0);
        self.sent += n;
        (n, self.sent == self.edge.len())
    }
}

/// FLG, for a header with an extra field, a name and a comment or without
fn marks(extra: bool, name: bool, comment: bool) -> u8
{
    match (extra, name, comment) {
        (false, false, false) => 0,
        (true, false, false) => 4,
        (false, true, false) => 8,
        (true, true, false) => 12,
        (false, false, true) => 16,
        (true, false, true) => 20,
        (false, true, true) => 24,
        (true, true, true) => 28,
    }
}

/// Adds both parts of a field to a header that has it.
fn put_field(edge: &mut Vec<u8>, has: bool, first: &[u8], second: &[u8])
{
    if has {
        edge.extend_from_bytes(first);
        edge.extend_from_bytes(second);
    }
}

/// Makes `edge` the header.
fn put_header(edge: &mut Vec<u8>, format: Format)
{
    edge.clear();
    match format {
        // No flags and no time, and an unknown system
        Format::Gzip => edge.extend_from_bytes(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255]),
        // A window of 32 KiB
        Format::Zlib => edge.extend_from_bytes(&[0x78, 0x9c]),
    }
}

impl Sums {
    fn new(format: Format) -> Sums
    {
        match format {
            Format::Gzip => Sums::Gzip(Crc32::new(), 0),
            Format::Zlib => Sums::Zlib(Adler32::new()),
        }
    }

    fn update(&mut self, bytes: &[u8])
    {
        match self {
            Sums::Gzip(crc, len) => {
                crc.update(bytes);
                *len = len.wrapping_add((bytes.len() % 0x1_0000_0000) as u32);
            }
            Sums::Zlib(sums) => sums.update(bytes),
        }
    }

    /// The trailer, and how long it is
    fn trailer(&mut self) -> ([u8; TAIL], usize)
    {
        match self {
            Sums::Gzip(crc, len) => {
                let ([a, b, c, d], [e, f, g, h]) = (crc.value().to_le_bytes(), len.to_le_bytes());
                ([a, b, c, d, e, f, g, h], 8)
            }
            Sums::Zlib(sums) => {
                let [a, b, c, d] = sums.value().to_be_bytes();
                ([a, b, c, d, 0, 0, 0, 0], 4)
            }
        }
    }
}
