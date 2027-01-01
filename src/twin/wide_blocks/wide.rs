// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// Copyright 2026 Anthropic PBC
// SPDX-License-Identifier: Apache-2.0

//! Sixteen tokens at a time, in AVX-512.

use crate::twin::bytes::put;

// The labels in the machine code.

/// The codes of literals, then of distances and lengths, and then the counts of their extra bits.
/// A code has a one above it, and a missing code is 0.
pub(crate) const CODES: usize = 384;

/// Where a token's distance symbol plus 1, or 32 plus its length symbol, finds the code.
pub(crate) const MATCHES: usize = 256;

/// Where it finds the count of extra bits.
pub(crate) const EXTRAS: usize = 320;

/// The low `k` bits of `x` follow the piece's.
fn append(piece: (u64, u64), k: u64, x: u64) -> (u64, u64)
{
    (x % (1 << k) * (1 << piece.1) + piece.0, piece.1 + k)
}

/// A token's bits and how many, if they are fewer than 32.
fn spelled(t: u32, codes: &[u16; CODES], symbols: &[u8; 256]) -> Option<(u64, u64)>
{
    let (length, distance) = (
        (symbols[(t % 256) as usize] % 64) as usize,
        (t / 0x100_0000 % 64) as usize,
    );
    let (a, i) = if t % 512 < 256 {
        (codes[(t % 256) as usize], 0)
    } else {
        (codes[MATCHES + length], codes[EXTRAS + length])
    };
    let (b, k) = if t < 0x8000_0000 {
        (codes[MATCHES + distance], codes[EXTRAS + distance])
    } else {
        (codes[(t / 0x80_0000 % 256) as usize], 0)
    };
    let (n, m) = (
        (a as u32).leading_zeros() ^ 31,
        (b as u32).leading_zeros() ^ 31,
    );
    if n + i as u32 + (m + k as u32) > 31 {
        return None;
    }
    let first = append(append((0, 0), n as u64, a as u64), i as u64, t as u64);
    Some(append(
        append(first, m as u64, b as u64),
        k as u64,
        (t / 512) as u64,
    ))
}

/// Writes sixteen tokens a turn, while each takes fewer than 32 bits, each pair fits a word and the buffer has
/// room for 64 bytes. The cursor is a `Cursor`'s fields. Returns how many tokens it wrote.
pub(crate) fn put_wide(
    tokens: &[u32],
    codes: &[u16; CODES],
    symbols: &[u8; 256],
    buffer: &mut [u8],
    cursor: &mut [u64; 3],
) -> usize
{
    let mut i = 0;
    'turns: while tokens.len() - i >= 16 && buffer.len() - cursor[0] as usize >= 64 {
        let (mut bytes, mut whole, mut word, mut count) = ([0u8; 64], 0, cursor[1], cursor[2]);
        let mut k = 0;
        'pairs: while k < 8 {
            let Some(low) = spelled(tokens[i + 2 * k], codes, symbols) else {
                return i
            };
            let Some(high) = spelled(tokens[i + 2 * k + 1], codes, symbols) else {
                return i
            };
            let (pair, n) = append(low, high.1, high.0);
            if n > 56 {
                return i;
            }
            (word, count) = append((word, count), n, pair);
            'bytes: while count >= 8 {
                bytes[whole] = (word % 256) as u8;
                (whole, word, count) = (whole + 1, word / 256, count - 8);
            }
            k += 1;
        }
        put(buffer, cursor[0] as usize, &bytes);
        *cursor = [cursor[0] + whole as u64, word, count];
        i += 16;
    }
    i
}
