// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// From zstream-rt, commit 4f65d5d5 (Apache-2.0). Changed for rattle_flate2: crate names.
// Copyright 2026 Anthropic PBC
// SPDX-License-Identifier: Apache-2.0
// Changed for zstream

//! Writes literals and matches as the blocks of a deflate stream.

use crate::twin::shim::Zeroed;
mod block;
mod codes;
mod cuts;
mod header;
mod lengths;
mod sink;
mod spelling;
mod third_party;
mod tokens;

pub use crate::twin::common::{distance_extra, length_extra, length_symbol};
pub use cuts::log;
pub use tokens::{ALL, NEAR};
use block::{write_block, write_stored};
use crate::twin::common::distance_symbol;
use cuts::Marks;
use sink::Sink;
use spelling::Tables;
use tokens::{move_down, span};

/// Writes stored blocks for the bytes from `start` on, and gives how many bytes they take. What is before `start` came
/// before.
pub fn store(input: &[u8], start: usize, last: bool, out: &mut [u8]) -> usize
{
    let mut sink = Sink::new(out, 0);
    write_stored(input, start, input.len(), last, &mut sink);
    sink.align();
    sink.finish()
}

/// Blocks for `input` that are being written, from the byte `start` on. Those so far stand for the bytes up to `from`, and
/// the tokens that wait for those after.
pub struct Blocks<'a> {
    input: &'a [u8],
    start: usize,
    from: usize,
    tokens: Vec<u32>,
    count: usize,
    sink: Sink<'a>,
    tables: Box<Tables>,
    // What follows only guides choices.
    seen: [u32; ALL],
    marks: Marks,
    apart: usize,
    is_thorough: bool,
}

impl<'a> Blocks<'a> {
    /// They go to the start of `out`. Up to `capacity` tokens wait, and blocks may end about
    /// `apart` tokens apart. A thorough writer tries more codes.
    pub fn new(
        input: &'a [u8],
        start: usize,
        out: &'a mut [u8],
        capacity: usize,
        apart: usize,
        is_thorough: bool,
    ) -> Blocks<'a>
    {
        let mut tokens = Vec::new();
        tokens.extend_zeroed(capacity);
        let (sink, tables, marks) = (
            Sink::new(out, input.len()),
            Box::new(Tables::new()),
            Marks::new(),
        );
        Blocks {
            input,
            start,
            from: start,
            tokens,
            count: 0,
            sink,
            tables,
            seen: [0; ALL],
            marks,
            apart,
            is_thorough,
        }
    }

    /// How many more tokens fit.
    #[inline(always)]
    pub fn room(&self) -> usize
    {
        self.tokens.len() - self.count
    }

    #[inline(always)]
    fn push(&mut self, token: u32)
    {
        self.tokens[self.count] = token;
        self.count += 1;
    }

    #[inline(always)]
    fn see(&mut self, symbol: usize, times: u32)
    {
        self.seen[symbol] = self.seen[symbol].wrapping_add(times);
    }

    #[inline(always)]
    pub fn literal(&mut self, byte: u8)
    {
        self.push(byte as u32);
        self.see(byte as usize, 1);
    }

