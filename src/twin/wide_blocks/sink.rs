// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// Copyright 2026 Anthropic PBC
// SPDX-License-Identifier: Apache-2.0

//! Bits into bytes, the lowest first.

use crate::twin::wide_blocks::spelling::{MOST_BITS, Spelling};
use crate::twin::wide_blocks::wide::put_wide;
use crate::twin::bytes::store64;
use crate::twin::common::Target;

const BUFFER: usize = 16384;

/// A place in a buffer. The bits of a byte that is not full wait in `word`.
#[derive(Clone, Copy)]
pub(crate) struct Cursor {
    pub(crate) at: usize,
    pub(crate) word: u64,
    pub(crate) count: u64,
}

impl Cursor {
    #[inline(always)]
    fn put(&mut self, value: u64, n: u64, buffer: &mut [u8])
    {
        let word = self.word | value << self.count;
        let count = self.count + n;
        store64(buffer, self.at, word);
        *self = Cursor {
            at: self.at + (count / 8) as usize,
            word: word >> (count & 56),
            count: count % 8,
        };
    }

    /// Writes up to `most` pairs of tokens from `from` on, while both fit a word and the buffer has room.
    /// Returns where it stopped.
    #[inline(never)]
    fn put_pairs(
        &mut self,
        tokens: &[u32],
        from: usize,
        most: usize,
        s: &Spelling,
        buffer: &mut [u8],
    ) -> usize
    {
        let (s, mut cursor, mut i) = (*s, *self, from);
        let end = from
            + ((tokens.len() - from) / 2)
                .min((buffer.len() - cursor.at) / 8)
                .min(most)
                * 2;
        'pairs: while i < end {
            let (low, n) = s.spell(tokens[i]);
            let (high, k) = s.spell(tokens[i + 1]);
            if n + k > MOST_BITS {
                break;
            }
            cursor.put(low | high << n, n + k, buffer);
            i += 2;
        }
        *self = cursor;
        i
    }

    /// The same, by sixteen tokens.
    #[inline(always)]
    fn put_turns(&mut self, tokens: &[u32], from: usize, s: &Spelling, buffer: &mut [u8]) -> usize
    {
        let mut cursor = [self.at as u64, self.word, self.count];
        let done = put_wide(
            tokens.split_at(from).1,
            &s.tables.codes,
            &s.tables.symbols,
            buffer,
            &mut cursor,
        );
        *self = Cursor {
            at: cursor[0] as usize,
            word: cursor[1],
            count: cursor[2],
        };
        from + done
    }
}

/// Moves the `at` bytes in the buffer to `out` if a word doesn't fit after them. Returns how many are left.
#[inline(always)]
fn make_room(buffer: &[u8], at: usize, out: &mut Target) -> usize
{
    if at <= buffer.len() - 8 {
        return at;
    }
    out.extend(&buffer[..at]);
    0
}

/// Bits go through a small buffer to `out`.
pub(crate) struct Sink<'a> {
    out: Target<'a>,
    buffer: Vec<u8>,
    cursor: Cursor,
}

impl<'a> Sink<'a> {
    pub(crate) fn new(out: &'a mut [u8], expected: usize) -> Sink<'a>
    {
        let buffer =
            vec![0; if expected < 64 { 64 } else if expected < BUFFER { expected } else { BUFFER }];
        Sink {
            out: Target::new(out),
            buffer,
            cursor: Cursor {
                at: 0,
                word: 0,
                count: 0,
            },
        }
    }

    /// Empties the buffer. It gives the place in the stream, to which `rewind` goes back.
    pub(crate) fn drain(&mut self) -> Cursor
    {
        let Cursor { at, word, count } = self.cursor;
        self.out.extend(&self.buffer[..at]);
        self.cursor = Cursor { at: 0, word, count };
        Cursor {
            at: self.out.len(),
            word,
            count,
        }
    }

    pub(crate) fn rewind(&mut self, place: Cursor)
    {
        self.out.extend(&self.buffer[..self.cursor.at]);
        self.out.truncate(place.at);
        self.cursor = Cursor {
            at: 0,
            word: place.word,
            count: place.count,
        };
    }

    /// Writes the `n` bits of `value`.
    #[inline]
    pub(crate) fn put(&mut self, value: u64, n: u64)
    {
        let mut cursor = self.cursor;
        cursor.at = make_room(&self.buffer, cursor.at, &mut self.out);
        cursor.put(value, n, &mut self.buffer);
        self.cursor = cursor;
    }

    /// Fills the last byte with zeros.
    pub(crate) fn align(&mut self)
    {
        self.put(0, (8 - self.cursor.count) % 8);
    }

    pub(crate) fn put_bytes(&mut self, bytes: &[u8])
    {
        self.out.extend(&self.buffer[..self.cursor.at]);
        self.out.extend(bytes);
        self.cursor.at = 0;
    }

    /// Writes the tokens up to the first that has no code. Returns how many.
    pub(crate) fn put_tokens(&mut self, tokens: &[u32], s: &Spelling) -> usize
    {
        let mut i = 0;
        'tokens: while i < tokens.len() {
            let (bits, n) = s.spell(tokens[i]);
            if n > MOST_BITS {
                break;
            }
            self.put(bits, n);
            // Eight pairs step past the tokens that stopped `put_wide`.
            i = self.cursor.put_pairs(
                tokens,
                i + 1,
                if s.is_wide { 8 } else { BUFFER },
                s,
                &mut self.buffer,
            );
            if s.is_wide {
                i = self.cursor.put_turns(tokens, i, s, &mut self.buffer);
            }
        }
        i
    }

    /// Gives the count of bytes.
    pub(crate) fn finish(self) -> usize
    {
        let Sink {
            mut out,
            buffer,
            cursor,
        } = self;
        out.extend(&buffer[..cursor.at]);
        out.finish()
    }
}
