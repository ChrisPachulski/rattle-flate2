//! Streams on their way to a writer.

use crate::engine::{Ask, Decoder, Encoder, Outcome, Wrapper};
use crate::gz::{GzBuilder, GzHeader, HeaderParser, corrupt};
use crate::{Compress, Compression, Decompress};
use std::fmt;
use std::io::{Error, ErrorKind, Read, Result, Write};

const BUFFER: usize = 32 * 1024;

/// A writer, and what it hasn't taken yet.
struct Sink<W> {
    /// It is there until finish gives it back.
    inner: Option<W>,
    /// BUFFER bytes once it is used, of which those from done to end are to be written.
    buffer: Vec<u8>,
    done: usize,
    end: usize,
}

impl<W> Sink<W> {
    fn new(w: W) -> Sink<W> {
        Sink { inner: Some(w), buffer: Vec::new(), done: 0, end: 0 }
    }

    fn get_ref(&self) -> &W {
        match &self.inner {
            Some(inner) => inner,
            None => panic!("the writer is gone"),
        }
    }

    fn get_mut(&mut self) -> &mut W {
        match &mut self.inner {
            Some(inner) => inner,
            None => panic!("the writer is gone"),
        }
    }

    fn take(&mut self) -> Result<W> {
        self.inner.take().ok_or(Error::from(ErrorKind::Other))
    }

    fn is_empty(&self) -> bool {
        self.done == self.end
    }

    /// Room for output. All that was there is written.
    fn room(&mut self) -> &mut [u8] {
        if self.buffer.is_empty() {
            self.buffer = vec![0; BUFFER];
        }
        &mut self.buffer
    }

    /// Says how much of the room has output.
    fn fill(&mut self, count: usize) {
        self.done = 0;
        self.end = count;
    }
}

impl<W: Write> Sink<W> {
    /// Writes the output so far.
    fn dump(&mut self) -> Result<()> {
        while self.done < self.end {
            let (from, to) = (self.done, self.end);
            let inner = match &mut self.inner {
                Some(inner) => inner,
                None => panic!("the writer is gone"),
            };
            let count = inner.write(&self.buffer[from..to])?;
            if count == 0 {
                return Err(Error::from(ErrorKind::WriteZero));
            }
            self.done += count;
        }
        Ok(())
    }
}

/// Compresses what is written to it into one stream.
struct Writer<W: Write> {
    sink: Sink<W>,
    encoder: Encoder,
    /// The end was asked for, so there can't be more text.
    ended: bool,
    finished: bool,
}

/// How a write fails, whatever is wrong with the stream.
fn corrupt_stream() -> Error {
    Error::new(ErrorKind::InvalidInput, "corrupt deflate stream")
}

impl<W: Write> Writer<W> {
    fn new(w: W, encoder: Encoder) -> Writer<W> {
        Writer { sink: Sink::new(w), encoder, ended: false, finished: false }
    }

    /// Lets the encoder go on. The result has the number of bytes read, and whether it is done.
    fn run(&mut self, buf: &[u8], ask: Ask) -> (usize, bool) {
        let (read, wrote, is_done) = self.encoder.run(buf, self.sink.room(), ask);
        self.sink.fill(wrote);
        (read, is_done)
    }

