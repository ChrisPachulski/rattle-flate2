// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// From zstream-rt, commit 4f65d5d5 (Apache-2.0). Changed for rattle_flate2: crate names.
// Copyright 2026 Anthropic PBC
// SPDX-License-Identifier: Apache-2.0
// Changed for zstream

//! A block (RFC 1951, 3.2.3 to 3.2.7) in the form that seems to take the fewest bits.

use crate::twin::common::{distance_extra, fixed_distances, fixed_lengths, length_extra};
use crate::twin::blocks::header::{BOTH, Header};
use crate::twin::blocks::lengths::code_lengths;
use crate::twin::blocks::sink::Sink;
use crate::twin::blocks::spelling::{Spelling, Tables};
use crate::twin::blocks::third_party::zopfli::smooth::smoothed;
use crate::twin::blocks::tokens::{ALL, END, NEAR};

const MOST_STORED: usize = 65535;

/// The lengths of both codes, one list after the other.
#[derive(Clone, Copy)]
struct Lengths {
    of: [u8; BOTH],
    near: usize,
    all: usize,
}

/// How many lengths there are up to the last that is not 0, and `least` at least.
fn used(lengths: &[u8], least: usize) -> usize
{
    let mut n = lengths.len();
    'zeros: while n > least && lengths[n - 1] == 0 {
        n -= 1;
    }
    n
}

impl Lengths {
    fn new(counts: &[u32; ALL]) -> Lengths {
        let mut of = [0u8; BOTH];
        code_lengths(&counts[..286], 15, &mut of[..286]);
        let near = used(&of[..286], 257);
        code_lengths(&counts[NEAR..NEAR + 30], 15, &mut of[near..near + 30]);
        let far = used(&of[near..near + 30], 1);
        Lengths {
            of,
            near,
            all: near + far,
        }
    }
}

/// A block's own codes.
struct Dynamic<'a> {
    header: Header<'a>,
    near: usize,
}

/// The codes, and how many bits their header and symbols with these counts take.
fn dynamic<'a>(lengths: &'a Lengths, counts: &[u32; ALL]) -> (Option<Dynamic<'a>>, u64) {
    let all = &lengths.of[..lengths.all];
    let Some(header) = Header::new(all) else {
        return (None, u64::MAX)
    };
    let (near, far) = all.split_at(lengths.near);
    let bits = cost(counts, near, far).wrapping_add(header.cost as u64);
    (
        Some(Dynamic {
            header,
            near: lengths.near,
        }),
        bits,
    )
}

fn weighed(counts: &[u32], lengths: &[u8]) -> u64 {
    let (mut i, mut bits) = (0, 0u64);
    'symbols: while i < counts.len().min(lengths.len()) {
        bits = bits.wrapping_add(counts[i].wrapping_mul(lengths[i] as u32) as u64);
        i += 1;
    }
    bits
}

fn cost(counts: &[u32; ALL], near: &[u8], far: &[u8]) -> u64 {
    weighed(&counts[..NEAR], near).wrapping_add(weighed(&counts[NEAR..], far))
}

fn extra_bits(counts: &[u32; ALL]) -> u64 {
    let (mut symbol, mut bits) = (0, counts[NEAR + 29] as u64 * 13);
    'symbols: while symbol < 29 {
        bits = bits
            .wrapping_add((counts[257 + symbol] as u64).wrapping_mul(length_extra(symbol) as u64))
            .wrapping_add(
                (counts[NEAR + symbol] as u64).wrapping_mul(distance_extra(symbol) as u64),
            );
        symbol += 1;
    }
    bits
}

/// Writes the tokens and the block's end. Returns whether all had codes.
fn write_tokens(tokens: &[u32], s: &Spelling, sink: &mut Sink) -> bool
{
    let written = sink.put_tokens(tokens, s);
    sink.put(s.end as u64, s.near[END] as u64);
    written == tokens.len()
}

fn write_fixed(tokens: &[u32], last: bool, t: &mut Tables, sink: &mut Sink) -> bool
{
    let Some(s) = Spelling::new(fixed_lengths(), fixed_distances(), t) else {
        return false
    };
    sink.put(last as u64 + 2, 3);
    write_tokens(tokens, &s, sink)
}

fn write_dynamic(
    tokens: &[u32],
    codes: &Dynamic,
    last: bool,
    t: &mut Tables,
    sink: &mut Sink,
) -> bool
{
    let (near, far) = codes.header.lengths.split_at(codes.near);
    let Some(s) = Spelling::new(near, far, t) else {
        return false
    };
    sink.put(last as u64 + 4, 3);
    codes.header.write(codes.near, sink);
    write_tokens(tokens, &s, sink)
}

/// Writes the bytes from `from` to `to` as they are, in one block or more.
pub(crate) fn write_stored(input: &[u8], from: usize, to: usize, last: bool, sink: &mut Sink)
{
    let mut at = from;
    'blocks: loop {
        let len = if to - at < MOST_STORED {
            to - at
        } else {
            MOST_STORED
        };
        let is_all = len == to - at;
        sink.put((last & is_all) as u64, 3);
        sink.align();
        sink.put(len as u64, 16);
        sink.put((MOST_STORED - len) as u64, 16);
        sink.put_bytes(&input[at..at + len]);
        if is_all {
            return;
        }
        at += len;
    }
}

/// Writes tokens that stand for the bytes from `from` to `to`, and are said to have these counts.
pub(crate) fn write_block(
    input: &[u8],
    from: usize,
    to: usize,
    tokens: &[u32],
    counts: &[u32; ALL],
    is_thorough: bool,
    last: bool,
    t: &mut Tables,
    sink: &mut Sink,
)
{
    let plain = Lengths::new(counts);
    let even = if is_thorough {
        Lengths::new(&smoothed(counts))
    } else {
        plain
    };
    let (mut codes, mut bits) = dynamic(&plain, counts);
    if is_thorough {
        let (other, fewer) = dynamic(&even, counts);
        if fewer < bits {
            (codes, bits) = (other, fewer);
        }
    }
    let fixed = cost(counts, fixed_lengths(), fixed_distances());
    if fixed <= bits {
        (codes, bits) = (None, fixed);
    }
    let len = (to - from) as u64;
    if bits.wrapping_add(extra_bits(counts)) / 8 < len.wrapping_add(len / 65535 * 5 + 5) {
        let place = sink.drain();
        let is_written = match &codes {
            Some(codes) => write_dynamic(tokens, codes, last, t, sink),
            None => write_fixed(tokens, last, t, sink),
        };
        if is_written {
            return;
        }
        sink.rewind(place);
    }
    write_stored(input, from, to, last, sink);
}
