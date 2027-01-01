//! Compress and Decompress, which go from one buffer to another.

use crate::Compression;
use crate::engine::{Ask, Decoder, Encoder, Outcome, Wrapper};
use std::fmt;
use std::io;

/// What a call of Compress wants after its input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FlushCompress {
    /// Nothing. Some input may be held back, which makes the stream shorter.
    None,
    /// The same as Sync.
    Partial,
    /// All output for the input so far, in whole bytes.
    Sync,
    /// The same as Sync. Later matches may still reach back beyond it, which isn't so in flate2.
    Full,
    /// The end of the stream.
    Finish,
}

/// How a call of Decompress goes about its output. All that the input determines is given in any case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FlushDecompress {
    None,
    Sync,
    /// The stream has to end with this input.
    Finish,
}

/// How a call went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// It got on.
    Ok,
    /// It can't get on without more input or more room.
    BufError,
    /// The stream is over.
    StreamEnd,
}

/// A stream that isn't valid, or that needs a dictionary.
#[derive(Clone, Debug)]
pub struct DecompressError {
    reason: &'static str,
    dictionary: Option<u32>,
}

/// Input for a stream that is over.
#[derive(Clone, Debug)]
pub struct CompressError(());

impl DecompressError {
    /// The checksum of the dictionary that the stream needs, if that is why it failed.
    pub fn needs_dictionary(&self) -> Option<u32> {
        self.dictionary
    }

    pub fn message(&self) -> Option<&str> {
        if self.dictionary.is_some() { None } else { Some(self.reason) }
    }
}

impl CompressError {
    pub fn message(&self) -> Option<&str> {
        Some("stream error")
    }
}

impl fmt::Display for DecompressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "deflate decompression error: {}", self.reason)
    }
}

impl fmt::Display for CompressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "deflate compression error: stream error")
    }
}

impl std::error::Error for DecompressError {}

impl std::error::Error for CompressError {}

impl From<DecompressError> for io::Error {
    fn from(error: DecompressError) -> io::Error {
        io::Error::other(error.to_string())
    }
}

impl From<CompressError> for io::Error {
    fn from(error: CompressError) -> io::Error {
        io::Error::other(error.to_string())
    }
}

/// Lets a call write to the room that a vector has, without making it longer than its capacity.
fn in_room<T>(output: &mut Vec<u8>, call: impl FnOnce(&mut [u8]) -> (usize, T)) -> T {
    let len = output.len();
    output.resize(output.capacity(), 0);
    let (wrote, result) = call(&mut output[len..]);
    output.truncate(len + wrote);
    result
}

/// Compresses from one buffer to another.
pub struct Compress {
    encoder: Encoder,
    finished: bool,
}

impl Compress {
    /// An encoder of a zlib stream, or without zlib_header of raw deflate.
    pub fn new(level: Compression, zlib_header: bool) -> Compress {
        let encoder = if zlib_header { Encoder::zlib(level) } else { Encoder::raw(level) };
        Compress { encoder, finished: false }
    }

    /// The number of bytes taken so far.
    pub fn total_in(&self) -> u64 {
        self.encoder.total_in
    }

    /// The number of bytes given so far.
    pub fn total_out(&self) -> u64 {
        self.encoder.total_out
    }

    /// Starts over with another stream, in the same memory.
    pub fn reset(&mut self) {
        self.encoder.reset();
        self.finished = false;
    }

    /// Compresses as much as there is input and room for. total_in and total_out say how much that was.
    pub fn compress(&mut self, input: &[u8], output: &mut [u8], flush: FlushCompress) -> Result<Status, CompressError> {
        self.step(input, output, flush).1
    }

    /// The same into the room that a vector has. It doesn't grow.
    pub fn compress_vec(&mut self, input: &[u8], output: &mut Vec<u8>, flush: FlushCompress) -> Result<Status, CompressError> {
        in_room(output, |room| self.step(input, room, flush))
    }

    fn step(&mut self, input: &[u8], output: &mut [u8], flush: FlushCompress) -> (usize, Result<Status, CompressError>) {
        let ask = match flush {
            FlushCompress::None => Ask::More,
            FlushCompress::Finish => Ask::End,
            _ => Ask::Flush,
        };
        if self.finished && (ask != Ask::End || !input.is_empty()) {
            return (0, Err(CompressError(())));
        }
        self.finished = self.finished || ask == Ask::End && input.is_empty();
        let (read, wrote, is_done) = self.encoder.run(input, output, ask);
        self.finished = self.finished || ask == Ask::End && read == input.len();
        let status = if ask == Ask::End && is_done {
            Status::StreamEnd
        } else if read == 0 && wrote == 0 {
            Status::BufError
        } else {
            Status::Ok
        };
        (wrote, Ok(status))
    }

    /// The encoder, and whether its stream can't take more text.
    pub(crate) fn into_encoder(self) -> (Encoder, bool) {
        (self.encoder, self.finished)
    }

    pub(crate) fn from_encoder(encoder: Encoder, finished: bool) -> Compress {
        Compress { encoder, finished }
    }
}

impl fmt::Debug for Compress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Compress").field("total_in", &self.total_in()).field("total_out", &self.total_out()).finish_non_exhaustive()
    }
}

/// Decompresses from one buffer to another.
pub struct Decompress {
    decoder: Decoder,
}

impl Decompress {
    /// A decoder of a zlib stream, or without zlib_header of raw deflate.
    pub fn new(zlib_header: bool) -> Decompress {
        Decompress { decoder: Decoder::new(if zlib_header { Wrapper::Zlib } else { Wrapper::Raw }) }
    }

    /// The number of bytes taken so far.
    pub fn total_in(&self) -> u64 {
        self.decoder.total_in
    }

    /// The number of bytes given so far.
    pub fn total_out(&self) -> u64 {
        self.decoder.total_out
    }

    /// Starts over with another stream, in the same memory.
    pub fn reset(&mut self, zlib_header: bool) {
        self.decoder.reset(if zlib_header { Wrapper::Zlib } else { Wrapper::Raw });
    }

    /// Decompresses as much as there is input and room for. total_in and total_out say how much that was.
    pub fn decompress(&mut self, input: &[u8], output: &mut [u8], flush: FlushDecompress) -> Result<Status, DecompressError> {
        self.step(input, output, flush).1
    }

    /// The same into the room that a vector has. It doesn't grow.
    pub fn decompress_vec(&mut self, input: &[u8], output: &mut Vec<u8>, flush: FlushDecompress) -> Result<Status, DecompressError> {
        in_room(output, |room| self.step(input, room, flush))
    }

    fn step(&mut self, input: &[u8], output: &mut [u8], flush: FlushDecompress) -> (usize, Result<Status, DecompressError>) {
        let (read, wrote, outcome) = self.decoder.run(input, output);
        let result = match outcome {
            Outcome::End => Ok(Status::StreamEnd),
            Outcome::More if read == 0 && wrote == 0 || flush == FlushDecompress::Finish => Ok(Status::BufError),
            Outcome::More => Ok(Status::Ok),
            Outcome::Corrupt(reason) => Err(DecompressError { reason, dictionary: self.decoder.dictionary() }),
        };
        (wrote, result)
    }

    pub(crate) fn into_decoder(self) -> Decoder {
        self.decoder
    }

    pub(crate) fn from_decoder(decoder: Decoder) -> Decompress {
        Decompress { decoder }
    }
}

impl fmt::Debug for Decompress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decompress").field("total_in", &self.total_in()).field("total_out", &self.total_out()).finish_non_exhaustive()
    }
}