    /// Takes some of the bytes. After the stream's end it fails, with flate2's odd text.
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        loop {
            self.sink.dump()?;
            if self.ended {
                return Err(corrupt_stream());
            }
            let (read, _) = self.run(buf, Ask::More);
            if read > 0 || buf.is_empty() {
                return Ok(read);
            }
        }
    }

    fn flush(&mut self) -> Result<()> {
        self.sink.dump()?;
        if self.ended {
            return Err(Error::other("deflate compression error: stream error"));
        }
        loop {
            let (_, is_done) = self.run(&[], Ask::Flush);
            self.sink.dump()?;
            if is_done {
                return self.sink.get_mut().flush();
            }
        }
    }

    fn try_finish(&mut self) -> Result<()> {
        self.ended = true;
        self.sink.dump()?;
        while !self.finished {
            (_, self.finished) = self.run(&[], Ask::End);
            self.sink.dump()?;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<W> {
        self.try_finish()?;
        self.sink.take()
    }

    /// Flushes, and gives the writer back without the stream's end.
    fn flush_finish(mut self) -> Result<W> {
        self.flush()?;
        self.sink.take()
    }

    fn reset(&mut self, w: W) -> Result<W> {
        self.try_finish()?;
        self.encoder.reset();
        (self.ended, self.finished) = (false, false);
        Ok(std::mem::replace(self.sink.get_mut(), w))
    }
}

impl<W: Write> Drop for Writer<W> {
    fn drop(&mut self) {
        if self.sink.inner.is_some() {
            let _ = self.try_finish();
        }
    }
}

/// Decompresses what is written to it, which is one stream.
struct Reverse<W: Write> {
    sink: Sink<W>,
    decoder: Decoder,
    finished: bool,
}

/// How flate2 fails outside of a write.
fn corrupt_with_reason(reason: &str) -> Error {
    Error::other(format!("deflate decompression error: {}", reason))
}

impl<W: Write> Reverse<W> {
    fn new(w: W, decoder: Decoder) -> Reverse<W> {
        Reverse { sink: Sink::new(w), decoder, finished: false }
    }

    fn run(&mut self, buf: &[u8]) -> (usize, Outcome) {
        let (read, wrote, outcome) = self.decoder.run(buf, self.sink.room());
        self.sink.fill(wrote);
        (read, outcome)
    }

    /// Takes some of the bytes. None are left over unless the stream ends before them.
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        loop {
            self.sink.dump()?;
            let (read, outcome) = self.run(buf);
            match outcome {
                Outcome::Corrupt(_) => return Err(corrupt_stream()),
                // It only had to make room.
                Outcome::More if read == 0 && !buf.is_empty() && !self.sink.is_empty() => {}
                Outcome::More => return Ok(read),
                Outcome::End => {
                    self.finished = true;
                    return Ok(read);
                }
            }
        }
    }

    fn flush(&mut self) -> Result<()> {
        loop {
            self.sink.dump()?;
            if let (_, Outcome::Corrupt(reason)) = self.run(&[]) {
                // What came before the fault isn't lost.
                self.sink.dump()?;
                return Err(corrupt_with_reason(reason));
            }
            if self.sink.is_empty() {
                return self.sink.get_mut().flush();
            }
        }
    }

    /// Fails unless the stream is over.
    fn try_finish(&mut self) -> Result<()> {
        while !self.finished {
            self.sink.dump()?;
            match self.run(&[]).1 {
                Outcome::End => self.finished = true,
                Outcome::Corrupt(reason) => {
                    self.sink.dump()?;
                    return Err(corrupt_with_reason(reason));
                }
                Outcome::More if self.sink.is_empty() => {
                    return Err(Error::new(ErrorKind::UnexpectedEof, "incomplete deflate stream"));
                }
                Outcome::More => {}
            }
        }
        self.sink.dump()
    }

    fn finish(mut self) -> Result<W> {
        self.try_finish()?;
        self.sink.take()
    }

    /// Writes all the output that there is, whether or not the stream is over.
    fn drain(&mut self) -> Result<()> {
        match self.try_finish() {
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(()),
            result => result,
        }
    }

    fn reset(&mut self, w: W, wrapper: Wrapper) -> Result<W> {
        self.drain()?;
        self.decoder.reset(wrapper);
        self.finished = false;
        Ok(std::mem::replace(self.sink.get_mut(), w))
    }
}

impl<W: Write> Drop for Reverse<W> {
    fn drop(&mut self) {
        if self.sink.inner.is_some() {
            let _ = self.try_finish();
        }
    }
}

/// Compresses what is written to it into one gzip member.
pub struct GzEncoder<W: Write> {
    inner: Writer<W>,
}

impl<W: Write> GzEncoder<W> {
    /// An encoder that writes to w. A GzBuilder makes one with other fields in its header.
    pub fn new(w: W, level: Compression) -> GzEncoder<W> {
        GzBuilder::new().write(w, level)
    }

    pub(crate) fn with_header(builder: GzBuilder, w: W, level: Compression) -> GzEncoder<W> {
        GzEncoder { inner: Writer::new(w, builder.encoder(level)) }
    }

    /// Ends the member. Nothing can be written after that.
    pub fn try_finish(&mut self) -> Result<()> {
        self.inner.try_finish()
    }

    /// Ends the member and gives the writer back.
    pub fn finish(self) -> Result<W> {
        self.inner.finish()
    }

    pub fn get_ref(&self) -> &W {
        self.inner.sink.get_ref()
    }

    /// The writer. The output of the last write may not have got there yet.
    pub fn get_mut(&mut self) -> &mut W {
        self.inner.sink.get_mut()
    }
}