    /// The bytes from `from` to `to`, each as a literal.
    #[inline(always)]
    pub fn literals(&mut self, from: usize, to: usize)
    {
        let (input, mut at) = (self.input, from);
        if at < to {
            'pairs: while to - at > 2 {
                self.pair(input[at], input[at + 1], 1);
                at += 2;
            }
            self.pair(input[at], input[to - 1], (to - 1 - at) as u32);
        }
    }

    /// A literal, and a second in the same token if `more` is 1.
    #[inline(always)]
    pub fn pair(&mut self, one: u8, two: u8, more: u32)
    {
        self.push(one as u32 + (256 + two as u32) * more * 0x80_0000);
        self.see(one as usize, 1);
        self.see(two as usize, more);
    }

    #[inline(always)]
    pub fn repeat(&mut self, distance: usize, len: usize)
    {
        let (near, far) = (257 + length_symbol(len), distance_symbol(distance));
        self.push((len + 253 + (distance - 1) * 512 + (far + 1) * 0x100_0000) as u32);
        self.see(near, 1);
        self.see(NEAR + far, 1);
    }

    /// A literal if `len` is 1 and else a match. It works out both and then selects, so it needs no jump.
    #[inline(always)]
    pub fn either(&mut self, byte: u8, distance: usize, len: usize)
    {
        // The remainder keeps a match's length, and makes 1 a length too.
        let (near, far) = (
            257 + length_symbol((len + 253) % 256 + 3),
            distance_symbol(distance),
        );
        let repeat = (len + 253 + (distance - 1) * 512 + (far + 1) * 0x100_0000) as u32;
        let token = if len < 3 { byte as u32 } else { repeat };
        self.push(token);
        // A literal's token is below every length symbol, and a match's is above.
        self.see(near.min(token as usize), 1);
        self.see(NEAR + far, (len >= 3) as u32);
    }

    /// How often each symbol was seen so far, modulo 2^32. Those of distances start at `NEAR`.
    #[inline(always)]
    pub fn seen(&self) -> &[u32; ALL] {
        &self.seen
    }

    /// Makes room for so many tokens. A block of tokens ends only where this was called, or with the input.
    pub fn reserve(&mut self, at: usize, room: usize)
    {
        if self.room() < room {
            self.write_front();
            if self.room() < room.max(self.count) {
                self.write_rest(at);
            }
        } else if self
            .count
            .wrapping_sub(self.marks.place(self.marks.len() - 1))
            >= self.apart
        {
            self.marks.add(self.count, &self.seen);
        }
    }

    /// Gives how many bytes the blocks take, which may be more than fits. If they aren't the last ones of the stream, an
    /// empty stored block fills the last byte.
    pub fn finish(mut self, last: bool) -> usize
    {
        self.write_front();
        let counts = self.marks.since(0, &self.seen);
        let Blocks {
            input,
            from,
            tokens,
            count,
            mut sink,
            mut tables,
            is_thorough,
            ..
        } = self;
        write_block(
            input,
            from,
            input.len(),
            &tokens[..count],
            &counts,
            is_thorough,
            last,
            &mut tables,
            &mut sink,
        );
        if !last {
            write_stored(input, input.len(), input.len(), false, &mut sink);
        }
        sink.align();
        sink.finish()
    }

    /// Writes all the blocks that the tokens should be cut into but the last.
    fn write_front(&mut self)
    {
        self.marks.add(self.count, &self.seen);
        let done = write_parts(
            self.input,
            &mut self.from,
            &self.tokens[..self.count],
            &mut self.marks,
            self.is_thorough,
            &mut self.tables,
            &mut self.sink,
        );
        move_down(&mut self.tokens, done, self.count);
        self.count -= done;
    }

    /// Writes the tokens as one block.
    fn write_rest(&mut self, to: usize)
    {
        if self.count > 0 {
            let (tokens, counts) = (&self.tokens[..self.count], self.marks.since(0, &self.seen));
            let (t, sink) = (&mut self.tables, &mut self.sink);
            write_block(
                self.input,
                self.from,
                to,
                tokens,
                &counts,
                self.is_thorough,
                false,
                t,
                sink,
            );
            (self.from, self.count) = (to, 0);
        }
        self.marks.start_at(self.marks.len() - 1);
    }
}

/// Does that for `write_front`. Returns how many tokens it wrote.
fn write_parts(
    input: &[u8],
    from: &mut usize,
    tokens: &[u32],
    marks: &mut Marks,
    is_thorough: bool,
    t: &mut Tables,
    sink: &mut Sink,
) -> usize
{
    let ends = marks.plan();
    let (mut mark, mut done) = (0, 0);
    'blocks: loop {
        let next = ends[mark] as usize;
        let end = marks.place(next);
        if next <= mark || next + 1 >= marks.len() || end < done || end > tokens.len() {
            break;
        }
        let part = &tokens[done..end];
        let to = *from + span(part, input.len());
        write_block(
            input,
            *from,
            to,
            part,
            &marks.between(mark, next),
            is_thorough,
            false,
            t,
            sink,
        );
        (*from, mark, done) = (to, next, end);
    }
    marks.start_at(mark);
    done
}
