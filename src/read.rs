//! Streams on their way from a reader.

use crate::Compression;
use crate::deflate::Deflate;
use crate::header::{HeaderParser, corrupt, read_up_to};
use crate::inflate::{CHUNK, Inflate, Outcome, Wrapper};
use crate::wrapper::{Check, Format};
use std::io::{BufRead, BufReader, Error, ErrorKind, Read, Result};

const BUFFER: usize = 32 * 1024;

/// A compressed stream that a reader has.
struct Decoder<R> {
    input: BufReader<R>,
    inflate: Inflate,
}

impl<R: Read> Decoder<R> {
    fn new(r: R, wrapper: Wrapper) -> Decoder<R> {
        Decoder { input: BufReader::with_capacity(BUFFER, r), inflate: Inflate::new(wrapper) }
    }

    /// Decompresses into a buffer. No bytes mean the end of the stream, or that the buffer is empty.
    fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        loop {
            let input = self.input.fill_buf()?;
            let at_end = input.is_empty();
            let (mut read, mut written) = (0, 0);
            let mut outcome;
            loop {
                let (count, ended) = self.inflate.run(&input[read..], into.len() - written);
                let output = self.inflate.output();
                into[written..written + output.len()].copy_from_slice(output);
                read += count;
                written += output.len();
                outcome = ended;
                if outcome != Outcome::More || output.len() < CHUNK || written == into.len() {
                    break;
                }
            }
            self.input.consume(read);
            match outcome {
                Outcome::Corrupt(_) => return Err(Error::new(ErrorKind::InvalidInput, "corrupt deflate stream")),
                Outcome::More if written == 0 && !into.is_empty() => {
                    if at_end {
                        return Err(Error::new(ErrorKind::UnexpectedEof, "incomplete deflate stream"));
                    }
                }
                _ => return Ok(written),
            }
        }
    }
}

enum State {
    Header,
    Body,
    Trailer,
    /// The header was bad. The first read says so.
    Failed(Error),
    End,
}

/// Decompresses the first gzip member that a reader has. What follows it is ignored.
pub struct GzDecoder<R> {
    body: Decoder<R>,
    state: State,
    header: HeaderParser,
    trailer: Vec<u8>,
}

impl<R: Read> GzDecoder<R> {
    /// A decoder that reads from r. It reads the header now.
    pub fn new(r: R) -> GzDecoder<R> {
        let mut body = Decoder::new(r, Wrapper::gzip());
        let mut header = HeaderParser::new();
        let state = match header.parse(&mut body.input) {
            Ok(()) => State::Body,
            Err(error) if error.kind() == ErrorKind::WouldBlock => State::Header,
            Err(error) => State::Failed(error),
        };
        GzDecoder { body, state, header, trailer: Vec::new() }
    }
}

impl<R: Read> Read for GzDecoder<R> {
    fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        loop {
            match std::mem::replace(&mut self.state, State::End) {
                State::Header => {
                    self.state = State::Header;
                    self.header.parse(&mut self.body.input)?;
                    self.state = State::Body;
                }
                State::Body => {
                    self.state = State::Body;
                    if into.is_empty() {
                        return Ok(0);
                    }
                    let count = self.body.read(into)?;
                    if count > 0 {
                        return Ok(count);
                    }
                    self.state = State::Trailer;
                }
                State::Trailer => {
                    self.state = State::Trailer;
                    read_up_to(&mut self.body.input, &mut self.trailer, 8)?;
                    self.state = State::End;
                    if !self.body.inflate.is_trailer(&self.trailer) {
                        return Err(corrupt());
                    }
                }
                State::Failed(error) => return Err(error),
                State::End => return Ok(0),
            }
        }
    }
}

/// Decompresses the zlib stream that a reader has. What follows it is ignored.
pub struct ZlibDecoder<R> {
    inner: Decoder<R>,
}

/// Decompresses the raw deflate stream that a reader has. What follows it is ignored.
pub struct DeflateDecoder<R> {
    inner: Decoder<R>,
}

/// Text that a reader has, to compress.
struct Encoder<R> {
    input: BufReader<R>,
    deflate: Deflate,
    check: Check,
    /// Output that isn't read yet, from done on.
    pending: Vec<u8>,
    done: usize,
    finished: bool,
}

impl<R: Read> Encoder<R> {
    fn new(r: R, format: Format) -> Encoder<R> {
        let (check, header) = format.start();
        Encoder {
            input: BufReader::with_capacity(BUFFER, r),
            deflate: Deflate::new(),
            check,
            pending: header,
            done: 0,
            finished: false,
        }
    }

    fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        while self.done == self.pending.len() && !self.finished && !into.is_empty() {
            self.pending.clear();
            self.done = 0;
            let input = self.input.fill_buf()?;
            let count = input.len();
            if count > 0 {
                self.check.update(input);
                self.deflate.write(input, &mut self.pending);
                self.input.consume(count);
            } else {
                self.deflate.finish(&mut self.pending);
                self.check.finish(&mut self.pending);
                self.finished = true;
            }
        }
        let count = into.len().min(self.pending.len() - self.done);
        into[..count].copy_from_slice(&self.pending[self.done..self.done + count]);
        self.done += count;
        Ok(count)
    }
}

/// Compresses all that a reader has into a zlib stream.
pub struct ZlibEncoder<R> {
    inner: Encoder<R>,
}

/// Compresses all that a reader has into a raw deflate stream.
pub struct DeflateEncoder<R> {
    inner: Encoder<R>,
}

macro_rules! readers {
    ($($Decoder:ident $Encoder:ident $wrapper:expr, $format:expr;)*) => {$(
        impl<R: Read> $Decoder<R> {
            /// A decoder that reads from r.
            pub fn new(r: R) -> $Decoder<R> {
                $Decoder { inner: Decoder::new(r, $wrapper) }
            }
        }

        impl<R: Read> Read for $Decoder<R> {
            fn read(&mut self, into: &mut [u8]) -> Result<usize> {
                self.inner.read(into)
            }
        }

        impl<R: Read> $Encoder<R> {
            /// An encoder that reads from r.
            pub fn new(r: R, _level: Compression) -> $Encoder<R> {
                $Encoder { inner: Encoder::new(r, $format) }
            }
        }

        impl<R: Read> Read for $Encoder<R> {
            fn read(&mut self, into: &mut [u8]) -> Result<usize> {
                self.inner.read(into)
            }
        }
    )*};
}

readers! {
    ZlibDecoder ZlibEncoder Wrapper::zlib(), Format::Zlib;
    DeflateDecoder DeflateEncoder Wrapper::Raw, Format::Raw;
}
