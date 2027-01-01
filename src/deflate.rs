//! Compresses to deflate, about as zlib does at level 6: chains of earlier places with the same four
//! bytes, and a match waits for a longer one that starts at the next byte. The search follows fewer
//! links than zlib's, but picks them better, so the size is a few hundredths off at most.

use crate::bits::{CODE_LENGTH_ORDER, WINDOW, fixed_literal_lengths, word};
use crate::huffman::{best_lengths, codes};

const MIN_MATCH: usize = 4;
const MAX_MATCH: usize = 258;
/// More input than one step looks at. Until the end, a step waits for this much.
const LOOKAHEAD: usize = MAX_MATCH + MIN_MATCH + 1;
const BUFFER: usize = 6 * WINDOW;
const HASH_BITS: u32 = 15;

/// A match this long is taken at once.
const MAX_LAZY: usize = 16;
/// After a match this long, the search for a longer one is a quarter as deep.
const GOOD: usize = 8;
/// A match this long ends the search.
const NICE: usize = 128;
const CHAIN: usize = 32;

const BLOCK_SYMBOLS: usize = 16384;
const MAX_STORED: usize = 65535;
const END_OF_BLOCK: usize = 256;

/// Set in a symbol that is a match. Bits 16 to 23 are then its length less 3, and bits 0 to 14 its
/// distance less 1.
const MATCH: u32 = 1 << 31;

struct BitWriter {
    hold: u64,
    bits: u32,
}

impl BitWriter {
    /// Adds up to 48 bits.
    fn put(&mut self, out: &mut Vec<u8>, value: u64, bits: u32) {
        self.hold |= value << self.bits;
        self.bits += bits;
        let bytes = (self.bits / 8) as usize;
        out.extend_from_slice(&self.hold.to_le_bytes()[..bytes]);
        self.hold = if bytes == 8 { 0 } else { self.hold >> (bytes * 8) };
        self.bits %= 8;
    }

    fn align(&mut self, out: &mut Vec<u8>) {
        if self.bits > 0 {
            self.put(out, 0, 8 - self.bits);
        }
    }
}

pub struct Deflate {
    buffer: Vec<u8>,
    /// Input before this is done, and the rest up to end is ahead.
    at: usize,
    end: usize,
    /// The position in the stream of the buffer's first byte.
    base: u64,
    /// The position in the stream where the block starts. Its text may have left the buffer.
    block_start: u64,
    /// The last position with each hash, modulo 2^32. A wrong one does no harm, since the bytes are
    /// compared.
    heads: Box<[u32; 1 << HASH_BITS]>,
    /// For each position in the window, how far back the one before it with the same hash is, or 0.
    links: Box<[u16; WINDOW]>,
    /// The byte before at has no symbol yet, and perhaps a match.
    waiting: bool,
    waiting_length: usize,
    waiting_distance: usize,
    symbols: Vec<u32>,
    literal_counts: [u32; 286],
    distance_counts: [u32; 30],
    writer: BitWriter,
}

fn length_symbol(length: usize) -> (usize, u32, u32) {
    let l = length as u32 - 3;
    if l == 255 {
        return (285, 0, 0);
    }
    if l < 8 {
        return (257 + l as usize, 0, 0);
    }
    let extra = 29 - l.leading_zeros();
    (257 + (4 * extra + (l >> extra)) as usize, l & ((1 << extra) - 1), extra)
}

fn distance_symbol(distance: usize) -> (usize, u32, u32) {
    let d = distance as u32 - 1;
    if d < 4 {
        return (d as usize, 0, 0);
    }
    let extra = 30 - d.leading_zeros();
    ((2 * extra + (d >> extra)) as usize, d & ((1 << extra) - 1), extra)
}

fn four(bytes: &[u8], at: usize) -> u32 {
    match bytes[at..at + 4].try_into() {
        Ok(four) => u32::from_le_bytes(four),
        Err(_) => 0,
    }
}

/// How many bytes are the same at two places, up to limit.
fn common(bytes: &[u8], a: usize, b: usize, limit: usize) -> usize {
    let mut n = 0;
    while n + 8 <= limit {
        let different = word(bytes, a + n) ^ word(bytes, b + n);
        if different != 0 {
            return n + (different.trailing_zeros() / 8) as usize;
        }
        n += 8;
    }
    while n < limit && bytes[a + n] == bytes[b + n] {
        n += 1;
    }
    n
}

