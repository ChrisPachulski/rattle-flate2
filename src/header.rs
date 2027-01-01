//! The header of a gzip member.

use crate::crc32::Crc;
use std::io::{BufRead, Error, ErrorKind, Result};

const HAS_CHECKSUM: u8 = 1 << 1;
const HAS_EXTRA: u8 = 1 << 2;
const HAS_NAME: u8 = 1 << 3;
const HAS_COMMENT: u8 = 1 << 4;
const RESERVED: u8 = 0b1110_0000;

const MAX_TEXT: usize = 65535;

/// No time, an unknown system, and nothing optional.
pub const PLAIN: [u8; 10] = [0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 0xFF];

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
#[derive(Clone, Debug)]
pub struct HeaderParser {
    part: Part,
    flags: u8,
    /// The bytes of the current part. A name or a comment only has their number.
    bytes: Vec<u8>,
    extra: usize,
    text: usize,
    crc: Crc,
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
        HeaderParser { part: Part::Start, flags: 0, bytes: Vec::new(), extra: 0, text: 0, crc: Crc::default() }
    }

    pub fn is_complete(&self) -> bool {
        self.part == Part::Complete
    }

    fn next(&mut self, part: Part) {
        self.crc.update(&self.bytes);
        self.bytes.clear();
        self.text = 0;
        self.part = part;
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
                    self.next(Part::Name);
                }
                Part::Name => {
                    if self.flags & HAS_NAME != 0 {
                        self.skip_text(r)?;
                    }
                    self.next(Part::Comment);
                }
                Part::Comment => {
                    if self.flags & HAS_COMMENT != 0 {
                        self.skip_text(r)?;
                    }
                    self.next(Part::Checksum);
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

    /// Reads up to a zero byte.
    fn skip_text<R: BufRead>(&mut self, r: &mut R) -> Result<()> {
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
            if len > MAX_TEXT - self.text {
                // The byte that is too many is read, but no more.
                let read = MAX_TEXT - self.text + 1;
                self.crc.update(&there[..read - 1]);
                self.text = MAX_TEXT;
                r.consume(read);
                return Err(Error::new(ErrorKind::InvalidInput, "gzip header field too long"));
            }
            self.text += len;
            let read = if end.is_some() { len + 1 } else { len };
            self.crc.update(&there[..read]);
            r.consume(read);
            if end.is_some() {
                return Ok(());
            }
        }
    }
}
