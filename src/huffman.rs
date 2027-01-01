//! Codes in both directions: tables that decode one, and the best lengths for one.

use crate::bits::reverse;

pub const MAX_BITS: usize = 15;

// A table's entry has the number of input bits that it stands for in bits 0 to 4, which includes the
// extra bits of a length or a distance. Bits 8 to 11 have the length of the first code word alone,
// and bits 16 to 31 a value.

/// Two literals: the first is the value's low byte.
pub const PAIR: u32 = 1 << 5;
/// The value is the least length or distance, and extra bits are added.
pub const BASE: u32 = 1 << 12;
pub const END_OF_BLOCK: u32 = 1 << 13;
pub const INVALID: u32 = 1 << 14;
/// The value is where a second table starts. Bits 8 to 11 are the bits of its index.
pub const LINK: u32 = 1 << 15;
pub const NOT_LITERAL: u32 = BASE | END_OF_BLOCK | INVALID | LINK;

const INVALID_ENTRY: u32 = INVALID | 1 << 8 | 1;

pub fn total_bits(entry: u32) -> u32 {
    entry & 31
}

pub fn code_bits(entry: u32) -> u32 {
    (entry >> 8) & 15
}

pub fn value(entry: u32) -> usize {
    (entry >> 16) as usize
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];

#[derive(Clone, Copy, PartialEq)]
pub enum Alphabet {
    CodeLengths,
    Literals,
    Distances,
}

fn entry(alphabet: Alphabet, symbol: usize, bits: usize) -> u32 {
    let (value, extra, kind) = match alphabet {
        Alphabet::CodeLengths => (symbol as u32, 0, 0),
        Alphabet::Literals => {
            if symbol < 256 {
                (symbol as u32, 0, 0)
            } else if symbol == 256 {
                (0, 0, END_OF_BLOCK)
            } else if symbol < 286 {
                (LENGTH_BASE[symbol - 257] as u32, LENGTH_EXTRA[symbol - 257] as u32, BASE)
            } else {
                (0, 0, INVALID)
            }
        }
        Alphabet::Distances => {
            if symbol < 4 {
                (symbol as u32 + 1, 0, BASE)
            } else if symbol < 30 {
                let extra = symbol as u32 / 2 - 1;
                (((2 + (symbol as u32 & 1)) << extra) + 1, extra, BASE)
            } else {
                (0, 0, INVALID)
            }
        }
    };
    value << 16 | kind | (bits as u32) << 8 | (bits as u32 + extra)
}

/// Joins two literals into one entry where both have room in the first table.
pub fn pair_literals(root: usize, table: &mut [u32]) {
    // The second one's index is lower, so from the top down it is still a single literal.
    for index in (0..1usize << root).rev() {
        let first = table[index];
        if first & NOT_LITERAL != 0 {
            continue;
        }
        let second = table[index >> total_bits(first)];
        let total = total_bits(first) + total_bits(second);
        if second & (NOT_LITERAL | PAIR) == 0 && total <= root as u32 {
            table[index] = (value(second) as u32) << 24 | (first & 0xFFFF_FF00) | PAIR | total;
        }
    }
}

/// Makes the table for a code from its lengths, where 0 means not used. The first root bits of the
/// input are the index, and a longer code goes on in a second table. The result is false for lengths
/// that zlib refuses: those of no prefix code, and those of an incomplete one. A code with nothing in
/// it, or with one symbol of one bit, is fine unless it is for code lengths. What it lacks is
/// INVALID.
pub fn make_table(alphabet: Alphabet, lengths: &[u8], root: usize, table: &mut [u32]) -> bool {
    let mut count = [0usize; MAX_BITS + 1];
    let mut max = 0;
    for len in lengths.iter() {
        count[*len as usize] += 1;
        max = max.max(*len as usize);
    }
    table[..1 << root].fill(INVALID_ENTRY);
    if max == 0 {
        return true;
    }
    let mut left = 1usize;
    for used in count[1..].iter() {
        left *= 2;
        if *used > left {
            return false;
        }
        left -= *used;
    }
    if left > 0 && (alphabet == Alphabet::CodeLengths || max != 1) {
        return false;
    }

    // The symbols by length.
    let mut next = [0usize; MAX_BITS + 2];
    for len in 1..MAX_BITS + 1 {
        next[len + 1] = next[len] + count[len];
    }
    let mut sorted = [0u16; 320];
    for (symbol, len) in lengths.iter().enumerate() {
        if *len != 0 {
            sorted[next[*len as usize]] = symbol as u16;
            next[*len as usize] += 1;
        }
    }

    let mut code = 0u32;
    let mut at = 0;
    let mut used = 1 << root;
    let (mut prefix, mut start, mut index_bits) = (usize::MAX, 0, 0);
    for len in 1..max + 1 {
        for _ in 0..count[len] {
            let symbol = sorted[at] as usize;
            at += 1;
            let reversed = reverse(code, len as u32) as usize;
            code += 1;
            if len <= root {
                let e = entry(alphabet, symbol, len);
                let mut i = reversed;
                while i < 1 << root {
                    table[i] = e;
                    i += 1 << len;
                }
                continue;
            }
            if reversed & ((1 << root) - 1) != prefix {
                prefix = reversed & ((1 << root) - 1);
                // As few bits as hold all the codes with this prefix.
                index_bits = len - root;
                let mut room = 1usize << index_bits;
                // The codes of this length that have an earlier prefix are done.
                let mut here = count[len] - (code as usize - 1 - first_code(&count, len));
                while index_bits + root < max && here < room {
                    room = (room - here) * 2;
                    index_bits += 1;
                    here = count[index_bits + root];
                }
                start = used;
                used += 1 << index_bits;
                table[prefix] = (start as u32) << 16 | LINK | (index_bits as u32) << 8 | root as u32;
            }
            let e = entry(alphabet, symbol, len - root);
            let mut i = reversed >> root;
            while i < 1 << index_bits {
                table[start + i] = e;
                i += 1 << (len - root);
            }
        }
        code <<= 1;
    }
    true
}