impl Deflate {
    pub fn new() -> Deflate {
        Deflate {
            buffer: vec![0; BUFFER],
            at: 0,
            end: 0,
            base: 0,
            block_start: 0,
            heads: Box::new([0; 1 << HASH_BITS]),
            links: Box::new([0; WINDOW]),
            waiting: false,
            waiting_length: 0,
            waiting_distance: 0,
            symbols: Vec::with_capacity(BLOCK_SYMBOLS),
            literal_counts: [0; 286],
            distance_counts: [0; 30],
            writer: BitWriter { hold: 0, bits: 0 },
        }
    }

    /// Takes all of the input. What is finished of the output is added to out.
    pub fn write(&mut self, input: &[u8], out: &mut Vec<u8>) {
        let mut rest = input;
        while !rest.is_empty() {
            if self.end == BUFFER {
                self.slide();
            }
            let count = rest.len().min(BUFFER - self.end);
            self.buffer[self.end..self.end + count].copy_from_slice(&rest[..count]);
            self.end += count;
            rest = &rest[count..];
            self.compress(LOOKAHEAD, out);
        }
    }

    /// Adds all output for the input so far, so that a decoder has every byte.
    pub fn flush(&mut self, out: &mut Vec<u8>) {
        self.compress(1, out);
        if !self.symbols.is_empty() {
            self.end_block(false, out);
        }
        self.stored_header(0, false, out);
    }

