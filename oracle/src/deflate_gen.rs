//! Bytes to compress, and deflate streams that no compressor would write.

use crate::{Rng, xml};

/// Bytes of one of several kinds, most of them short.
pub fn plain(rng: &mut Rng) -> Vec<u8> {
    let most = match rng.below(400) {
        0 => 1_500_000,
        1..=8 => 150_000,
        9..=60 => 12_000,
        _ => 1_500,
    };
    let size = rng.below(most);
    let mut out: Vec<u8> = Vec::new();
    match rng.below(9) {
        0 => out.extend((0..size).map(|_| rng.next() as u8)),
        1 => {
            // Few symbols, so that codes have odd shapes.
            let symbols = 1 + rng.below(12);
            let skew = 1 + rng.below(4);
            out.extend((0..size).map(|_| (0..skew).map(|_| rng.below(symbols)).min().unwrap() as u8 * 17));
        }
        2 => {
            // Copies from any distance.
            while out.len() < size {
                if out.is_empty() || rng.one_in(3) {
                    out.extend((0..1 + rng.below(40)).map(|_| rng.next() as u8 & 0x3F));
                } else {
                    let distance = match rng.below(3) {
                        0 => 1 + rng.below(8),
                        1 => 1 + rng.below(32768),
                        _ => 32768 - rng.below(4),
                    };
                    let distance = distance.min(out.len());
                    for _ in 0..3 + rng.below(400) {
                        out.push(out[out.len() - distance]);
                    }
                }
            }
        }
        3 => out.resize(size, rng.next() as u8),
        4 => {
            // Frequencies like Fibonacci's numbers ask for the longest codes.
            let (mut a, mut b) = (1usize, 1usize);
            for symbol in 0..22u8 {
                out.extend(std::iter::repeat_n(symbol * 11, a.min(size)));
                (a, b) = (b, a + b);
            }
            for i in (1..out.len()).rev() {
                out.swap(i, rng.below(i + 1));
            }
        }
        5 => {
            while out.len() < size {
                let n = rng.below(100_000);
                out.extend(format!("{{\"channelId\":\"{n}.us\",\"start\":\"2026-12-{:02}T{:02}:00:00.000Z\",\"title\":\"Show {}\"}},", 1 + n % 28, n % 24, n % 900).bytes());
            }
        }
        6 => {
            out.extend((0..size / 2).map(|_| rng.next() as u8));
            out.extend(std::iter::repeat_n(b'z', size / 2));
        }
        _ => {
            let entries = size / 200;
            out.extend(xml::catalogue(rng, entries).bytes());
        }
    }
    out
}

pub struct Bits {
    pub bytes: Vec<u8>,
    used: usize,
}

impl Bits {
    pub fn new(bytes: Vec<u8>) -> Bits {
        Bits { bytes, used: 0 }
    }

    pub fn put(&mut self, value: u64, bits: usize) {
        for i in 0..bits {
            if self.used == 0 {
                self.bytes.push(0);
            }
            *self.bytes.last_mut().unwrap() |= (((value >> i) & 1) as u8) << self.used;
            self.used = (self.used + 1) % 8;
        }
    }
}

/// Lengths of a complete code for some of the symbols, or now and then of one that is not.
fn code_lengths(rng: &mut Rng, symbols: usize, limit: usize) -> Vec<u8> {
    let used = match rng.below(6) {
        0 => rng.below(3).min(symbols),
        _ => 1 + rng.below(symbols),
    };
    let mut lengths: Vec<u8> = if used == 0 { vec![] } else { vec![0] };
    while lengths.len() < used {
        let i = rng.below(lengths.len());
        if (lengths[i] as usize) < limit {
            lengths[i] += 1;
            lengths.push(lengths[i]);
        } else if lengths.iter().all(|l| *l as usize == limit) {
            break;
        }
    }
    if used == 1 {
        lengths[0] = 1 + rng.one_in(4) as u8;
    }
    if rng.one_in(12) && !lengths.is_empty() {
        let i = rng.below(lengths.len());
        lengths[i] = rng.below(limit + 1) as u8;
    }
    let mut out = vec![0; symbols];
    for l in lengths {
        let mut at = rng.below(symbols);
        while out[at] != 0 {
            at = (at + 1) % symbols;
        }
        out[at] = l;
    }
    out
}

fn codes(lengths: &[u8]) -> Vec<u64> {
    let mut out = vec![0; lengths.len()];
    let mut code = 0u64;
    for len in 1..=15 {
        for (symbol, l) in lengths.iter().enumerate() {
            if *l == len {
                out[symbol] = (code.reverse_bits()) >> (64 - len as u32);
                code += 1;
            }
        }
        code *= 2;
    }
    out
}

