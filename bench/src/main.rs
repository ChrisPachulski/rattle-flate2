//! Fixed workloads over rattle_flate2. Each prints a line: name, iterations, nanoseconds in all, checksum.
//! The checksum depends on every result, so two compilers that agree on it agree on them all.

use rattle_flate2::read::GzDecoder;
use rattle_flate2::write::{DeflateEncoder, GzEncoder, MultiGzDecoder, ZlibDecoder, ZlibEncoder};
use rattle_flate2::{Compression, Crc};
use std::io::{Read, Write};
use std::time::Instant;

const TEXT_SIZE: usize = 16 << 20;

/// FNV-1a, over 64-bit words.
struct Checksum(u64);

impl Checksum {
    fn new() -> Checksum {
        Checksum(0xCBF2_9CE4_8422_2325)
    }

    fn add(&mut self, value: u64) {
        self.0 = (self.0 ^ value).wrapping_mul(0x0000_0100_0000_01B3);
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % n as u64) as usize
    }
}

impl Checksum {
    fn add_bytes(&mut self, bytes: &[u8]) {
        self.add(bytes.len() as u64);
        for eight in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..eight.len()].copy_from_slice(eight);
            self.add(u64::from_le_bytes(word));
        }
    }
}

fn report(name: &str, iterations: usize, start: Instant, checksum: &Checksum) {
    let nanos = start.elapsed().as_nanos();
    println!("{} {} {} {:016x}", name, iterations, nanos, checksum.0);
}

/// A list in XML, up to size bytes.
fn markup(size: usize) -> String {
    let words = [
        "a", "the", "story", "family", "garden", "returns", "to", "find", "that", "his", "past", "isn&apos;t", "over",
        "with", "friends", "and", "salt &amp; pepper", "in", "New York", "caf\u{E9}", "season", "\u{6771}\u{4EAC}", "from",
    ];
    let mut rng = Rng(20261222);
    let mut out = String::with_capacity(size + 4096);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<catalogue>\n");
    while out.len() < size {
        let n = rng.below(100_000);
        out.push_str(
            format!("  <entry added=\"2026-12-{:02}\" group=\"g{}\">\n    <about lang=\"en\">", 1 + n % 28, n % 3000)
                .as_str(),
        );
        for _ in 0..rng.below(40) {
            out.push_str(words[rng.below(words.len())]);
            out.push(' ');
        }
        out.push_str(format!("</about>\n    <link href=\"http://img.example/{}.jpg?w=300\"/>\n  </entry>\n", n * 7).as_str());
    }
    out.push_str("</catalogue>\n");
    out
}

fn compress(text: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    // Pieces as an async body would come in.
    for piece in text.chunks(64 * 1024) {
        if encoder.write_all(piece).is_err() {
            panic!("a Vec takes every byte");
        }
    }
    match encoder.finish() {
        Ok(gz) => gz,
        Err(error) => panic!("{}", error),
    }
}

fn bench_gzip(text: &[u8], iterations: usize) {
    let mut checksum = Checksum::new();
    let start = Instant::now();
    for _ in 0..iterations {
        checksum.add_bytes(compress(text).as_slice());
    }
    report("deflate_xml_16m", iterations, start, &checksum);

    let gz = compress(text);
    let mut checksum = Checksum::new();
    let start = Instant::now();
    for _ in 0..iterations {
        let mut decoder = MultiGzDecoder::new(Vec::new());
        for piece in gz.chunks(64 * 1024) {
            if let Err(error) = decoder.write_all(piece) {
                panic!("{}", error);
            }
            let out = std::mem::take(decoder.get_mut());
            checksum.add_bytes(out.as_slice());
        }
        match decoder.finish() {
            Ok(out) => checksum.add_bytes(out.as_slice()),
            Err(error) => panic!("{}", error),
        }
    }
    report("inflate_write_xml_16m", iterations, start, &checksum);

    let mut checksum = Checksum::new();
    let start = Instant::now();
    for _ in 0..iterations {
        let mut out = Vec::new();
        match GzDecoder::new(gz.as_slice()).read_to_end(&mut out) {
            Ok(_) => checksum.add_bytes(out.as_slice()),
            Err(error) => panic!("{}", error),
        }
    }
    report("inflate_read_xml_16m", iterations, start, &checksum);
}

/// Each level's streams, byte for byte, for texts of many kinds and sizes. The library has two forms, the proved one that
/// Rattle builds and its twin for cargo, and these lines say whether they write the same.
fn streams(text: &[u8]) {
    let mut rng = Rng(7);
    let random: Vec<u8> = (0..300_000).map(|_| rng.below(256) as u8).collect();
    let few: Vec<u8> = (0..300_000).map(|_| rng.below(3) as u8 * 80).collect();
    let words: Vec<u8> = (0..200_000u32).flat_map(|i| (i.wrapping_mul(i) >> 5).to_le_bytes()).collect();
    let runs: Vec<u8> = (0..300_000).map(|i| (i / 5_000 * 7) as u8).collect();
    for level in 0..11 {
        let mut checksum = Checksum::new();
        let start = Instant::now();
        let mut count = 0;
        for kind in [&text[..1 << 20], &random, &few, &words, &runs] {
            for size in [0, 1, 3, 20, 300, 5_000, 32_768, 70_000, kind.len()] {
                let part = &kind[..size];
                let mut zlib = ZlibEncoder::new(Vec::new(), Compression::new(level));
                let mut raw = DeflateEncoder::new(Vec::new(), Compression::new(level));
                for piece in part.chunks(1 + size / 3) {
                    zlib.write_all(piece).unwrap();
                    zlib.flush().unwrap();
                    raw.write_all(piece).unwrap();
                }
                let (zlib, raw) = (zlib.finish().unwrap(), raw.finish().unwrap());
                checksum.add_bytes(&rattle_flate2::whole::gzip(part, Compression::new(level)));
                checksum.add_bytes(&zlib);
                checksum.add_bytes(&raw);
                let mut back = ZlibDecoder::new(Vec::new());
                back.write_all(&zlib).unwrap();
                assert!(back.finish().unwrap() == part);
                let mut crc = Crc::new();
                crc.update(part);
                checksum.add(crc.sum() as u64);
                count += 1;
            }
        }
        report(format!("streams_level_{}", level).as_str(), count, start, &checksum);
    }
}

fn main() {
    let text = markup(TEXT_SIZE);
    bench_gzip(text.as_bytes(), 1);
    streams(text.as_bytes());
}