impl<W: Write> Write for GzEncoder<W> {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        assert!(!self.inner.ended, "the gzip member has ended");
        self.inner.write(buf)
    }

    fn flush(&mut self) -> Result<()> {
        assert!(!self.inner.ended, "the gzip member has ended");
        self.inner.flush()
    }
}

/// Decompresses what is written to it, which is one gzip member. It takes nothing after that.
pub struct GzDecoder<W: Write> {
    body: Reverse<W>,
    header: HeaderParser,
    trailer: Vec<u8>,
}

impl<W: Write> GzDecoder<W> {
    /// A decoder that writes to w.
    pub fn new(w: W) -> GzDecoder<W> {
        GzDecoder { body: Reverse::new(w, Decoder::new(Wrapper::Gzip)), header: HeaderParser::new(), trailer: Vec::new() }
    }

    /// The header, once it is all there.
    pub fn header(&self) -> Option<&GzHeader> {
        self.header.header()
    }

    pub fn get_ref(&self) -> &W {
        self.body.sink.get_ref()
    }

    /// The writer. The output of the last write may not have got there yet.
    pub fn get_mut(&mut self) -> &mut W {
        self.body.sink.get_mut()
    }

    /// Fails unless the input so far is a whole member.
    pub fn try_finish(&mut self) -> Result<()> {
        self.body.try_finish()?;
        if self.body.decoder.is_trailer(&self.trailer) { Ok(()) } else { Err(corrupt()) }
    }

    /// Gives the writer back, if the input is a whole member.
    pub fn finish(mut self) -> Result<W> {
        self.try_finish()?;
        self.body.sink.take()
    }

    /// Starts over with another member, for the same writer.
    fn next_member(&mut self) {
        self.body.decoder.reset(Wrapper::Gzip);
        self.body.finished = false;
        self.header = HeaderParser::new();
        self.trailer.clear();
    }
}

impl<W: Write> Write for GzDecoder<W> {
    /// Takes some of the bytes, or none if the member is over.
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        if !self.header.is_complete() {
            let mut rest = buf;
            return match self.header.parse(&mut rest) {
                Ok(()) => Ok(buf.len() - rest.len()),
                Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(buf.len()),
                Err(error) => Err(error),
            };
        }
        let read = self.body.write(buf)?;
        if !self.body.finished {
            return Ok(read);
        }
        let count = (buf.len() - read).min(8 - self.trailer.len());
        self.trailer.extend_from_slice(&buf[read..read + count]);
        Ok(read + count)
    }

    fn flush(&mut self) -> Result<()> {
        self.body.flush()
    }
}

/// Decompresses what is written to it, which is one or more gzip members in a row.
pub struct MultiGzDecoder<W: Write> {
    inner: GzDecoder<W>,
}

impl<W: Write> MultiGzDecoder<W> {
    /// A decoder that writes to w.
    pub fn new(w: W) -> MultiGzDecoder<W> {
        MultiGzDecoder { inner: GzDecoder::new(w) }
    }

    /// The current member's header, once it is all there.
    pub fn header(&self) -> Option<&GzHeader> {
        self.inner.header()
    }

    pub fn get_ref(&self) -> &W {
        self.inner.get_ref()
    }

    /// The writer. The output of the last write may not have got there yet.
    pub fn get_mut(&mut self) -> &mut W {
        self.inner.get_mut()
    }

    /// Fails unless the input so far ends with a whole member.
    pub fn try_finish(&mut self) -> Result<()> {
        self.inner.try_finish()
    }

    /// Gives the writer back, if the input ends with a whole member.
    pub fn finish(self) -> Result<W> {
        self.inner.finish()
    }
}

impl<W: Write> Write for MultiGzDecoder<W> {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let count = self.inner.write(buf)?;
        if count > 0 {
            return Ok(count);
        }
        self.inner.try_finish()?;
        self.inner.next_member();
        self.inner.write(buf)
    }

    fn flush(&mut self) -> Result<()> {
        self.inner.flush()
    }
}

/// Compresses what is written to it into a zlib stream.
pub struct ZlibEncoder<W: Write> {
    inner: Writer<W>,
}

/// Compresses what is written to it into a raw deflate stream.
pub struct DeflateEncoder<W: Write> {
    inner: Writer<W>,
}

/// Decompresses what is written to it, which is a zlib stream. It takes nothing after that.
pub struct ZlibDecoder<W: Write> {
    inner: Reverse<W>,
}

