//! Streams on their way from a reader that has a buffer. Nothing after a stream's end is taken from it.

use crate::engine::{Ask, Decoder, Encoder, Outcome, Wrapper};
use crate::gz::{GzBuilder, GzHeader, HeaderParser, corrupt, read_up_to};
use crate::{Compress, Compression, Decompress};
use std::fmt;
use std::io::{BufRead, Error, ErrorKind, Read, Result, Write};

/// A compressed stream that a reader has.
struct Source<R> {
    input: R,
    decoder: Decoder,
    /// Whether the decoder took all that the reader had at hand.
    drained: bool,
}

fn corrupt_stream() -> Error {
    Error::new(ErrorKind::InvalidInput, "corrupt deflate stream")
}

impl<R: BufRead> Source<R> {
    fn new(input: R, decoder: Decoder) -> Source<R> {
        Source { input, decoder, drained: false }
    }

    /// Decompresses into a buffer. No bytes mean the end of the stream, or that the buffer is empty.
    fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        loop {
            // Output that is ready doesn't wait for the reader.
            let (at_end, wrote, outcome) = if self.drained && self.decoder.holds() {
                let (_, wrote, outcome) = self.decoder.run(&[], into);
                (false, wrote, outcome)
            } else {
                let input = self.input.fill_buf()?;
                let count = input.len();
                let (read, wrote, outcome) = self.decoder.run(input, into);
                self.drained = read == count;
                self.input.consume(read);
                (count == 0, wrote, outcome)
            };
            match outcome {
                // As in flate2, what this read wrote before the fault is lost.
                Outcome::Corrupt(_) => return Err(corrupt_stream()),
                Outcome::More if wrote == 0 && !into.is_empty() => {
                    if at_end {
                        return Err(Error::new(ErrorKind::UnexpectedEof, "incomplete deflate stream"));
                    }
                }
                _ => return Ok(wrote),
            }
        }
    }
}

enum State {
    Header,
    Body,
    Trailer,
    /// The member is over, and another may follow.
    Between,
    /// The header was bad. The first read says so.
    Failed(Error),
    End,
}

/// The gzip members that a reader has.
struct Members<R> {
    body: Source<R>,
    state: State,
    header: HeaderParser,
    trailer: Vec<u8>,
    is_multi: bool,
}

impl<R: BufRead> Members<R> {
    fn new(r: R, is_multi: bool) -> Members<R> {
        let mut body = Source::new(r, Decoder::new(Wrapper::Gzip));
        let mut header = HeaderParser::new();
        let state = match header.parse(&mut body.input) {
            Ok(()) => State::Body,
            Err(error) if error.kind() == ErrorKind::WouldBlock => State::Header,
            Err(error) => State::Failed(error),
        };
        Members { body, state, header, trailer: Vec::new(), is_multi }
    }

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
                    if !self.body.decoder.is_trailer(&self.trailer) {
                        return Err(corrupt());
                    }
                    if self.is_multi {
                        self.state = State::Between;
                    }
                }
                State::Between => {
                    self.state = State::Between;
                    if self.body.input.fill_buf()?.is_empty() {
                        self.state = State::End;
                    } else {
                        self.body.decoder.reset(Wrapper::Gzip);
                        self.body.drained = false;
                        self.header = HeaderParser::new();
                        self.trailer.clear();
                        self.state = State::Header;
                    }
                }
                State::Failed(error) => return Err(error),
                State::End => return Ok(0),
            }
        }
    }
}

/// Decompresses the first gzip member that a reader has. What follows it is left there.
pub struct GzDecoder<R> {
    inner: Members<R>,
}

/// Decompresses all the gzip members that a reader has, one after the other.
pub struct MultiGzDecoder<R> {
    inner: Members<R>,
}

