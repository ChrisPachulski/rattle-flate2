// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// From zstream-rt, commit 4f65d5d5 (Apache-2.0). Changed for rattle_flate2: crate names.
// Copyright 2026 Anthropic PBC
// SPDX-License-Identifier: Apache-2.0

//! Codes from their lengths (RFC 1951, 3.2.2), with their bits in the order in which they are written.

use crate::twin::common::reversed_byte;

/// How many codes have each length, or `None` where one is longer than 15.
fn counted(lengths: &[u8]) -> Option<[u32; 16]>
{
    let mut counts = [0u32; 16];
    let mut v = lengths.len();
    'lengths: while v > 0 {
        v -= 1;
        let len = lengths[v] as usize;
        if len > 15 {
            return None;
        }
        counts[len] += 1;
    }
    counts[0] = 0;
    Some(counts)
}

/// The first code of each length, or `None` where the lengths are not those of a whole code.
fn first_codes(lengths: &[u8]) -> Option<[u32; 16]>
{
    let Some(counts) = counted(lengths) else {
        return None
    };
    let mut firsts = [0u32; 16];
    let mut len = 1;
    'lengths: while len < 16 {
        firsts[len] = (firsts[len - 1] + counts[len - 1]) * 2;
        len += 1;
    }
    if firsts[15] + counts[15] != 32768 {
        return None;
    }
    Some(firsts)
}

#[inline(always)]
fn reversed(code: u32, len: usize) -> u16
{
    let code = code as usize;
    ((reversed_byte(code % 256) * 256 + reversed_byte(code / 256)) >> (16 - len)) as u16
}

/// Sets the code of each symbol, if the lengths are those of a whole code.
pub(crate) fn assign(lengths: &[u8], codes: &mut [u16]) -> bool
{
    let Some(mut next) = first_codes(lengths) else {
        return false
    };
    let mut v = 0;
    'symbols: while v < lengths.len() {
        let len = lengths[v] as usize;
        codes[v] = reversed(next[len], len);
        next[len] += (len > 0) as u32;
        v += 1;
    }
    true
}
