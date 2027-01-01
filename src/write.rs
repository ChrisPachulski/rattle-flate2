//! Streams on their way to a writer.

use crate::Compression;
use crate::deflate::Deflate;
use crate::header::{HeaderParser, corrupt};
use crate::inflate::{CHUNK, Inflate, Outcome, Wrapper};
use crate::wrapper::{Check, Format};
use std::io::{Error, ErrorKind, Result, Write};

/// Writes one part of some bytes, and fails if the writer takes none.
fn write_some<W: Write>(w: &mut W, bytes: &[u8]) -> Result<usize> {
    let count = w.write(bytes)?;
    if count == 0 { Err(Error::from(ErrorKind::WriteZero)) } else { Ok(count) }
}

/// The writer, which is there until finish gives it back.
fn present<W>(inner: &mut Option<W>) -> &mut W {
    match inner {
        Some(inner) => inner,
        None => panic!("the writer is gone"),
    }
}

/// Compresses what is written to it into one stream.
struct Encoder<W: Write> {
    inner: Option<W>,
    deflate: Deflate,
    check: Check,
    /// Output that the writer hasn't taken yet, from done on.
    pending: Vec<u8>,
    done: usize,
    finished: bool,
    total_out: u64,
}

impl<W: Write> Encoder<W> {
    fn new(w: W, format: Format) -> Encoder<W> {
        let (check, header) = format.start();
        Encoder {
            inner: Some(w),
            deflate: Deflate::new(),
            check,
            total_out: header.len() as u64,
            pending: header,
            done: 0,
            finished: false,
        }
    }

    /// Writes the output so far.
    fn dump(&mut self) -> Result<()> {
        let inner = present(&mut self.inner);
        while self.done < self.pending.len() {
            self.done += write_some(inner, &self.pending[self.done..])?;
        }
        self.pending.clear();
        self.done = 0;
        Ok(())
    }

    /// Takes all of the bytes. After the stream's end it fails, with flate2's odd text.
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        self.dump()?;
        if self.finished {
            return Err(corrupt_stream());
        }
        self.check.update(buf);
        self.deflate.write(buf, &mut self.pending);
        self.total_out += self.pending.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> Result<()> {
        self.dump()?;
        if self.finished {
            return Err(Error::other("deflate compression error: stream error"));
        }
        self.deflate.flush(&mut self.pending);
        self.total_out += self.pending.len() as u64;
        self.dump()?;
        present(&mut self.inner).flush()
    }

    fn try_finish(&mut self) -> Result<()> {
        if !self.finished {
            self.dump()?;
            self.finished = true;
            self.deflate.finish(&mut self.pending);
            self.check.finish(&mut self.pending);
            self.total_out += self.pending.len() as u64;
        }
        self.dump()
    }

    fn finish(mut self) -> Result<W> {
        self.try_finish()?;
        self.inner.take().ok_or(Error::from(ErrorKind::Other))
    }
}

impl<W: Write> Drop for Encoder<W> {
    fn drop(&mut self) {
        if self.inner.is_some() {
            let _ = self.try_finish();
        }
    }
}

/// Decompresses what is written to it, which is one stream.
struct Decoder<W: Write> {
    inner: Option<W>,
    /// It has the last run's output, of which the writer has taken what is before done.
    inflate: Inflate,
    done: usize,
    finished: bool,
}

/// How a write fails, whatever is wrong with the stream.
fn corrupt_stream() -> Error {
    Error::new(ErrorKind::InvalidInput, "corrupt deflate stream")
}

/// How flate2 fails outside of a write.
fn corrupt_with_reason(reason: &str) -> Error {
    Error::other(format!("deflate decompression error: {}", reason))
}

impl<W: Write> Decoder<W> {
    fn new(w: W, wrapper: Wrapper) -> Decoder<W> {
        Decoder { inner: Some(w), inflate: Inflate::new(wrapper), done: 0, finished: false }
    }

    /// Writes the output so far.
    fn dump(&mut self) -> Result<()> {
        let inner = present(&mut self.inner);
        let output = self.inflate.output();
        while self.done < output.len() {
            self.done += write_some(inner, &output[self.done..])?;
        }
        self.inflate.clear_output();
        self.done = 0;
        Ok(())
    }

    /// Takes some of the bytes. None are left over unless the stream ends before them.
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        loop {
            self.dump()?;
            let (read, outcome) = self.inflate.run(buf, CHUNK);
            match outcome {
                Outcome::Corrupt(_) => return Err(corrupt_stream()),
                // It only had to make room.
                Outcome::More if read == 0 && !buf.is_empty() && !self.inflate.output().is_empty() => {}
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
            self.dump()?;
            if let (_, Outcome::Corrupt(reason)) = self.inflate.run(&[], CHUNK) {
                return Err(corrupt_with_reason(reason));
            }
            if self.inflate.output().is_empty() {
                return present(&mut self.inner).flush();
            }
        }
    }

