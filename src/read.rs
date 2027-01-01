//! Streams on their way from a reader. It is read ahead, 32 KiB at a time.

use crate::{Compress, Compression, Decompress, GzBuilder, GzHeader, bufread};
use std::fmt;
use std::io::{BufReader, Read, Result, Write};

const BUFFER: usize = 32 * 1024;

fn buffered<R: Read>(r: R) -> BufReader<R> {
    BufReader::with_capacity(BUFFER, r)
}

macro_rules! over_bufread {
    ($($(#[$about:meta])* $Type:ident;)*) => {$(
        $(#[$about])*
        pub struct $Type<R> {
            inner: bufread::$Type<BufReader<R>>,
        }

        impl<R> $Type<R> {
            pub fn get_ref(&self) -> &R {
                self.inner.get_ref().get_ref()
            }

            /// The reader. Reading from it damages the stream.
            pub fn get_mut(&mut self) -> &mut R {
                self.inner.get_mut().get_mut()
            }

            /// The reader, which may have been read beyond the stream's end.
            pub fn into_inner(self) -> R {
                self.inner.into_inner().into_inner()
            }
        }

        impl<R: Read> Read for $Type<R> {
            fn read(&mut self, into: &mut [u8]) -> Result<usize> {
                self.inner.read(into)
            }
        }

        impl<R: Read + Write> Write for $Type<R> {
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

over_bufread! {
    /// Decompresses the first gzip member that a reader has. What follows it is ignored.
    GzDecoder;
    /// Decompresses all the gzip members that a reader has, one after the other.
    MultiGzDecoder;
    /// Compresses all that a reader has into a gzip member.
    GzEncoder;
    /// Decompresses the zlib stream that a reader has. What follows it is ignored.
    ZlibDecoder;
    /// Compresses all that a reader has into a zlib stream.
    ZlibEncoder;
    /// Decompresses the raw deflate stream that a reader has. What follows it is ignored.
    DeflateDecoder;
    /// Compresses all that a reader has into a raw deflate stream.
    DeflateEncoder;
}

impl<R: Read> GzDecoder<R> {
    /// A decoder that reads from r. It reads the header now.
    pub fn new(r: R) -> GzDecoder<R> {
        GzDecoder { inner: bufread::GzDecoder::new(buffered(r)) }
    }
}

impl<R> GzDecoder<R> {
    /// The member's header, if it is good.
    pub fn header(&self) -> Option<&GzHeader> {
        self.inner.header()
    }
}

impl<R: Read> MultiGzDecoder<R> {
    /// A decoder that reads from r. It reads the first header now.
    pub fn new(r: R) -> MultiGzDecoder<R> {
        MultiGzDecoder { inner: bufread::MultiGzDecoder::new(buffered(r)) }
    }
}

impl<R> MultiGzDecoder<R> {
    /// The header of the current member, once it was read and is good.
    pub fn header(&self) -> Option<&GzHeader> {
        self.inner.header()
    }
}

impl<R: Read> GzEncoder<R> {
    /// An encoder that reads from r. A GzBuilder makes one with other fields in its header.
    pub fn new(r: R, level: Compression) -> GzEncoder<R> {
        GzBuilder::new().read(r, level)
    }

    pub(crate) fn with_header(builder: GzBuilder, r: R, level: Compression) -> GzEncoder<R> {
        GzEncoder { inner: builder.buf_read(buffered(r), level) }
    }
}

impl<R> GzEncoder<R> {
    /// The header that it writes.
    pub fn header(&self) -> &GzHeader {
        self.inner.header()
    }
}

macro_rules! plain {
    ($($Decoder:ident $Encoder:ident;)*) => {$(
        impl<R: Read> $Decoder<R> {
            /// A decoder that reads from r.
            pub fn new(r: R) -> $Decoder<R> {
                $Decoder { inner: bufread::$Decoder::new(buffered(r)) }
            }

            /// The same, which reads as much at once as the buffer is long.
            pub fn new_with_buf(r: R, buf: Vec<u8>) -> $Decoder<R> {
                $Decoder { inner: bufread::$Decoder::new(BufReader::with_capacity(buf.len(), r)) }
            }

            /// Goes on with the stream of a Decompress, which has to be for the same format. Reset that first for a new
            /// stream in its memory.
            pub fn new_with_decompress(r: R, decompress: Decompress) -> $Decoder<R> {
                $Decoder { inner: bufread::$Decoder::new_with_decompress(buffered(r), decompress) }
            }

            /// Starts over with another stream, and gives the reader of the last.
            pub fn reset(&mut self, r: R) -> R {
                self.inner.reset(buffered(r)).into_inner()
            }
        }

        impl<R: Read> $Encoder<R> {
            /// An encoder that reads from r.
            pub fn new(r: R, level: Compression) -> $Encoder<R> {
                $Encoder { inner: bufread::$Encoder::new(buffered(r), level) }
            }

            /// Goes on with the stream of a Compress, which has to be for the same format. Reset that first for a new
            /// stream in its memory.
            pub fn new_with_compress(r: R, compress: Compress) -> $Encoder<R> {
                $Encoder { inner: bufread::$Encoder::new_with_compress(buffered(r), compress) }
            }

            /// Starts over with another text, and gives the reader of the last.
            pub fn reset(&mut self, r: R) -> R {
                self.inner.reset(buffered(r)).into_inner()
            }
        }

        plain!(@both $Decoder $Encoder);
    )*};
    (@both $($Type:ident)*) => {$(
        impl<R> $Type<R> {
            /// The number of bytes that went in.
            pub fn total_in(&self) -> u64 {
                self.inner.total_in()
            }

            /// The number of bytes that came out.
            pub fn total_out(&self) -> u64 {
                self.inner.total_out()
            }
        }
    )*};
}

plain! {
    ZlibDecoder ZlibEncoder;
    DeflateDecoder DeflateEncoder;
}