/// A deflate stream whose blocks have random codes and random symbols, mostly allowed.
pub fn odd_stream(rng: &mut Rng, out: &mut Bits) {
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    loop {
        let last = rng.one_in(2);
        out.put(last as u64, 1);
        let kind = if rng.one_in(60) { 3 } else { rng.below(8).min(2) };
        out.put(kind as u64, 2);
        let (literals, distances) = match kind {
            0 => {
                out.used = 0;
                let len = rng.below(20);
                out.put(len as u64, 16);
                out.put(!len as u64 ^ rng.one_in(30) as u64, 16);
                for _ in 0..len {
                    out.put(rng.next(), 8);
                }
                if last {
                    return;
                }
                continue;
            }
            1 => {
                let mut l = vec![8u8; 288];
                l[144..256].fill(9);
                l[256..280].fill(7);
                (l, vec![5u8; 32])
            }
            2 => {
                let count = if rng.one_in(30) { 288 } else { 257 + rng.below(30) };
                let mut literals = code_lengths(rng, count, 15);
                if literals[256] == 0 && !rng.one_in(20) {
                    if let Some(at) = literals.iter().position(|l| *l != 0) {
                        literals.swap(at, 256);
                    }
                }
                let count = if rng.one_in(30) { 32 } else { 1 + rng.below(30) };
                let distances = code_lengths(rng, count, 15);
                let all: Vec<u8> = literals.iter().chain(&distances).copied().collect();
                let mut symbols: Vec<(usize, u64, usize)> = Vec::new();
                let mut at = 0;
                while at < all.len() {
                    let run = all[at..].iter().take_while(|l| **l == all[at]).count();
                    if at > 0 && all[at] == all[at - 1] && run >= 3 && rng.one_in(2) {
                        let n = run.min(6);
                        symbols.push((16, n as u64 - 3, 2));
                        at += n;
                    } else if all[at] == 0 && run >= 11 {
                        let n = run.min(138);
                        symbols.push((18, n as u64 - 11, 7));
                        at += n;
                    } else if all[at] == 0 && run >= 3 {
                        let n = run.min(10);
                        symbols.push((17, n as u64 - 3, 3));
                        at += n;
                    } else {
                        symbols.push((all[at] as usize, 0, 0));
                        at += 1;
                    }
                }
                if rng.one_in(25) {
                    let at = rng.below(symbols.len());
                    symbols[at] = (16 + rng.below(3), 1, 2);
                }
                // Any code that has all the symbols: five bits for each, but for those of four.
                let mut lengths = [5u8; 19];
                lengths[..13].fill(4);
                if rng.one_in(25) {
                    lengths[rng.below(19)] = rng.below(8) as u8;
                }
                let length_codes = codes(&lengths);
                out.put(literals.len() as u64 - 257, 5);
                out.put(distances.len() as u64 - 1, 5);
                out.put(15, 4);
                for symbol in ORDER {
                    out.put(lengths[symbol] as u64, 3);
                }
                for (symbol, extra, bits) in symbols {
                    out.put(length_codes[symbol], lengths[symbol] as usize);
                    out.put(extra, bits);
                }
                (literals, distances)
            }
            _ => return,
        };
        let (literal_codes, distance_codes) = (codes(&literals), codes(&distances));
        let known: Vec<usize> = (0..literals.len()).filter(|s| literals[*s] != 0 && *s != 256).collect();
        let far: Vec<usize> = (0..distances.len()).filter(|s| distances[*s] != 0).collect();
        for _ in 0..rng.below(60) {
            if known.is_empty() {
                break;
            }
            let mut symbol = known[rng.below(known.len())];
            // Mostly literals at first, so that some distances are allowed.
            if symbol > 256 && rng.one_in(2) {
                symbol = known[0];
            }
            out.put(literal_codes[symbol], literals[symbol] as usize);
            if symbol > 256 {
                let extra = if (265..285).contains(&symbol) { (symbol - 261) / 4 } else { 0 };
                out.put(rng.next(), extra);
                if far.is_empty() {
                    out.put(rng.next(), 1);
                    continue;
                }
                let distance = far[if rng.one_in(8) { rng.below(far.len()) } else { rng.below(far.len()).min(rng.below(4)) }.min(far.len() - 1)];
                out.put(distance_codes[distance], distances[distance] as usize);
                out.put(if rng.one_in(4) { rng.next() } else { 0 }, if distance >= 4 { distance / 2 - 1 } else { 0 });
            }
        }
        out.put(literal_codes[256], literals[256] as usize);
        if last {
            return;
        }
    }
}
