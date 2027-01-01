//! The header of a gzip member.

use crate::engine::{Encoder, Title};
use crate::{Compression, Crc, bufread, read, write};
use std::io::{BufRead, Error, ErrorKind, Read, Result, Write};

const HAS_CHECKSUM: u8 = 1 << 1;
const HAS_EXTRA: u8 = 1 << 2;
const HAS_NAME: u8 = 1 << 3;
const HAS_COMMENT: u8 = 1 << 4;
const RESERVED: u8 = 0b1110_0000;

const MAX_TEXT: usize = 65535;

/// What a header says of a member, apart from its checksum.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GzHeader {
    extra: Option<Vec<u8>>,
    filename: Option<Vec<u8>>,
    comment: Option<Vec<u8>>,
    operating_system: u8,
    mtime: u32,
}

impl GzHeader {
    /// The name, without the zero byte after it.
    pub fn filename(&self) -> Option<&[u8]> {
        self.filename.as_deref()
    }

    pub fn extra(&self) -> Option<&[u8]> {
        self.extra.as_deref()
    }

    /// The comment, without the zero byte after it.
    pub fn comment(&self) -> Option<&[u8]> {
        self.comment.as_deref()
    }

    /// The system's number in RFC 1952. 255 means that it is unknown.
    pub fn operating_system(&self) -> u8 {
        self.operating_system
    }

    /// When the file was changed last, in seconds since 1970. 0 means that there is no time.
    pub fn mtime(&self) -> u32 {
        self.mtime
    }

    /// The same as a time, if there is one.
    pub fn mtime_as_datetime(&self) -> Option<std::time::SystemTime> {
        if self.mtime == 0 {
            None
        } else {
            std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(self.mtime as u64))
        }
    }
}

/// Chooses a header's fields for an encoder.
#[derive(Clone, Debug, Default)]
pub struct GzBuilder {
    extra: Option<Vec<u8>>,
    filename: Option<Vec<u8>>,
    comment: Option<Vec<u8>>,
    operating_system: Option<u8>,
    mtime: u32,
}

impl GzBuilder {
    pub fn new() -> GzBuilder {
        GzBuilder::default()
    }

    /// In seconds since 1970.
    pub fn mtime(mut self, mtime: u32) -> GzBuilder {
        self.mtime = mtime;
        self
    }

    /// The system's number in RFC 1952.
    pub fn operating_system(mut self, os: u8) -> GzBuilder {
        self.operating_system = Some(os);
        self
    }

    /// An encoder of a longer field than 65535 bytes panics.
    pub fn extra<T: Into<Vec<u8>>>(mut self, extra: T) -> GzBuilder {
        self.extra = Some(extra.into());
        self
    }

    /// Panics if there is a zero byte in it.
    pub fn filename<T: Into<Vec<u8>>>(mut self, filename: T) -> GzBuilder {
        self.filename = Some(without_zero(filename.into()));
        self
    }

    /// Panics if there is a zero byte in it.
    pub fn comment<T: Into<Vec<u8>>>(mut self, comment: T) -> GzBuilder {
        self.comment = Some(without_zero(comment.into()));
        self
    }

    /// An encoder that writes to w.
    pub fn write<W: Write>(self, w: W, level: Compression) -> write::GzEncoder<W> {
        write::GzEncoder::with_header(self, w, level)
    }

    /// An encoder that reads from r.
    pub fn read<R: Read>(self, r: R, level: Compression) -> read::GzEncoder<R> {
        read::GzEncoder::with_header(self, r, level)
    }

    /// An encoder that reads from r, which has a buffer.
    pub fn buf_read<R: BufRead>(self, r: R, level: Compression) -> bufread::GzEncoder<R> {
        bufread::GzEncoder::with_header(self, r, level)
    }

    /// The header that it stands for.
    pub(crate) fn into_header(self) -> GzHeader {
        GzHeader {
            extra: self.extra,
            filename: self.filename,
            comment: self.comment,
            operating_system: self.operating_system.unwrap_or(255),
            mtime: self.mtime,
        }
    }

    pub(crate) fn encoder(&self, level: Compression) -> Encoder {
        Encoder::gzip(
            level,
            Title {
                extra: self.extra.as_deref(),
                name: self.filename.as_deref(),
                comment: self.comment.as_deref(),
                time: self.mtime,
                hint: if level.level() >= 9 { 2 } else if level.level() <= 1 { 4 } else { 0 },
                system: self.operating_system.unwrap_or(255),
            },
        )
    }
}

fn without_zero(text: Vec<u8>) -> Vec<u8> {
    assert!(!text.contains(&0), "a zero byte would end the field");
    text
}

pub fn corrupt() -> Error {
    Error::new(ErrorKind::InvalidInput, "corrupt gzip stream does not have a matching checksum")
}

fn bad_header() -> Error {
    Error::new(ErrorKind::InvalidInput, "invalid gzip header")
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Start,
    ExtraLength,
    Extra,
    Name,
    Comment,
    Checksum,
    Complete,
}