    /// Ends the stream.
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        self.compress(1, out);
        self.end_block(true, out);
        self.writer.align(out);
    }

    /// Makes room at the buffer's end. The block's text stays while it might be stored.
    fn slide(&mut self) {
        let mut from = self.at.saturating_sub(WINDOW);
        let block = self.block_length(self.at);
        if block <= MAX_STORED {
            from = from.min(self.at - block);
        }
        self.buffer.copy_within(from..self.end, 0);
        self.at -= from;
        self.end -= from;
        self.base += from as u64;
    }

    /// The length of the block, if it ends before a place in the buffer.
    fn block_length(&self, end: usize) -> usize {
        (self.base + end as u64 - self.block_start) as usize
    }

    /// The position in the stream of a place in the buffer, modulo 2^32.
    fn position(&self, at: usize) -> u32 {
        (self.base + at as u64) as u32
    }

    /// Remembers the position, and returns how far back the last one with the same hash is, or 0.
    fn insert(&mut self, at: usize) -> usize {
        let hash = (four(&self.buffer, at).wrapping_mul(0x9E37_79B1) >> (32 - HASH_BITS)) as usize;
        let position = self.position(at);
        let back = position.wrapping_sub(self.heads[hash]) as usize;
        self.heads[hash] = position;
        // The first position of all is 0 too, like a head that isn't set. Both reach back to it.
        let back = if back <= WINDOW && back <= at { back } else { 0 };
        self.links[position as usize % WINDOW] = (back % WINDOW) as u16;
        back
    }

    /// The longest match that is longer than the given one, if any, from a chain's start on.
    ///
    /// Any four bytes of the best match so far are in a longer one too, at the same place. So the
    /// search goes on along the chain of those four whose last place is the farthest.
    fn longest_match(&self, first: usize, than: usize) -> (usize, usize) {
        let bytes = self.buffer.as_slice();
        let at = self.at;
        let limit = MAX_MATCH.min(self.end - at);
        let mut chain = if than >= GOOD { CHAIN / 4 } else { CHAIN };
        let (mut best, mut distance) = (than, 0);
        let mut back = first;
        if best >= limit {
            return (best, 0);
        }
        let start = four(bytes, at);
        let mut end = four(bytes, at + best - 3);
        let mut offset = 0;
        while back <= WINDOW && back <= at {
            let from = at - back;
            let mut link = self.link(from + offset);
            // A better match has these four bytes too, the last of which is one more than the best has.
            if four(bytes, from + best - 3) == end && four(bytes, from) == start {
                let length = common(bytes, from, at, limit);
                if length > best {
                    best = length;
                    distance = back;
                    if length >= NICE || length == limit {
                        break;
                    }
                    end = four(bytes, at + best - 3);
                    // Places from at on aren't in a chain yet.
                    for i in 0..(best - 3).min(back) {
                        let farther = self.link(from + i);
                        if farther == 0 || farther > link {
                            link = farther;
                            offset = i;
                        }
                        if farther == 0 {
                            break;
                        }
                    }
                }
            }
            chain -= 1;
            if chain == 0 || link == 0 {
                break;
            }
            back += link;
        }
        (best, distance)
    }

    /// How far back the last place with the same hash is from a place in the buffer, or 0.
    fn link(&self, at: usize) -> usize {
        self.links[self.position(at) as usize % WINDOW] as usize
    }

    /// Finds symbols while at least this much input is ahead.
    fn compress(&mut self, least: usize, out: &mut Vec<u8>) {
        while self.end - self.at >= least {
            let hashable = self.end - self.at >= MIN_MATCH;
            let back = if hashable { self.insert(self.at) } else { 0 };
            let mut length = 0;
            let mut distance = 0;
            if back > 0 && self.waiting_length < MAX_LAZY {
                let than = self.waiting_length.max(MIN_MATCH - 1);
                (length, distance) = self.longest_match(back, than);
            }
            if self.waiting_length >= MIN_MATCH && distance == 0 {
                // The match at the byte before is the better one.
                self.add_match(self.waiting_length, self.waiting_distance);
                let next = self.at + self.waiting_length - 1;
                for i in self.at + 1..next.min((self.end + 1).saturating_sub(MIN_MATCH)) {
                    self.insert(i);
                }
                self.at = next;
                self.waiting = false;
                self.waiting_length = 0;
            } else {
                if self.waiting {
                    self.add_literal(self.buffer[self.at - 1]);
                }
                self.waiting = true;
                self.waiting_length = if distance > 0 { length } else { 0 };
                self.waiting_distance = distance;
                self.at += 1;
            }
            if self.symbols.len() == BLOCK_SYMBOLS {
                self.end_block(false, out);
            }
        }
        if least == 1 && self.waiting {
            // Nothing is ahead, so a match can't be waiting: it would have been at least this long.
            self.add_literal(self.buffer[self.at - 1]);
            self.waiting = false;
            self.waiting_length = 0;
        }
    }

    fn add_literal(&mut self, byte: u8) {
        self.symbols.push(byte as u32);
        self.literal_counts[byte as usize] += 1;
    }

    fn add_match(&mut self, length: usize, distance: usize) {
        self.symbols.push(MATCH | (length as u32 - 3) << 16 | (distance as u32 - 1));
        self.literal_counts[length_symbol(length).0] += 1;
        self.distance_counts[distance_symbol(distance).0] += 1;
    }

    /// Writes the symbols so far as a block, in the shortest of the three ways.
    fn end_block(&mut self, last: bool, out: &mut Vec<u8>) {
        // A byte that waits for its symbol is in the next block.
        let block_end = if self.waiting { self.at - 1 } else { self.at };
        self.literal_counts[END_OF_BLOCK] = 1;
        let mut literal_lengths = [0u8; 288];
        let mut distance_lengths = [0u8; 30];
        best_lengths(&self.literal_counts, 15, &mut literal_lengths[..286]);
        best_lengths(&self.distance_counts, 15, &mut distance_lengths);
        let header = Header::new(&literal_lengths, &distance_lengths);

        let fixed_literals = fixed_literal_lengths();
        let (mut dynamic_bits, mut fixed_bits) = (header.bits, 0);
        for (symbol, count) in self.literal_counts.iter().enumerate() {
            dynamic_bits += *count as usize * literal_lengths[symbol] as usize;
            fixed_bits += *count as usize * fixed_literals[symbol] as usize;
        }
        for (symbol, count) in self.distance_counts.iter().enumerate() {
            dynamic_bits += *count as usize * distance_lengths[symbol] as usize;
            fixed_bits += *count as usize * 5;
        }
        // The extra bits are the same in both, and stored is only better if there are few.
        let mut extra_bits = 0;
        for (i, count) in self.literal_counts[257..].iter().enumerate() {
            if i >= 8 && i < 28 {
                extra_bits += *count as usize * (i / 4 - 1);
            }
        }
        for (i, count) in self.distance_counts.iter().enumerate() {
            if i >= 4 {
                extra_bits += *count as usize * (i / 2 - 1);
            }
        }

        let raw = self.block_length(block_end);
        let coded_bits = dynamic_bits.min(fixed_bits) + extra_bits;
        if raw <= MAX_STORED && raw > 0 && (raw + 4) * 8 <= coded_bits {
            self.stored_header(raw, last, out);
            out.extend_from_slice(&self.buffer[block_end - raw..block_end]);
        } else if fixed_bits <= dynamic_bits {
            self.writer.put(out, 2 | last as u64, 3);
            self.write_symbols(&fixed_literals, &[5; 30], out);
        } else {
            self.writer.put(out, 4 | last as u64, 3);
            header.write(&mut self.writer, out);
            self.write_symbols(&literal_lengths, &distance_lengths, out);
        }
        self.symbols.clear();
        self.literal_counts = [0; 286];
        self.distance_counts = [0; 30];
        self.block_start = self.base + block_end as u64;
    }

    fn stored_header(&mut self, length: usize, last: bool, out: &mut Vec<u8>) {
        self.writer.put(out, last as u64, 3);
        self.writer.align(out);
        self.writer.put(out, (length | (length ^ 0xFFFF) << 16) as u64, 32);
    }

    fn write_symbols(&mut self, literal_lengths: &[u8; 288], distance_lengths: &[u8; 30], out: &mut Vec<u8>) {
        let mut literal_codes = [0u16; 288];
        let mut distance_codes = [0u16; 30];
        codes(literal_lengths, &mut literal_codes);
        codes(distance_lengths, &mut distance_codes);
        for symbol in self.symbols.iter() {
            if symbol & MATCH == 0 {
                let byte = *symbol as usize;
                self.writer.put(out, literal_codes[byte] as u64, literal_lengths[byte] as u32);
                continue;
            }
            // At most 15 + 5 + 15 + 13 bits.
            let (code, extra, extra_bits) = length_symbol(((symbol >> 16) & 0xFF) as usize + 3);
            let mut value = literal_codes[code] as u64;
            let mut bits = literal_lengths[code] as u32;
            value |= (extra as u64) << bits;
            bits += extra_bits;
            let (code, extra, extra_bits) = distance_symbol((symbol & 0x7FFF) as usize + 1);
            value |= (distance_codes[code] as u64) << bits;
            bits += distance_lengths[code] as u32;
            value |= (extra as u64) << bits;
            self.writer.put(out, value, bits + extra_bits);
        }
        self.writer.put(out, literal_codes[END_OF_BLOCK] as u64, literal_lengths[END_OF_BLOCK] as u32);
    }
}