/// Decompresses what is written to it, which is a raw deflate stream. It takes nothing after that.
pub struct DeflateDecoder<W: Write> {
    inner: Reverse<W>,
}

macro_rules! writers {
    ($($Encoder:ident $Decoder:ident $encoder:path, $wrapper:expr;)*) => {$(
        impl<W: Write> $Encoder<W> {
            /// An encoder that writes to w.
            pub fn new(w: W, level: Compression) -> $Encoder<W> {
                $Encoder { inner: Writer::new(w, $encoder(level)) }
            }

            /// Goes on with the stream of a Compress, which has to be for the same format. Reset that first for a new
            /// stream in its memory.
            pub fn new_with_compress(w: W, compress: Compress) -> $Encoder<W> {
                let (encoder, ended) = compress.into_encoder();
                let mut inner = Writer::new(w, encoder);
                inner.ended = ended;
                $Encoder { inner }
            }

            /// Ends the stream, starts another for the writer w, and gives the last writer.
            pub fn reset(&mut self, w: W) -> Result<W> {
                self.inner.reset(w)
            }

            /// Gives the writer back with all the text so far, but without the stream's end.
            pub fn flush_finish(self) -> Result<W> {
                self.inner.flush_finish()
            }

            /// The number of bytes of text so far.
            pub fn total_in(&self) -> u64 {
                self.inner.encoder.total_in
            }

            /// The number of bytes that the stream has so far.
            pub fn total_out(&self) -> u64 {
                self.inner.encoder.total_out
            }
        }

        impl<W: Write> $Decoder<W> {
            /// A decoder that writes to w.
            pub fn new(w: W) -> $Decoder<W> {
                $Decoder { inner: Reverse::new(w, Decoder::new($wrapper)) }
            }

            /// Goes on with the stream of a Decompress, which has to be for the same format. Reset that first for a new
            /// stream in its memory.
            pub fn new_with_decompress(w: W, decompress: Decompress) -> $Decoder<W> {
                $Decoder { inner: Reverse::new(w, decompress.into_decoder()) }
            }

            /// Writes the rest of the output, starts another stream for the writer w, and gives the last writer.
            pub fn reset(&mut self, w: W) -> Result<W> {
                self.inner.reset(w, $wrapper)
            }

            /// The number of bytes of the stream so far.
            pub fn total_in(&self) -> u64 {
                self.inner.decoder.total_in
            }

            /// The number of bytes that came out of it so far.
            pub fn total_out(&self) -> u64 {
                self.inner.decoder.total_out
            }
        }

        writers!(@both $Encoder $Decoder);
    )*};
    (@both $($Type:ident)*) => {$(
        impl<W: Write> $Type<W> {
            pub fn get_ref(&self) -> &W {
                self.inner.sink.get_ref()
            }

            /// The writer. The output of the last write may not have got there yet.
            pub fn get_mut(&mut self) -> &mut W {
                self.inner.sink.get_mut()
            }

            /// Writes the rest of the output. It fails if a stream to decompress isn't over.
            pub fn try_finish(&mut self) -> Result<()> {
                self.inner.try_finish()
            }

            /// Does the same and gives the writer back.
            pub fn finish(self) -> Result<W> {
                self.inner.finish()
            }
        }

        impl<W: Write> Write for $Type<W> {
            fn write(&mut self, buf: &[u8]) -> Result<usize> {
                self.inner.write(buf)
            }

            fn flush(&mut self) -> Result<()> {
                self.inner.flush()
            }
        }
    )*};
}

writers! {
    ZlibEncoder ZlibDecoder Encoder::zlib, Wrapper::Zlib;
    DeflateEncoder DeflateDecoder Encoder::raw, Wrapper::Raw;
}

/// What is read comes straight from the writer, if that is a reader too.
macro_rules! pass_reads {
    ($($Type:ident)*) => {$(
        impl<W: Read + Write> Read for $Type<W> {
            fn read(&mut self, into: &mut [u8]) -> Result<usize> {
                self.get_mut().read(into)
            }
        }

        impl<W: Write + fmt::Debug> fmt::Debug for $Type<W> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($Type)).field("inner", self.get_ref()).finish_non_exhaustive()
            }
        }
    )*};
}

pass_reads! { GzEncoder GzDecoder MultiGzDecoder ZlibEncoder ZlibDecoder DeflateEncoder DeflateDecoder }