/// Reads a header, which may come in pieces.
#[derive(Debug)]
pub struct HeaderParser {
    part: Part,
    flags: u8,
    /// The bytes of the current part.
    bytes: Vec<u8>,
    extra: usize,
    crc: Crc,
    header: GzHeader,
}

/// The bytes that are there, or an error at the end of the input.
fn available<R: BufRead>(r: &mut R) -> Result<&[u8]> {
    let bytes = r.fill_buf()?;
    if bytes.is_empty() { Err(Error::from(ErrorKind::UnexpectedEof)) } else { Ok(bytes) }
}

/// An interrupted read is tried again.
fn unless_interrupted(error: Error) -> Result<()> {
    if error.kind() == ErrorKind::Interrupted { Ok(()) } else { Err(error) }
}

/// Reads until there are this many bytes in all.
pub fn read_up_to<R: BufRead>(r: &mut R, bytes: &mut Vec<u8>, count: usize) -> Result<()> {
    while bytes.len() < count {
        let read = match available(r) {
            Ok(there) => {
                let read = there.len().min(count - bytes.len());
                bytes.extend_from_slice(&there[..read]);
                read
            }
            Err(error) => {
                unless_interrupted(error)?;
                0
            }
        };
        r.consume(read);
    }
    Ok(())
}

impl HeaderParser {
    pub fn new() -> HeaderParser {
        HeaderParser { part: Part::Start, flags: 0, bytes: Vec::new(), extra: 0, crc: Crc::default(), header: GzHeader::default() }
    }

    pub fn is_complete(&self) -> bool {
        self.part == Part::Complete
    }

    /// The header, once it is complete.
    pub fn header(&self) -> Option<&GzHeader> {
        if self.is_complete() { Some(&self.header) } else { None }
    }

    /// Gives the bytes of the part that is over.
    fn next(&mut self, part: Part) -> Vec<u8> {
        self.crc.update(&self.bytes);
        self.part = part;
        std::mem::take(&mut self.bytes)
    }

    /// Reads as much of the header as there is. UnexpectedEof means that it goes on.
    pub fn parse<R: BufRead>(&mut self, r: &mut R) -> Result<()> {
        loop {
            match self.part {
                Part::Start => {
                    read_up_to(r, &mut self.bytes, 10)?;
                    let start = self.bytes.as_slice();
                    if start[0] != 0x1F || start[1] != 0x8B || start[2] != 8 || start[3] & RESERVED != 0 {
                        return Err(bad_header());
                    }
                    self.flags = start[3];
                    self.header.mtime = u32::from_le_bytes([start[4], start[5], start[6], start[7]]);
                    self.header.operating_system = start[9];
                    self.next(Part::ExtraLength);
                }
                Part::ExtraLength => {
                    if self.flags & HAS_EXTRA != 0 {
                        read_up_to(r, &mut self.bytes, 2)?;
                        self.extra = self.bytes[0] as usize | (self.bytes[1] as usize) << 8;
                    }
                    self.next(Part::Extra);
                }
                Part::Extra => {
                    read_up_to(r, &mut self.bytes, self.extra)?;
                    let extra = self.next(Part::Name);
                    if self.flags & HAS_EXTRA != 0 {
                        self.header.extra = Some(extra);
                    }
                }
                Part::Name => {
                    if self.flags & HAS_NAME != 0 {
                        self.read_text(r)?;
                        self.header.filename = Some(self.next_text(Part::Comment));
                    }
                    self.part = Part::Comment;
                }
                Part::Comment => {
                    if self.flags & HAS_COMMENT != 0 {
                        self.read_text(r)?;
                        self.header.comment = Some(self.next_text(Part::Checksum));
                    }
                    self.part = Part::Checksum;
                }
                Part::Checksum => {
                    if self.flags & HAS_CHECKSUM != 0 {
                        read_up_to(r, &mut self.bytes, 2)?;
                        let sum = self.crc.sum().to_le_bytes();
                        if self.bytes[..2] != sum[..2] {
                            return Err(corrupt());
                        }
                    }
                    self.part = Part::Complete;
                }
                Part::Complete => return Ok(()),
            }
        }
    }

    /// The same without the zero byte at the end.
    fn next_text(&mut self, part: Part) -> Vec<u8> {
        let mut text = self.next(part);
        text.pop();
        text
    }

    /// Reads up to a zero byte, and takes that too.
    fn read_text<R: BufRead>(&mut self, r: &mut R) -> Result<()> {
        loop {
            let there = match available(r) {
                Ok(there) => there,
                Err(error) => {
                    unless_interrupted(error)?;
                    continue;
                }
            };
            let end = there.iter().position(|b| *b == 0);
            let len = end.unwrap_or(there.len());
            let left = MAX_TEXT - self.bytes.len();
            if len > left {
                // The byte that is too many is read, but no more.
                self.bytes.extend_from_slice(&there[..left]);
                r.consume(left + 1);
                return Err(Error::new(ErrorKind::InvalidInput, "gzip header field too long"));
            }
            let read = if end.is_some() { len + 1 } else { len };
            self.bytes.extend_from_slice(&there[..read]);
            r.consume(read);
            if end.is_some() {
                return Ok(());
            }
        }
    }
}