// Copyright 2026 Anthropic PBC
// SPDX-License-Identifier: Apache-2.0
// From examples/zlib/bytes of Rattle. Changed for rattle_flate2: loads, stores and comparisons that rustc makes one
// instruction of, with one check each.

//! Wide loads and stores in a slice of bytes.

use crate::twin::shim::chunk_at_mut;

#[inline(always)]
fn chunk<const N: usize>(s: &[u8], at: usize) -> [u8; N] {
    match s[at..].first_chunk() {
        Some(chunk) => *chunk,
        None => past_end(),
    }
}

#[cold]
#[inline(never)]
fn past_end() -> ! {
    panic!("a load past the end")
}

#[inline(always)]
pub fn load16(s: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(chunk(s, at))
}

#[inline(always)]
pub fn load32(s: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(chunk(s, at))
}

#[inline(always)]
pub fn load64(s: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(chunk(s, at))
}

/// Sixteen bytes in one load.
#[inline(always)]
pub fn load128(s: &[u8], at: usize) -> [u8; 16] {
    chunk(s, at)
}

#[inline(always)]
pub fn store16(s: &mut [u8], at: usize, word: u16)
{
    *chunk_at_mut(s, at) = word.to_le_bytes();
}

#[inline(always)]
pub fn store64(s: &mut [u8], at: usize, word: u64)
{
    *chunk_at_mut(s, at) = word.to_le_bytes();
}

/// It reads all the bytes before it writes any, so the two ranges may overlap.
#[inline(always)]
pub fn copy32(s: &mut [u8], from: usize, to: usize)
{
    let chunk: [u8; 32] = *chunk_at_mut(s, from);
    *chunk_at_mut(s, to) = chunk;
}

pub fn put(target: &mut [u8], at: usize, source: &[u8])
{
    target
        .split_at_mut(at)
        .1
        .split_at_mut(source.len())
        .0
        .copy_from_slice(source);
}

/// How many of the low bytes are equal.
#[inline(always)]
pub fn equal_bytes(a: u64, b: u64) -> usize
{
    ((a ^ b).trailing_zeros() / 8) as usize
}

/// How many of the next 8 bytes at two positions match.
#[inline(always)]
pub fn match8(s: &[u8], a: usize, b: usize) -> usize
{
    ((load64(s, a) ^ load64(s, b)).trailing_zeros() / 8) as usize
}

/// The same for 16 bytes.
#[inline(always)]
pub fn match16(s: &[u8], a: usize, b: usize) -> usize
{
    let (a, b) = (u128::from_le_bytes(chunk(s, a)), u128::from_le_bytes(chunk(s, b)));
    ((a ^ b).trailing_zeros() / 8) as usize
}

/// The same for 32 bytes.
#[inline(always)]
pub fn match32(s: &[u8], a: usize, b: usize) -> usize
{
    let first = match16(s, a, b);
    if first < 16 { first } else { 16 + match16(s, a + 16, b + 16) }
}

/// How many bytes at two positions match, if fewer than `most`. Otherwise it may stop at `most`, or a little after.
#[inline(always)]
pub fn match_about(s: &[u8], a: usize, b: usize, most: usize) -> usize
{
    let mut len = 0;
    'vectors: loop {
        let more = match32(s, a + len, b + len);
        len += more;
        if len >= most || more < 32 {
            return len;
        }
    }
}

/// Extends a match of `len` bytes between two positions as far as it goes, up to `most` bytes.
#[inline(always)]
pub fn extend_match(s: &[u8], a: usize, b: usize, mut len: usize, most: usize) -> usize
{
    let (a, b) = (s.split_at(a).1, s.split_at(b).1);
    'words: while most - len >= 8 {
        let (x, y) = (load64(a, len), load64(b, len));
        if x != y {
            return len + equal_bytes(x, y);
        }
        len += 8;
    }
    'tail: while len < most && a[len] == b[len] {
        len += 1;
    }
    len
}
