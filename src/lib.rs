//! Reads and writes gzip, zlib and raw deflate, with the names and behaviour of the flate2 crate.
//!
//! The readers and writers are in read, bufread and write. Compress and Decompress go from one buffer to another, and
//! whole has one call for all of a text.

pub mod bufread;
mod crc;
mod engine;
mod gz;
mod mem;
pub mod read;
#[cfg(not(feature = "rattle"))]
mod twin;
pub mod whole;
pub mod write;

pub use crc::{Crc, CrcReader, CrcWriter};
pub use gz::{GzBuilder, GzHeader};
pub use mem::{Compress, CompressError, Decompress, DecompressError, FlushCompress, FlushDecompress, Status};

/// How hard to compress, from 0 to 10. Flate2's levels end at 9.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Compression(u32);

impl Compression {
    /// Levels above 10 are the same as 10.
    pub const fn new(level: u32) -> Compression {
        Compression(level)
    }

    /// Level 0, which only stores.
    pub const fn none() -> Compression {
        Compression(0)
    }

    /// Level 1.
    pub const fn fast() -> Compression {
        Compression(1)
    }

    /// Level 9.
    pub const fn best() -> Compression {
        Compression(9)
    }

    pub fn level(&self) -> u32 {
        self.0
    }
}

impl Default for Compression {
    /// Level 6.
    fn default() -> Compression {
        Compression(6)
    }
}

#[cfg(test)]
mod tests;
