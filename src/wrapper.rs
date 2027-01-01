//! What an encoder writes around a deflate stream.

use crate::adler32::Adler;
use crate::crc32::Crc;
use crate::header::PLAIN;

#[derive(Clone, Copy, Debug)]
pub enum Format {
    Raw,
    Zlib,
    Gzip,
}

/// The checksum of the text so far.
#[derive(Clone, Debug)]
pub enum Check {
    None,
    Adler(Adler),
    Crc(Crc),
}

impl Format {
    /// A new checksum, and the bytes before the stream.
    pub fn start(self) -> (Check, Vec<u8>) {
        match self {
            Format::Raw => (Check::None, Vec::new()),
            // The largest window and the default level.
            Format::Zlib => (Check::Adler(Adler::default()), vec![0x78, 0x9C]),
            Format::Gzip => (Check::Crc(Crc::default()), PLAIN.to_vec()),
        }
    }
}

impl Check {
    pub fn update(&mut self, bytes: &[u8]) {
        match self {
            Check::None => {}
            Check::Adler(adler) => adler.update(bytes),
            Check::Crc(crc) => crc.update(bytes),
        }
    }

    /// Adds the bytes after the stream.
    pub fn finish(&self, out: &mut Vec<u8>) {
        match self {
            Check::None => {}
            Check::Adler(adler) => out.extend_from_slice(&adler.sum().to_be_bytes()),
            Check::Crc(crc) => out.extend_from_slice(&crc.trailer()),
        }
    }
}