/// The first code of a length.
fn first_code(count: &[usize; MAX_BITS + 1], len: usize) -> usize {
    let mut code = 0;
    for shorter in 1..len {
        code = (code + count[shorter]) * 2;
    }
    code
}

/// Finds the lengths of a code that makes the symbols with these frequencies short, with none longer
/// than limit. At least two symbols get a code, since some decoders want a complete one.
pub fn best_lengths(frequencies: &[u32], limit: usize, lengths: &mut [u8]) {
    lengths.fill(0);
    let mut used: Vec<(u32, u16)> = Vec::with_capacity(frequencies.len());
    for (symbol, frequency) in frequencies.iter().enumerate() {
        if *frequency > 0 {
            used.push((*frequency, symbol as u16));
        }
    }
    let mut unused = 0;
    while used.len() < 2 {
        if frequencies[unused] == 0 {
            used.push((1, unused as u16));
        }
        unused += 1;
    }
    used.sort();
    let mut depths: Vec<usize> = used.iter().map(|u| u.0 as usize).collect();
    huffman_depths(&mut depths);

    let mut count = [0usize; 64];
    for depth in depths.iter() {
        count[(*depth).min(limit)] += 1;
    }
    // Cutting off the longest codes takes more than there is, so shorter ones have to grow.
    let mut total: usize = 0;
    for len in 1..limit + 1 {
        total += count[len] << (limit - len);
    }
    while total > 1 << limit {
        count[limit] -= 1;
        let mut len = limit - 1;
        while count[len] == 0 {
            len -= 1;
        }
        count[len] -= 1;
        count[len + 1] += 2;
        total -= 1;
    }
    // The rarest symbols get the longest codes.
    let mut len = limit;
    for (_, symbol) in used.iter() {
        while count[len] == 0 {
            len -= 1;
        }
        lengths[*symbol as usize] = len as u8;
        count[len] -= 1;
    }
}

/// Replaces sorted frequencies by the depths of their leaves in a Huffman tree, in place. This is
/// Moffat and Katajainen's algorithm.
fn huffman_depths(a: &mut [usize]) {
    let n = a.len();
    a[0] += a[1];
    let (mut root, mut leaf) = (0, 2);
    for next in 1..n - 1 {
        if leaf >= n || a[root] < a[leaf] {
            a[next] = a[root];
            a[root] = next;
            root += 1;
        } else {
            a[next] = a[leaf];
            leaf += 1;
        }
        if leaf >= n || (root < next && a[root] < a[leaf]) {
            a[next] += a[root];
            a[root] = next;
            root += 1;
        } else {
            a[next] += a[leaf];
            leaf += 1;
        }
    }
    // Now the inner nodes have their parents. This gives them their depths.
    a[n - 2] = 0;
    for next in (0..n - 2).rev() {
        a[next] = a[a[next]] + 1;
    }
    let (mut inner, mut next) = (n - 1, n);
    let (mut available, mut depth) = (1, 0);
    while available > 0 {
        let mut used = 0;
        while inner > 0 && a[inner - 1] == depth {
            used += 1;
            inner -= 1;
        }
        while available > used {
            next -= 1;
            a[next] = depth;
            available -= 1;
        }
        available = 2 * used;
        depth += 1;
    }
}

/// The codes for some lengths, with their first bit lowest.
pub fn codes(lengths: &[u8], out: &mut [u16]) {
    let mut count = [0usize; MAX_BITS + 1];
    for len in lengths.iter() {
        count[*len as usize] += 1;
    }
    let mut next = [0u32; MAX_BITS + 1];
    for len in 1..MAX_BITS + 1 {
        next[len] = first_code(&count, len) as u32;
    }
    for (symbol, len) in lengths.iter().enumerate() {
        if *len != 0 {
            out[symbol] = reverse(next[*len as usize], *len as u32) as u16;
            next[*len as usize] += 1;
        }
    }
}