/// The lengths of a dynamic block's two codes, themselves coded.
struct Header {
    literals: usize,
    distances: usize,
    code_lengths: usize,
    /// Symbols of the code for code lengths, with their extra bits.
    symbols: Vec<(u8, u8)>,
    lengths: [u8; 19],
    bits: usize,
}

fn extra_bits_of(symbol: u8) -> u32 {
    match symbol {
        16 => 2,
        17 => 3,
        18 => 7,
        _ => 0,
    }
}

impl Header {
    fn new(literal_lengths: &[u8; 288], distance_lengths: &[u8; 30]) -> Header {
        let mut literals = 286;
        while literal_lengths[literals - 1] == 0 {
            literals -= 1;
        }
        let mut distances = 30;
        while distance_lengths[distances - 1] == 0 {
            distances -= 1;
        }
        let mut all = literal_lengths[..literals].to_vec();
        all.extend_from_slice(&distance_lengths[..distances]);

        let mut symbols: Vec<(u8, u8)> = Vec::new();
        let mut at = 0;
        while at < all.len() {
            let value = all[at];
            let mut run = 1;
            while at + run < all.len() && all[at + run] == value {
                run += 1;
            }
            at += run;
            if value != 0 {
                symbols.push((value, 0));
                run -= 1;
            }
            while run >= 3 {
                let (symbol, least, most) = match value {
                    0 if run >= 11 => (18, 11, 138),
                    0 => (17, 3, 10),
                    _ => (16, 3, 6),
                };
                let part = run.min(most);
                symbols.push((symbol, (part - least) as u8));
                run -= part;
            }
            for _ in 0..run {
                symbols.push((value, 0));
            }
        }

        let mut counts = [0u32; 19];
        for (symbol, _) in symbols.iter() {
            counts[*symbol as usize] += 1;
        }
        let mut lengths = [0u8; 19];
        best_lengths(&counts, 7, &mut lengths);
        let mut code_lengths = 19;
        while code_lengths > 4 && lengths[CODE_LENGTH_ORDER[code_lengths - 1] as usize] == 0 {
            code_lengths -= 1;
        }
        let mut bits = 14 + 3 * code_lengths;
        for (symbol, _) in symbols.iter() {
            bits += lengths[*symbol as usize] as usize + extra_bits_of(*symbol) as usize;
        }
        Header { literals, distances, code_lengths, symbols, lengths, bits }
    }

    fn write(&self, writer: &mut BitWriter, out: &mut Vec<u8>) {
        let sizes = (self.literals - 257) | (self.distances - 1) << 5 | (self.code_lengths - 4) << 10;
        writer.put(out, sizes as u64, 14);
        for symbol in CODE_LENGTH_ORDER[..self.code_lengths].iter() {
            writer.put(out, self.lengths[*symbol as usize] as u64, 3);
        }
        let mut symbol_codes = [0u16; 19];
        codes(&self.lengths, &mut symbol_codes);
        for (symbol, extra) in self.symbols.iter() {
            let bits = self.lengths[*symbol as usize] as u32;
            let value = symbol_codes[*symbol as usize] as u64 | (*extra as u64) << bits;
            writer.put(out, value, bits + extra_bits_of(*symbol));
        }
    }
}
