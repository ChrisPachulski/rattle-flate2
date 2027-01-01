// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// From zstream-rt, commit 4f65d5d5 (Apache-2.0). Changed for rattle_flate2: crate names.
// Copyright 2026 Anthropic PBC
// SPDX-License-Identifier: Apache-2.0
// Changed for zstream

//! A table of what the next bits of the input stand for.

use crate::twin::common::{Bits, Code};

/// Writes `count` literals, and then copies `run` bytes from `number` back.
/// In an entry that only gives a number, `count` is the symbol.
#[derive(Clone, Copy)]
pub struct Step {
    /// The literals, or the mask of the extra bits.
    pub low: u16,
    pub base: u16,
    /// The bits before the extra bits.
    pub before: u16,
    pub count: u8,
    pub run: u8,
}

impl Step {
    #[inline(always)]
    pub fn number(&self, word: u64) -> usize
    {
        self.base as usize + (word >> self.before & self.low as u64) as usize
    }
}

/// Symbols that stand for numbers: a base, plus extra bits that follow the code.
#[derive(Clone, Copy)]
pub struct Numbers {
    pub bases: &'static [u16],
    pub extras: &'static [u8],
}

impl Numbers {
    /// The step of a symbol whose extra bits follow `before` others, and all the bits that it takes.
    #[inline(always)]
    pub fn entry(self, symbol: usize, before: usize) -> (Step, u8)
    {
        let extra = self.extras[symbol];
        let (low, base) = ((1 << extra) - 1, self.bases[symbol]);
        (
            Step {
                low,
                base,
                before: before as u16,
                count: symbol as u8,
                run: 0,
            },
            before as u8 + extra,
        )
    }
}

/// The total of an entry that only gives a number has this added. Alone, it marks an entry that says nothing.
pub const NUMBER: u8 = 128;

/// Indexed by the next `bits` bits. The bits that each entry takes are kept apart, since the next lookup waits for them.
pub struct Table {
    pub code: Code,
    pub bits: usize,
    pub steps: Vec<Step>,
    pub totals: Vec<u8>,
}

impl Table {
    /// One that has no room yet
    pub fn new() -> Table {
        Table {
            code: Code::new(),
            bits: 0,
            steps: Vec::new(),
            totals: Vec::new(),
        }
    }

    /// Makes room for `most` bits. It forgets its entries.
    pub fn make(&mut self, most: usize)
    {
        let step = Step {
            low: 0,
            base: 0,
            before: 0,
            count: 0,
            run: 0,
        };
        self.steps = vec![step; 1 << most];
        self.totals = vec![0; 1 << most];
    }

    pub fn clear(&mut self)
    {
        self.bits = 0;
        self.totals[0] = NUMBER;
    }

    /// Takes one more bit, which no entry depends on.
    pub fn widen(&mut self)
    {
        let size = 1 << self.bits;
        let (from, to) = self.steps.as_mut_slice().split_at_mut(size);
        to.split_at_mut(size).0.copy_from_slice(from);
        let (from, to) = self.totals.as_mut_slice().split_at_mut(size);
        to.split_at_mut(size).0.copy_from_slice(from);
        self.bits += 1;
    }

    pub fn fill(&mut self, numbers: Numbers, bits: usize)
    {
        self.clear();
        'levels: while self.bits < bits {
            self.widen();
            let mut k = self.code.first[self.bits] as usize;
            'symbols: while k < self.code.first[self.bits + 1] as usize {
                let symbol = self.code.sorted[k] as usize;
                if symbol < numbers.bases.len() {
                    let (step, total) = numbers.entry(symbol, self.bits);
                    let at = self.code.words[k] as usize;
                    self.steps[at] = step;
                    self.totals[at] = NUMBER + total;
                }
                k += 1;
            }
        }
    }

    /// Takes a code and its entries by `bits` bits.
    #[inline(always)]
    pub fn load(&mut self, code: &Code, entries: &([Step; 512], [u8; 512]), bits: usize)
    {
        self.code.lengths = code.lengths;
        self.code.symbols = code.symbols;
        self.code.used = code.used;
        self.code.first = code.first;
        self.code.sorted = code.sorted;
        self.code.words = code.words;
        self.bits = bits;
        let size = 1 << bits;
        let (steps, totals) = (entries.0.as_slice(), entries.1.as_slice());
        self.steps.as_mut_slice().split_at_mut(size).0.copy_from_slice(steps.split_at(size).0);
        self.totals.as_mut_slice().split_at_mut(size).0.copy_from_slice(totals.split_at(size).0);
    }

    #[inline(always)]
    pub fn mask(&self) -> u64
    {
        (1 << self.bits) - 1
    }

    /// The symbol that the bits start with, if it is one of `numbers`.
    #[inline(always)]
    pub fn number(&self, numbers: Numbers, bits: Bits) -> Option<(Step, u8)>
    {
        let at = (bits.word & self.mask()) as usize;
        if self.totals[at] > NUMBER {
            return Some((self.steps[at], self.totals[at] - NUMBER));
        }
        let (symbol, length) = self.code.find(bits.word);
        if length == 0 || symbol >= numbers.bases.len() {
            None
        } else {
            Some(numbers.entry(symbol, length))
        }
    }
}
