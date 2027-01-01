//! Whole buffers in one call. Under Rattle it is proved that gunzip gives back what gzip took.

#[cfg(not(feature = "rattle"))]
use crate::twin::{whole as flate2_whole, zencode as flate2_zencode};

use crate::Compression;
use flate2_zencode::Format;

fn number(level: Compression) -> u8 {
    level.level().min(10) as u8
}

/// Compresses a text into one gzip member, with no name and no time.
pub fn gzip(text: &[u8], level: Compression) -> Vec<u8> {
    flate2_whole::compress(Format::Gzip, text, number(level))
}

/// Compresses a text into one zlib stream.
pub fn zlib(text: &[u8], level: Compression) -> Vec<u8> {
    flate2_whole::compress(Format::Zlib, text, number(level))
}

/// What a gzip file holds, which may have many members. It is None if any of the file isn't valid.
pub fn gunzip(file: &[u8]) -> Option<Vec<u8>> {
    flate2_whole::decompress(file)
}