macro_rules! gz_decoders {
    ($($Type:ident $is_multi:expr;)*) => {$(
        impl<R: BufRead> $Type<R> {
            /// A decoder that reads from r. It reads the header now.
            pub fn new(r: R) -> $Type<R> {
                $Type { inner: Members::new(r, $is_multi) }
            }
        }

        impl<R> $Type<R> {
            /// The header of the current member, once it was read and is good.
            pub fn header(&self) -> Option<&GzHeader> {
                self.inner.header.header()
            }

            pub fn get_ref(&self) -> &R {
                &self.inner.body.input
            }

            /// The reader. Reading from it damages the stream.
            pub fn get_mut(&mut self) -> &mut R {
                &mut self.inner.body.input
            }

            pub fn into_inner(self) -> R {
                self.inner.body.input
            }
        }

        impl<R: BufRead> Read for $Type<R> {
            fn read(&mut self, into: &mut [u8]) -> Result<usize> {
                self.inner.read(into)
            }
        }
    )*};
}

gz_decoders! {
    GzDecoder false;
    MultiGzDecoder true;
}

/// Decompresses the zlib stream that a reader has. What follows it is left there.
pub struct ZlibDecoder<R> {
    inner: Source<R>,
}

/// Decompresses the raw deflate stream that a reader has. What follows it is left there.
pub struct DeflateDecoder<R> {
    inner: Source<R>,
}

/// Text that a reader has, to compress.
struct Text<R> {
    input: R,
    encoder: Encoder,
    /// The stream was ended elsewhere, so there can't be more text.
    ended: bool,
    finished: bool,
}

impl<R: BufRead> Text<R> {
    fn new(input: R, encoder: Encoder) -> Text<R> {
        Text { input, encoder, ended: false, finished: false }
    }

    fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        if into.is_empty() {
            return Ok(0);
        }
        if self.ended && !self.finished {
            if !self.input.fill_buf()?.is_empty() {
                return Err(corrupt_stream());
            }
            self.finished = true;
        }
        loop {
            if self.encoder.holds() || self.finished {
                // What is ready doesn't wait for the reader.
                let ask = if self.finished { Ask::End } else { Ask::More };
                let (_, wrote, _) = self.encoder.run(&[], into, ask);
                if wrote > 0 || self.finished {
                    return Ok(wrote);
                }
            }
            let input = self.input.fill_buf()?;
            self.finished = input.is_empty();
            let ask = if self.finished { Ask::End } else { Ask::More };
            let (read, wrote, _) = self.encoder.run(input, into, ask);
            self.input.consume(read);
            if wrote > 0 {
                return Ok(wrote);
            }
        }
    }
}

/// Compresses all that a reader has into a gzip member.
pub struct GzEncoder<R> {
    inner: Text<R>,
    header: GzHeader,
}

impl<R: BufRead> GzEncoder<R> {
    /// An encoder that reads from r. A GzBuilder makes one with other fields in its header.
    pub fn new(r: R, level: Compression) -> GzEncoder<R> {
        GzBuilder::new().buf_read(r, level)
    }

    pub(crate) fn with_header(builder: GzBuilder, r: R, level: Compression) -> GzEncoder<R> {
        GzEncoder { inner: Text::new(r, builder.encoder(level)), header: builder.into_header() }
    }
}

impl<R> GzEncoder<R> {
    /// The header that it writes.
    pub fn header(&self) -> &GzHeader {
        &self.header
    }

    pub fn get_ref(&self) -> &R {
        &self.inner.input
    }

    /// The reader. Reading from it leaves that out of the stream.
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner.input
    }

    pub fn into_inner(self) -> R {
        self.inner.input
    }
}

impl<R: BufRead> Read for GzEncoder<R> {
    fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        self.inner.read(into)
    }
}

/// Compresses all that a reader has into a zlib stream.
pub struct ZlibEncoder<R> {
    inner: Text<R>,
}

/// Compresses all that a reader has into a raw deflate stream.
pub struct DeflateEncoder<R> {
    inner: Text<R>,
}

