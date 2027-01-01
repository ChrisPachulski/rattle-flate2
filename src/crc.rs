//! CRC-32, as gzip has it.

#[cfg(not(feature = "rattle"))]
use crate::twin::crc32 as flate2_crc32;

use flate2_crc32::Crc32;
use std::fmt;
use std::io::{BufRead, Read, Result, Write};

/// The checksum of some bytes, and how many they are.
pub struct Crc {
    state: Crc32,
    sum: u32,
    /// Modulo 2^32.
    amount: u32,
}

impl Crc {
    pub fn new() -> Crc {
        Crc { state: Crc32::new(), sum: 0, amount: 0 }
    }

    /// The checksum so far.
    pub fn sum(&self) -> u32 {
        self.sum
    }

    /// The number of bytes so far, modulo 2^32.
    pub fn amount(&self) -> u32 {
        self.amount
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.state.update(bytes);
        self.sum = self.state.value();
        self.amount = self.amount.wrapping_add(bytes.len() as u32);
    }

    pub fn reset(&mut self) {
        *self = Crc::new();
    }

    /// Adds the bytes that another checksum is of.
    pub fn combine(&mut self, other: &Crc) {
        self.sum = times(self.sum, zeros(other.amount)) ^ other.sum;
        self.amount = self.amount.wrapping_add(other.amount);
        // The state goes on from the new sum.
        self.state = Crc32::from_value(self.sum);
    }
}

/// The product of two polynomials modulo the checksum's. The highest bit is the coefficient of 1.
fn times(a: u32, b: u32) -> u32 {
    let (mut product, mut b) = (0, b);
    for k in 0..32 {
        if a >> (31 - k) & 1 == 1 {
            product ^= b;
        }
        b = if b & 1 == 1 { b >> 1 ^ 0xEDB8_8320 } else { b >> 1 };
    }
    product
}

/// What so many zero bytes multiply a checksum by.
fn zeros(mut count: u32) -> u32 {
    // x^8, and its squares.
    let (mut power, mut square) = (1 << 31, 1 << 23);
    while count > 0 {
        if count & 1 == 1 {
            power = times(power, square);
        }
        square = times(square, square);
        count >>= 1;
    }
    power
}

impl Default for Crc {
    fn default() -> Crc {
        Crc::new()
    }
}

impl fmt::Debug for Crc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Crc").field("sum", &self.sum).field("amount", &self.amount).finish()
    }
}

/// Keeps the checksum of what is read through it.
#[derive(Debug)]
pub struct CrcReader<R> {
    inner: R,
    crc: Crc,
}

/// Keeps the checksum of what is written through it.
#[derive(Debug)]
pub struct CrcWriter<W> {
    inner: W,
    crc: Crc,
}

macro_rules! through {
    ($($Type:ident)*) => {$(
        impl<T> $Type<T> {
            pub fn new(inner: T) -> $Type<T> {
                $Type { inner, crc: Crc::new() }
            }

            pub fn crc(&self) -> &Crc {
                &self.crc
            }

            pub fn into_inner(self) -> T {
                self.inner
            }

            pub fn get_ref(&self) -> &T {
                &self.inner
            }

            pub fn get_mut(&mut self) -> &mut T {
                &mut self.inner
            }

            pub fn reset(&mut self) {
                self.crc.reset();
            }
        }
    )*};
}

through! { CrcReader CrcWriter }

impl<R: Read> Read for CrcReader<R> {
    fn read(&mut self, into: &mut [u8]) -> Result<usize> {
        let count = self.inner.read(into)?;
        self.crc.update(&into[..count]);
        Ok(count)
    }
}

impl<R: BufRead> BufRead for CrcReader<R> {
    fn fill_buf(&mut self) -> Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        if let Ok(bytes) = self.inner.fill_buf() {
            self.crc.update(&bytes[..amount]);
        }
        self.inner.consume(amount);
    }
}

impl<W: Write> Write for CrcWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        let count = self.inner.write(bytes)?;
        self.crc.update(&bytes[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> Result<()> {
        self.inner.flush()
    }
}
