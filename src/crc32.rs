//! The checksum of a gzip member.
//!
//! The checksum is the message, as a polynomial over bits, modulo one of degree 32. So adding a
//! multiple of that one changes nothing. M = x^300 + x^155 + x^117 + x^89 + 1 is a multiple, and since
//! squaring keeps the terms apart, so is M with 64 times each exponent. That lets a 64-bit word be
//! moved to the places 145, 183, 211 and 300 words further on by adding, which is an exclusive or.
//! All but the last 300 words of a long message go away like this, many at once, and tables do the
//! rest. This is the idea of the Chorba algorithm.

use crate::bits::word;

/// How far a word moves, by the exponents of M: 300 less 155, 117, 89 and 0.
const NEAR: usize = 145;
const SECOND: usize = 183;
const THIRD: usize = 211;
const FAR: usize = 300;
/// Words that are moved together. None of them moves onto another, since NEAR is more.
const BLOCK: usize = 128;
/// Shorter messages go through the tables alone.
const LONG: usize = 6 * 1024;

const fn make_tables() -> [[u32; 256]; 16] {
    let mut tables = [[0u32; 256]; 16];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            bit += 1;
        }
        tables[0][i] = crc;
        i += 1;
    }
    let mut t = 1;
    while t < 16 {
        let mut i = 0;
        while i < 256 {
            let earlier = tables[t - 1][i];
            tables[t][i] = (earlier >> 8) ^ tables[0][(earlier & 0xFF) as usize];
            i += 1;
        }
        t += 1;
    }
    tables
}

/// Row t is the checksum of a byte that t zero bytes follow.
static TABLES: [[u32; 256]; 16] = make_tables();

/// A checksum and the number of bytes, as a gzip trailer has them.
#[derive(Clone, Debug, Default)]
pub struct Crc {
    sum: u32,
    /// Modulo 2^32.
    amount: u32,
}

impl Crc {
    pub fn sum(&self) -> u32 {
        self.sum
    }

    pub fn trailer(&self) -> [u8; 8] {
        let (sum, amount) = (self.sum.to_le_bytes(), self.amount.to_le_bytes());
        [sum[0], sum[1], sum[2], sum[3], amount[0], amount[1], amount[2], amount[3]]
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.amount = self.amount.wrapping_add(bytes.len() as u32);
        let mut crc = !self.sum;
        let mut rest = bytes;
        if bytes.len() >= LONG {
            let blocks = (bytes.len() - FAR * 8) / (BLOCK * 8);
            let (folded, short) = bytes.split_at(blocks * BLOCK * 8 + FAR * 8);
            crc = by_tables(0, &fold(crc, folded));
            rest = short;
        }
        self.sum = !by_tables(crc, rest);
    }
}

/// Moves all words but the last FAR into those. The result has the same checksum if it starts from 0.
fn fold(crc: u32, bytes: &[u8]) -> [u8; FAR * 8] {
    // The words that moved last, and room for a few blocks.
    let mut moved = [0u64; FAR + 8 * BLOCK];
    let mut end = FAR;
    let (whole, tail) = bytes.split_at(bytes.len() - FAR * 8);
    let mut first = crc as u64;
    for block in whole.chunks_exact(BLOCK * 8) {
        if end == moved.len() {
            moved.copy_within(8 * BLOCK.., 0);
            end = FAR;
        }
        let (before, out) = moved.split_at_mut(end);
        let out = &mut out[..BLOCK];
        let near = &before[end - NEAR..end - NEAR + BLOCK];
        let second = &before[end - SECOND..end - SECOND + BLOCK];
        let third = &before[end - THIRD..end - THIRD + BLOCK];
        let far = &before[end - FAR..end - FAR + BLOCK];
        for i in 0..BLOCK {
            out[i] = near[i] ^ second[i] ^ third[i] ^ far[i];
        }
        for (sum, eight) in out.iter_mut().zip(block.chunks_exact(8)) {
            *sum ^= word(eight, 0);
        }
        out[0] ^= first;
        first = 0;
        end += BLOCK;
    }
    let mut out = [0u8; FAR * 8];
    for i in 0..FAR {
        // Only words before the tail move.
        let mut sum = word(tail, 8 * i) ^ moved[end + i - FAR];
        for distance in [NEAR, SECOND, THIRD] {
            if i < distance {
                sum ^= moved[end + i - distance];
            }
        }
        out[8 * i..8 * i + 8].copy_from_slice(&sum.to_le_bytes());
    }
    out
}

/// Goes on with a checksum that isn't inverted, sixteen bytes at a time.
fn by_tables(start: u32, bytes: &[u8]) -> u32 {
    let mut crc = start;
    let mut chunks = bytes.chunks_exact(16);
    for c in &mut chunks {
        let first = crc ^ u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        crc = TABLES[15][(first & 0xFF) as usize]
            ^ TABLES[14][((first >> 8) & 0xFF) as usize]
            ^ TABLES[13][((first >> 16) & 0xFF) as usize]
            ^ TABLES[12][(first >> 24) as usize]
            ^ TABLES[11][c[4] as usize]
            ^ TABLES[10][c[5] as usize]
            ^ TABLES[9][c[6] as usize]
            ^ TABLES[8][c[7] as usize]
            ^ TABLES[7][c[8] as usize]
            ^ TABLES[6][c[9] as usize]
            ^ TABLES[5][c[10] as usize]
            ^ TABLES[4][c[11] as usize]
            ^ TABLES[3][c[12] as usize]
            ^ TABLES[2][c[13] as usize]
            ^ TABLES[1][c[14] as usize]
            ^ TABLES[0][c[15] as usize];
    }
    for b in chunks.remainder().iter() {
        crc = (crc >> 8) ^ TABLES[0][((crc ^ *b as u32) & 0xFF) as usize];
    }
    crc
}