    /// Fails unless the stream is over.
    fn try_finish(&mut self) -> Result<()> {
        while !self.finished {
            self.dump()?;
            match self.inflate.run(&[], CHUNK).1 {
                Outcome::End => self.finished = true,
                Outcome::Corrupt(reason) => return Err(corrupt_with_reason(reason)),
                Outcome::More if self.inflate.output().is_empty() => {
                    return Err(Error::new(ErrorKind::UnexpectedEof, "incomplete deflate stream"));
                }
                Outcome::More => {}
            }
        }
        self.dump()
    }

    fn finish(mut self) -> Result<W> {
        self.try_finish()?;
        self.inner.take().ok_or(Error::from(ErrorKind::Other))
    }
}

impl<W: Write> Drop for Decoder<W> {
    fn drop(&mut self) {
        if self.inner.is_some() {
            let _ = self.try_finish();
        }
    }
}

/// Compresses what is written to it into one gzip member.
pub struct GzEncoder<W: Write> {
    inner: Encoder<W>,
}

impl<W: Write> GzEncoder<W> {
    /// An encoder that writes to w.
    pub fn new(w: W, _level: Compression) -> GzEncoder<W> {
        GzEncoder { inner: Encoder::new(w, Format::Gzip) }
    }

    /// Ends the member. Nothing can be written after that.
    pub fn try_finish(&mut self) -> Result<()> {
        self.inner.try_finish()
    }

    /// Ends the member and gives the writer back.
    pub fn finish(self) -> Result<W> {
        self.inner.finish()
    }
}

impl<W: Write> Write for GzEncoder<W> {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        assert!(!self.inner.finished, "the gzip member has ended");
        self.inner.write(buf)
    }

    fn flush(&mut self) -> Result<()> {
        assert!(!self.inner.finished, "the gzip member has ended");
        self.inner.flush()
    }
}

/// Decompresses what is written to it, which is one or more gzip members in a row.
pub struct MultiGzDecoder<W: Write> {
    body: Decoder<W>,
    header: HeaderParser,
    trailer: Vec<u8>,
}

impl<W: Write> MultiGzDecoder<W> {
    /// A decoder that writes to w.
    pub fn new(w: W) -> MultiGzDecoder<W> {
        MultiGzDecoder { body: Decoder::new(w, Wrapper::gzip()), header: HeaderParser::new(), trailer: Vec::new() }
    }

    /// The writer. The output of the last write may not have got there yet.
    pub fn get_mut(&mut self) -> &mut W {
        present(&mut self.body.inner)
    }

    /// Fails unless the input so far ends with a whole member.
    pub fn try_finish(&mut self) -> Result<()> {
        self.body.try_finish()?;
        if self.body.inflate.is_trailer(&self.trailer) { Ok(()) } else { Err(corrupt()) }
    }

    /// Gives the writer back, if the input ends with a whole member.
    pub fn finish(mut self) -> Result<W> {
        self.try_finish()?;
        self.body.inner.take().ok_or(Error::from(ErrorKind::Other))
    }

    /// Takes some bytes of the current member, or none if it is over.
    fn write_member(&mut self, buf: &[u8]) -> Result<usize> {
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
}

impl<W: Write> Write for MultiGzDecoder<W> {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let count = self.write_member(buf)?;
        if count > 0 {
            return Ok(count);
        }
        self.try_finish()?;
        self.body.inflate.restart_gzip();
        self.body.finished = false;
        self.header = HeaderParser::new();
        self.trailer.clear();
        self.write_member(buf)
    }

    fn flush(&mut self) -> Result<()> {
        self.body.flush()
    }
}

/// Compresses what is written to it into a zlib stream.
pub struct ZlibEncoder<W: Write> {
    inner: Encoder<W>,
}

/// Compresses what is written to it into a raw deflate stream.
pub struct DeflateEncoder<W: Write> {
    inner: Encoder<W>,
}

/// Decompresses what is written to it, which is a zlib stream. It takes nothing after that.
pub struct ZlibDecoder<W: Write> {
    inner: Decoder<W>,
}

/// Decompresses what is written to it, which is a raw deflate stream. It takes nothing after that.
pub struct DeflateDecoder<W: Write> {
    inner: Decoder<W>,
}

macro_rules! writers {
    ($($Encoder:ident $Decoder:ident $format:expr, $wrapper:expr;)*) => {$(
        impl<W: Write> $Encoder<W> {
            /// An encoder that writes to w.
            pub fn new(w: W, _level: Compression) -> $Encoder<W> {
                $Encoder { inner: Encoder::new(w, $format) }
            }

            /// The number of bytes that the stream has so far.
            pub fn total_out(&self) -> u64 {
                self.inner.total_out
            }
        }

        impl<W: Write> $Decoder<W> {
            /// A decoder that writes to w.
            pub fn new(w: W) -> $Decoder<W> {
                $Decoder { inner: Decoder::new(w, $wrapper) }
            }
        }

        writers!(@both $Encoder $Decoder);
    )*};
    (@both $($Type:ident)*) => {$(
        impl<W: Write> $Type<W> {
            /// The writer. The output of the last write may not have got there yet.
            pub fn get_mut(&mut self) -> &mut W {
                present(&mut self.inner.inner)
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
    ZlibEncoder ZlibDecoder Format::Zlib, Wrapper::zlib();
    DeflateEncoder DeflateDecoder Format::Raw, Wrapper::Raw;
}
