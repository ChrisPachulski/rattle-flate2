// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// From zstream-rt, commit 4f65d5d5 (Apache-2.0). Changed for rattle_flate2: crate names.
//! The bits that were loaded and not yet taken.

use crate::twin::common::Code;

/// The low `count` bits of `word`, the next one lowest. The others are 0.
#[derive(Clone, Copy)]
pub struct Bits {
    pub word: u64,
    pub count: usize,
}

pub enum Found {
    Symbol(usize),
    /// The input ended first.
    Short,
    /// No code starts like this.
    Nothing,
}

impl Bits {
    /// Loads one byte.
    fn load(&mut self, input: &[u8], at: &mut usize)
    {
        self.word += (input[*at] as u64) << self.count;
        self.count += 8;
        *at += 1;
    }

    /// The next `k` bits as a number, or `None` if the input ends first. It loads no byte that it doesn't need.
    pub fn number(&mut self, k: usize, input: &[u8], at: &mut usize) -> Option<usize>
    {
        'load: while self.count < k {
            if *at == input.len() {
                return None;
            }
            self.load(input, at);
        }
        let number = self.word & ((1 << k) - 1);
        self.word >>= k;
        self.count -= k;
        Some(number as usize)
    }

    /// The next symbol of a prefix code
    pub fn symbol(&mut self, code: &Code, input: &[u8], at: &mut usize) -> Found
    {
        'load: loop {
            let (symbol, length) = code.find(self.word);
            if length != 0 && length <= self.count {
                self.word >>= length;
                self.count -= length;
                return Found::Symbol(symbol);
            }
            if self.count >= 15 {
                return Found::Nothing;
            }
            if *at == input.len() {
                return Found::Short;
            }
            self.load(input, at);
        }
    }
}

/// The low `k` bits of `word`, and the others.
#[inline(always)]
pub fn split(word: u64, k: usize) -> (u64, u64)
{
    (word & ((1 << k) - 1), word >> k)
}
