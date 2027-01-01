// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// Copyright 2026 Anthropic PBC
// SPDX-License-Identifier: Apache-2.0

//! The search by one table in passes over a stretch: hash every place, look each up, find the next place with a
//! candidate from each, and follow those. The first and the third are in AVX-512.

use crate::twin::deflate::one_table::{Table, hash};
use crate::twin::deflate::{LONGEST, REACH, STRETCH};
use crate::twin::wide_blocks::Blocks;
use crate::twin::bytes::{extend_match, load128, match16};
use crate::twin::shim::chunk_at_mut;

/// So many bytes come before a stretch in its window.
const BEHIND: usize = REACH + 1;

/// The hash of each place from `from` on.
fn hash_pass(data: &[u8], from: usize, key: u64, hashes: &mut [u64; STRETCH])
{
    let mut i = 0;
    'places: while i < STRETCH {
        hashes[i] = hash(data, from + i, key);
        i += 1;
    }
}

/// For each place, the next one whose distance is in reach, above 16 bits, and where that leads in the window.
/// If there is none within 16 places, it gives the place after those, and a lead that is no greater than it.
fn next_pass(distances: &[u32; STRETCH], next: &mut [u32; STRETCH])
{
    let (mut i, mut least) = (STRETCH, STRETCH as u32 * 0x1_0001);
    'places: while i > 0 {
        i -= 1;
        let back = distances[i].wrapping_sub(1);
        least = least.min(
            i as u32 * 0x1_0001
                + if back < 0x8000 {
                    0x8000 - back
                } else {
                    0x10_0000
                },
        );
        next[i] = least;
    }
}

/// Takes apart what `next_pass` gave for a place.
#[inline(always)]
fn next_from(next: &[u32; STRETCH], i: usize) -> (usize, usize)
{
    ((next[i] / 0x1_0000) as usize, (next[i] % 0x1_0000) as usize)
}

pub(crate) struct Passes {
    hashes: [u64; STRETCH],
    distances: [u32; STRETCH],
    next: [u32; STRETCH],
    literals: [u8; STRETCH + 16],
}

impl Passes {
    pub(crate) fn new() -> Passes {
        Passes {
            hashes: [0; STRETCH],
            distances: [0; STRETCH],
            next: [0; STRETCH],
            literals: [0; STRETCH + 16],
        }
    }

    #[inline(always)]
    fn look_up_eight(&mut self, from: usize, table: &mut Table)
    {
        let mut i = 0;
        'places: while i < 8 {
            self.distances[from + i] = table.swap(self.hashes[from + i]);
            i += 1;
        }
    }

    #[inline(never)]
    fn look_up(&mut self, mut from: usize, table: &mut Table) {
        let mut table = table.reborrow();
        'places: while from <= STRETCH - 8 {
            self.look_up_eight(from, &mut table);
            from += 8;
        }
    }

    /// Hashes and looks up the stretch at `start`.
    pub(crate) fn begin(&mut self, data: &[u8], start: usize, table: &mut Table)
    {
        hash_pass(data, start, table.key, &mut self.hashes);
        self.look_up(0, table);
    }

    /// Finds tokens from `at` to the end of the stretch at `start` or beyond, and returns where they end. If
    /// it goes on, it begins the next stretch meanwhile, which fills the time that a match waits for memory.
    #[inline(never)]
    pub(crate) fn finish(
        &mut self,
        data: &[u8],
        start: usize,
        at: usize,
        goes_on: bool,
        table: &mut Table,
        blocks: &mut Blocks,
    ) -> usize
    {
        next_pass(&self.distances, &mut self.next);
        let mut ahead = STRETCH;
        if goes_on {
            hash_pass(data, start + STRETCH, table.key, &mut self.hashes);
            ahead = 0;
        }
        let (window, mut i, mut count) = (data.split_at(start - BEHIND).1, at - start, 0);
        let mut held = table.reborrow();
        'places: while i < STRETCH {
            let (place, from) = next_from(&self.next, i);
            let literals = load128(window, BEHIND + i);
            blocks.run(literals, place - i, window[BEHIND + place - 1]);
            *chunk_at_mut(&mut self.literals, count) = literals;
            (i, count) = (place, count + (place - i));
            if place < from {
                let len = match16(window, BEHIND + i, from);
                let len = if len < 16 {
                    len
                } else {
                    extend_match(window, BEHIND + i, from, 16, LONGEST)
                };
                if len >= 4 {
                    blocks.repeat(BEHIND + i - from, len);
                    i += len;
                } else {
                    blocks.literal(window[BEHIND + i]);
                    i += 1;
                }
            }
            if ahead <= STRETCH - 8 {
                self.look_up_eight(ahead, &mut held);
                ahead += 8;
            }
        }
        self.look_up(ahead, table);
        blocks.see_all(&self.literals[..count]);
        start + i
    }
}
