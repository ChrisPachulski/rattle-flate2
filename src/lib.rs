//! Reads and writes gzip, zlib and raw deflate, with the names and behaviour of the flate2 crate.
//!
//! The readers and writers are in read and in write. There is no choice of level, and no Compress and Decompress.

mod adler32;
mod bits;
mod crc32;
mod deflate;
mod header;
mod huffman;
mod inflate;
pub mod read;
mod wrapper;
pub mod write;

/// How hard to compress. There is only the default, flate2's level 6.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Compression(());

#[cfg(test)]
mod tests;
