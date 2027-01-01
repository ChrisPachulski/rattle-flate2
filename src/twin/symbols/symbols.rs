// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// From zstream-rt, commit 4f65d5d5 (Apache-2.0). Changed for rattle_flate2: crate names.
// Copyright 2026 Anthropic PBC
// SPDX-License-Identifier: Apache-2.0
// Changed for zstream

//! The data of a block.

use crate::twin::bytes::store16;
use crate::twin::common::{Bits, SLACK, copy, copy_exact, copy_short};
use crate::twin::symbols::table::{NUMBER, Step, Table};
use crate::twin::symbols::tables::{Tables, distances, lengths, literals};

/// What a loop keeps at hand of a table.
#[derive(Clone, Copy)]
struct View<'a> {
    table: &'a Table,
    mask: u64,
    steps: &'a [Step],
    totals: &'a [u8],
}

/// Literals or a short match, with no branch on which it is.
#[inline(always)]
fn write(window: &mut [u8], end: usize, step: &Step, distance: usize) -> usize
{
    store16(window, end, step.low);
    copy_short(
        window,
        end + step.count as usize,
        step.run as usize,
        distance,
    )
}

#[inline(always)]
fn view(table: &Table) -> View<'_>
{
    View {
        table,
        mask: table.mask(),
        steps: table.steps.as_slice(),
        totals: table.totals.as_slice(),
    }
}

/// A place in the input and the output, with the index of the next entry and its total.
#[derive(Clone, Copy)]
struct Place {
    bits: Bits,
    at: usize,
    total: u64,
    end: usize,
}

#[inline(always)]
fn place(view: View<'_>, bits: Bits, end: usize) -> Place
{
    let at = (bits.word & view.mask) as usize;
    Place {
        bits,
        at,
        total: view.totals[at] as u64,
        end,
    }
}

/// Takes an entry that is a whole step. The next lookup comes first, since everything waits for it.
#[inline(always)]
fn whole(main: View<'_>, p: Place, window: &mut [u8]) -> Option<Place>
{
    let mut next = place(main, p.bits.skip(p.total), p.end);
    let step = &main.steps[p.at];
    let mut distance = step.number(p.bits.word);
    if distance > p.end {
        if step.run > 0 {
            return None;
        }
        // Literals copy nothing, so they may do it from anywhere.
        distance = p.end;
    }
    next.end = write(window, p.end, step, distance);
    Some(next)
}

/// Takes a match whose length is at `p`, and whose distance is at `q`.
#[inline(always)]
fn split(main: View<'_>, back: View<'_>, p: Place, q: Place, window: &mut [u8]) -> Option<Place>
{
    let run = main.steps[p.at].number(p.bits.word);
    let mut next = place(
        main,
        p.bits.skip(p.total + q.total - 2 * NUMBER as u64),
        p.end,
    );
    let distance = back.steps[q.at].number(q.bits.word);
    if distance > p.end {
        return None;
    }
    next.end = copy(window, p.end, run, distance);
    Some(next)
}

/// Goes on while the tables have the symbols, the input has eight bytes and the output has room, but not past an error.
#[inline(never)]
fn fast(
    tables: &Tables,
    input: &[u8],
    bits: Bits,
    window: &mut [u8],
    end: usize,
) -> (Bits, usize)
{
    let (stop, last) = (input.len() - 8, window.len() - SLACK);
    let (main, back) = (view(&tables.main), view(&tables.back));
    let mut p = place(main, bits, end);
    'steps: while p.bits.next <= stop && p.end <= last {
        let mut q = p;
        q.bits = p.bits.refill(input);
        if q.total < NUMBER as u64 {
            let Some(next) = whole(main, q, window) else { break };
            p = next;
            if p.total < NUMBER as u64 {
                if let Some(next) = whole(main, p, window) {
                    p = next;
                }
            }
            continue;
        }
        if q.total == NUMBER as u64 {
            break;
        }
        let far = place(back, q.bits.skip(q.total - NUMBER as u64), q.end);
        if far.total == NUMBER as u64 {
            break;
        }
        let Some(next) = split(main, back, q, far, window) else { break };
        p = next;
    }
    (p.bits, p.end)
}

#[derive(Clone, Copy)]
enum Found {
    Entry(Step, u8),
    End(u64),
    Nothing,
}

/// The entry for the bits, also if the table has none.
#[inline(always)]
fn find(tables: &Tables, bits: Bits) -> Found
{
    let p = place(view(&tables.main), bits, 0);
    if p.total != NUMBER as u64 {
        return Found::Entry(tables.main.steps[p.at], p.total as u8);
    }
    let (symbol, length) = tables.main.code.find(bits.word);
    if length == 0 || symbol > 285 {
        Found::Nothing
    } else if symbol < 256 {
        Found::Entry(literals(symbol as u16, 1), length as u8)
    } else if symbol == 256 {
        Found::End(length as u64)
    } else {
        let (step, total) = lengths().entry(symbol - 257, length);
        Found::Entry(step, NUMBER + total)
    }
}

/// A step's literals, with no room to spare.
#[inline(always)]
fn put_literals(window: &mut [u8], end: usize, step: &Step) -> usize
{
    let count = step.count as usize;
    if window.len() - end >= 2 {
        store16(window, end, step.low);
    } else {
        crate::twin::bytes::put(window, end, step.low.to_le_bytes().split_at(count).0);
    }
    end + count
}

/// Takes an entry of any kind, anywhere.
#[inline(always)]
fn any(
    tables: &Tables,
    bits: Bits,
    step: Step,
    total: u8,
    window: &mut [u8],
    end: usize,
) -> Option<(Bits, usize)>
{
    let (bits, run, step, total) = if total < NUMBER {
        (bits, step.run as usize, step, total)
    } else {
        if (total - NUMBER) as u64 > bits.count {
            return None;
        }
        let after = bits.skip((total - NUMBER) as u64);
        let Some((back, more)) = tables.back.number(distances(), after) else {
            return None
        };
        (after, step.number(bits.word), back, more)
    };
    if total as u64 > bits.count {
        return None;
    }
    let room = window.len() - end;
    if run == 0 {
        if step.count as usize > room {
            return None;
        }
        return Some((bits.skip(total as u64), put_literals(window, end, &step)));
    }
    let distance = step.number(bits.word);
    if distance > end {
        return None;
    }
    if run > room {
        return None;
    }
    Some((
        bits.skip(total as u64),
        copy_exact(window, end, run, distance),
    ))
}

/// Goes on while the input has eight bytes and the output has room for a match, but not past an error or the end of the
/// block. It gives the place after the last whole step.
pub fn symbols(
    tables: &Tables,
    input: &[u8],
    mut bits: Bits,
    window: &mut [u8],
    mut end: usize,
) -> (Bits, usize)
{
    'turns: while input.len() - bits.next >= 8 && window.len() - end >= SLACK {
        let full = bits.refill(input);
        let Found::Entry(step, total) = find(tables, full) else { break };
        let Some(reached) = any(tables, full, step, total, window, end) else { break };
        (bits, end) = reached;
        if input.len() - bits.next >= 8 && window.len() - end >= SLACK {
            (bits, end) = fast(tables, input, bits, window, end);
        }
    }
    (bits, end)
}