macro_rules! readers {
    ($($Decoder:ident $Encoder:ident $wrapper:expr, $encoder:path;)*) => {$(
        impl<R: BufRead> $Decoder<R> {
            /// A decoder that reads from r.
            pub fn new(r: R) -> $Decoder<R> {
                $Decoder { inner: Source::new(r, Decoder::new($wrapper)) }
            }

            /// Goes on with the stream of a Decompress, which has to be for the same format. Reset that first for a new
            /// stream in its memory.
            pub fn new_with_decompress(r: R, decompress: Decompress) -> $Decoder<R> {
                $Decoder { inner: Source::new(r, decompress.into_decoder()) }
            }
        }

        impl<R> $Decoder<R> {
            /// The reader, and the stream as far as it got, with which new_with_decompress can go on.
            pub fn into_parts(self) -> (R, Decompress) {
                (self.inner.input, Decompress::from_decoder(self.inner.decoder))
            }

            /// Starts over with another stream, and gives the reader of the last.
            pub fn reset(&mut self, r: R) -> R {
                self.inner.decoder.reset($wrapper);
                self.inner.drained = false;
                std::mem::replace(&mut self.inner.input, r)
            }

            /// The number of bytes of the stream that were read.
            pub fn total_in(&self) -> u64 {
                self.inner.decoder.total_in
            }

            /// The number of bytes that it has given.
            pub fn total_out(&self) -> u64 {
                self.inner.decoder.total_out
            }
        }

        impl<R: BufRead> $Encoder<R> {
            /// An encoder that reads from r.
            pub fn new(r: R, level: Compression) -> $Encoder<R> {
                $Encoder { inner: Text::new(r, $encoder(level)) }
            }

            /// Goes on with the stream of a Compress, which has to be for the same format. Reset that first for a new
            /// stream in its memory.
            pub fn new_with_compress(r: R, compress: Compress) -> $Encoder<R> {
                let (encoder, ended) = compress.into_encoder();
                $Encoder { inner: Text { input: r, encoder, ended, finished: false } }
            }
        }

        impl<R> $Encoder<R> {
            /// The reader, and the stream as far as it got, with which new_with_compress can go on.
            pub fn into_parts(self) -> (R, Compress) {
                let Text { input, encoder, ended, finished } = self.inner;
                (input, Compress::from_encoder(encoder, ended || finished))
            }

            /// Starts over with another text, and gives the reader of the last.
            pub fn reset(&mut self, r: R) -> R {
                self.inner.encoder.reset();
                (self.inner.ended, self.inner.finished) = (false, false);
                std::mem::replace(&mut self.inner.input, r)
            }

            /// The number of bytes of the text that were read.
            pub fn total_in(&self) -> u64 {
                self.inner.encoder.total_in
            }

            /// The number of bytes of the stream that it has given.
            pub fn total_out(&self) -> u64 {
                self.inner.encoder.total_out
            }
        }

        readers!(@both $Decoder $Encoder);
    )*};
    (@both $($Type:ident)*) => {$(
        impl<R> $Type<R> {
            pub fn get_ref(&self) -> &R {
                &self.inner.input
            }

            /// The reader. Reading from it damages the stream.
            pub fn get_mut(&mut self) -> &mut R {
                &mut self.inner.input
            }

            pub fn into_inner(self) -> R {
                self.inner.input
            }
        }

        impl<R: BufRead> Read for $Type<R> {
            fn read(&mut self, into: &mut [u8]) -> Result<usize> {
                self.inner.read(into)
            }
        }
    )*};
}

readers! {
    ZlibDecoder ZlibEncoder Wrapper::Zlib, Encoder::zlib;
    DeflateDecoder DeflateEncoder Wrapper::Raw, Encoder::raw;
}

/// What is written goes straight to the reader, if that is a writer too.
macro_rules! pass_writes {
    ($($Type:ident)*) => {$(
        impl<R: BufRead + Write> Write for $Type<R> {
            fn write(&mut self, bytes: &[u8]) -> Result<usize> {
                self.get_mut().write(bytes)
            }

            fn flush(&mut self) -> Result<()> {
                self.get_mut().flush()
            }
        }

        impl<R: fmt::Debug> fmt::Debug for $Type<R> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($Type)).field("inner", self.get_ref()).finish_non_exhaustive()
            }
        }
    )*};
}

pass_writes! { GzDecoder MultiGzDecoder GzEncoder ZlibDecoder ZlibEncoder DeflateDecoder DeflateEncoder }
