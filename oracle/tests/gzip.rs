//! rattle_flate2 against flate2 with zlib-rs, for gzip, zlib and raw deflate.

use rattle_flate2 as ours;
use flate2 as real;
use oracle_flate2::{Rng, deflate_gen};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicUsize, Ordering};

fn show<T: std::fmt::Debug>(result: &io::Result<T>) -> String {
    match result {
        Ok(value) => format!("{value:?}"),
        Err(error) => format!("{:?}: {error}", error.kind()),
    }
}

/// Takes and gives fewer bytes than asked, and fails now and then, at the same calls for one seed.
struct Flaky<T> {
    inner: T,
    rng: Rng,
    most: usize,
    fails: bool,
}

impl<T> Flaky<T> {
    fn step(&mut self, len: usize) -> io::Result<usize> {
        if self.fails && self.rng.one_in(9) {
            let kinds = [io::ErrorKind::Interrupted, io::ErrorKind::WouldBlock, io::ErrorKind::BrokenPipe];
            return Err(kinds[self.rng.below(3)].into());
        }
        Ok(if len == 0 { 0 } else { 1 + self.rng.below(len.min(self.most)) })
    }
}

impl Write for Flaky<Vec<u8>> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.step(bytes.len())?;
        self.inner.extend_from_slice(&bytes[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Flaky<&[u8]> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let count = self.step(into.len())?;
        self.inner.read(&mut into[..count])
    }
}

/// For one format: the comparison of its two decoders to write to, and of those to read from. Both
/// return whether the stream was good.
#[derive(Clone, Copy)]
struct Format {
    name: &'static str,
    seed: u64,
    write: fn(&[u8], &mut Rng, usize, bool) -> bool,
    read: fn(&[u8], &mut Rng, bool) -> bool,
    /// One stream by flate2, with any level and header.
    member: fn(&mut Rng, &[u8]) -> Vec<u8>,
    /// A stream around some deflate, whose output is given.
    wrap: fn(&[u8], &[u8]) -> Vec<u8>,
    /// Compresses pieces of text, with a flush now and then. It also returns whether there was one.
    encode: fn(&mut Rng, &[u8]) -> (Vec<u8>, bool),
    /// Reads a stream with flate2, and needs all of it.
    check: fn(&[u8], &[u8]),
    size_by_flate2: fn(&[u8]) -> usize,
    /// Writes a good stream to both decoders in chunks of one size, and compares the output after
    /// each. Then it compresses text in such chunks.
    chunks: fn(&[u8], &[u8], usize) -> Vec<u8>,
    /// Writes to a writer that fails, and returns what it got in the end.
    encode_flaky: fn(&mut Rng, &[u8]) -> Vec<u8>,
}

macro_rules! compared {
    ($module:ident, $Writer:ident, $Reader:ident, $Encoder:ident) => {
        mod $module {
            use super::*;

            /// Writes a stream in pieces to both decoders, and compares every call's result and the
            /// output after it.
            pub fn compare_write(gz: &[u8], rng: &mut Rng, most: usize, flaky: bool) -> bool {
                let seed = rng.next();
                if !flaky {
                    let mut a = ours::write::$Writer::new(Vec::new());
                    let mut b = real::write::$Writer::new(Vec::new());
                    return drive(&mut a, &mut b, gz, rng, most, |a, b| {
                        assert_eq!(std::mem::take(a.get_mut()), std::mem::take(b.get_mut()))
                    }) && {
                        let (a, b) = (a.finish(), b.finish());
                        assert_eq!(show(&a), show(&b));
                        a.is_ok()
                    };
                }
                let sink = || Flaky { inner: Vec::new(), rng: Rng(seed), most: 3_000, fails: true };
                let mut a = ours::write::$Writer::new(sink());
                let mut b = real::write::$Writer::new(sink());
                drive(&mut a, &mut b, gz, rng, most, |a, b| {
                    assert_eq!(std::mem::take(&mut a.get_mut().inner), std::mem::take(&mut b.get_mut().inner))
                });
                let (a, b) = (a.finish().map(|f| f.inner), b.finish().map(|f| f.inner));
                assert_eq!(show(&a), show(&b));
                a.is_ok()
            }

            pub fn compare_read(gz: &[u8], rng: &mut Rng, flaky: bool) -> bool {
                let seed = rng.next();
                let source = || Flaky {
                    inner: gz,
                    rng: Rng(seed),
                    most: if flaky { 700 } else { usize::MAX },
                    fails: flaky,
                };
                // Whole.
                let (mut x, mut y) = (Vec::new(), Vec::new());
                let a = ours::read::$Reader::new(gz).read_to_end(&mut x);
                let b = real::read::$Reader::new(gz).read_to_end(&mut y);
                assert_eq!(show(&a), show(&b));
                assert_eq!(x, y);
                // And in pieces.
                let mut a = ours::read::$Reader::new(source());
                let mut b = real::read::$Reader::new(source());
                let most = [1, 7, 300, 40_000, 140_000][rng.below(5)];
                let (mut x, mut y) = (vec![0; most], vec![0; most]);
                let mut errors = 0;
                for _ in 0..3_000 {
                    let size = rng.below(most + 1);
                    let (p, q) = (a.read(&mut x[..size]), b.read(&mut y[..size]));
                    assert_eq!(show(&p), show(&q));
                    match p {
                        Ok(0) if size > 0 => break,
                        Ok(count) => assert_eq!(x[..count], y[..count]),
                        Err(_) => errors += 1,
                    }
                    if errors > 20 {
                        break;
                    }
                }
                errors == 0
            }

            pub fn encode(rng: &mut Rng, plain: &[u8]) -> (Vec<u8>, bool) {
                let mut e = ours::write::$Encoder::new(Vec::new(), ours::Compression::default());
                let mut flushed = false;
                for piece in plain.chunks(1 + rng.below(plain.len() + 1)) {
                    e.write_all(piece).unwrap();
                    if rng.one_in(30) {
                        e.flush().unwrap();
                        flushed = true;
                    }
                }
                (e.finish().unwrap(), flushed)
            }

            pub fn encode_flaky(rng: &mut Rng, plain: &[u8]) -> Vec<u8> {
                let sink = Flaky { inner: Vec::new(), rng: Rng(rng.next()), most: 500, fails: true };
                let mut e = ours::write::$Encoder::new(sink, ours::Compression::default());
                let mut at = 0;
                while at < plain.len() {
                    let end = (at + 1 + rng.below(5_000)).min(plain.len());
                    if let Ok(count) = e.write(&plain[at..end]) {
                        at += count;
                    }
                }
                while e.try_finish().is_err() {}
                e.finish().unwrap().inner
            }

            pub fn check(stream: &[u8], plain: &[u8]) {
                let mut out = Vec::new();
                let mut reader = real::bufread::$Reader::new(stream);
                reader.read_to_end(&mut out).unwrap();
                assert!(out == plain);
                assert!(reader.into_inner().is_empty());
                let mut again = Vec::new();
                ours::read::$Reader::new(stream).read_to_end(&mut again).unwrap();
                assert!(again == plain);
            }

            pub fn chunks(stream: &[u8], plain: &[u8], size: usize) -> Vec<u8> {
                let mut a = ours::write::$Writer::new(Vec::new());
                let mut b = real::write::$Writer::new(Vec::new());
                for piece in stream.chunks(size) {
                    a.write_all(piece).unwrap();
                    b.write_all(piece).unwrap();
                    assert_eq!(std::mem::take(a.get_mut()), std::mem::take(b.get_mut()));
                }
                assert_eq!(a.finish().unwrap(), b.finish().unwrap());
                let mut e = ours::write::$Encoder::new(Vec::new(), ours::Compression::default());
                for piece in plain.chunks(size) {
                    e.write_all(piece).unwrap();
                }
                e.finish().unwrap()
            }

            pub fn by_flate2(plain: &[u8]) -> usize {
                let mut e = real::write::$Encoder::new(Vec::new(), real::Compression::default());
                e.write_all(plain).unwrap();
                e.finish().unwrap().len()
            }

            /// By flate2 at any level.
            #[allow(dead_code)]
            pub fn plain_member(rng: &mut Rng, plain: &[u8]) -> Vec<u8> {
                let level = real::Compression::new(rng.below(10) as u32);
                let mut e = real::write::$Encoder::new(Vec::new(), level);
                for piece in plain.chunks(1 + rng.below(plain.len() + 1)) {
                    e.write_all(piece).unwrap();
                    if rng.one_in(6) {
                        e.flush().unwrap();
                    }
                }
                e.finish().unwrap()
            }
        }
    };
}

compared!(gz, MultiGzDecoder, GzDecoder, GzEncoder);
compared!(zlib, ZlibDecoder, ZlibDecoder, ZlibEncoder);
compared!(deflate, DeflateDecoder, DeflateDecoder, DeflateEncoder);

const GZIP: Format = Format {
    name: "gzip",
    seed: 0xC0DEC_0200,
    write: gz::compare_write,
    read: gz::compare_read,
    member,
    wrap: |deflate, plain| {
        let mut crc = real::Crc::new();
        crc.update(plain);
        let trailer = [crc.sum().to_le_bytes(), crc.amount().to_le_bytes()].concat();
        [&[0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 3], deflate, &trailer].concat()
    },
    encode: gz::encode,
    check: gz::check,
    size_by_flate2: gz::by_flate2,
    chunks: gz::chunks,
    encode_flaky: gz::encode_flaky,
};

const ZLIB: Format = Format {
    name: "zlib",
    seed: 0xC0DEC_0300,
    write: zlib::compare_write,
    read: zlib::compare_read,
    member: zlib_member,
    wrap: |deflate, plain| {
        let (mut a, mut b) = (1u32, 0u32);
        for byte in plain {
            a = (a + *byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        [&[0x78, 0x9C], deflate, &(b << 16 | a).to_be_bytes()].concat()
    },
    encode: zlib::encode,
    check: zlib::check,
    size_by_flate2: zlib::by_flate2,
    chunks: zlib::chunks,
    encode_flaky: zlib::encode_flaky,
};

const RAW: Format = Format {
    name: "raw deflate",
    seed: 0xC0DEC_0400,
    write: deflate::compare_write,
    read: deflate::compare_read,
    member: deflate::plain_member,
    wrap: |deflate, _| deflate.to_vec(),
    encode: deflate::encode,
    check: deflate::check,
    size_by_flate2: deflate::by_flate2,
    chunks: deflate::chunks,
    encode_flaky: deflate::encode_flaky,
};

/// Now and then with another window size or method in the header, or with a dictionary.
fn zlib_member(rng: &mut Rng, plain: &[u8]) -> Vec<u8> {
    let mut stream = zlib::plain_member(rng, plain);
    if rng.one_in(10) {
        stream[0] = if rng.one_in(4) { rng.next() as u8 } else { (rng.below(10) as u8) << 4 | 8 };
        if rng.one_in(4) {
            stream[1] |= 0x20;
            stream.splice(2..2, [1, 2, 3, 4]);
        } else {
            stream[1] &= 0xDF;
        }
        let rest = (stream[0] as u16 * 256 + (stream[1] & 0xE0) as u16) % 31;
        stream[1] = stream[1] & 0xE0 | (31 - rest) as u8 % 31;
    }
    stream
}

fn drive<A: Write, B: Write>(
    a: &mut A,
    b: &mut B,
    gz: &[u8],
    rng: &mut Rng,
    most: usize,
    mut same: impl FnMut(&mut A, &mut B),
) -> bool {
    let mut at = 0;
    let mut errors = 0;
    while at < gz.len() {
        let piece = &gz[at..(at + 1 + rng.below(most)).min(gz.len())];
        let (x, y) = (a.write(piece), b.write(piece));
        if x.is_err() || x.as_ref().ok() != y.as_ref().ok() {
            assert_eq!(show(&x), show(&y), "at {at} of {}", gz.len());
        }
        same(a, b);
        match x {
            // The stream is over, and what follows it isn't taken.
            Ok(0) => return errors == 0,
            Ok(count) => at += count,
            Err(_) => {
                errors += 1;
                // A bad stream stays bad, and a flaky writer gets better.
                if errors > 20 {
                    return false;
                }
            }
        }
        if rng.one_in(40) {
            let (x, y) = (a.flush(), b.flush());
            assert_eq!(show(&x), show(&y), "flush at {at}");
            same(a, b);
        }
    }
    errors == 0
}

/// One gzip member by flate2, with any level and header.
fn member(rng: &mut Rng, plain: &[u8]) -> Vec<u8> {
    let mut builder = real::GzBuilder::new();
    if rng.one_in(3) {
        builder = builder.mtime(rng.next() as u32).operating_system(rng.next() as u8);
    }
    if rng.one_in(4) {
        builder = builder.extra((0..rng.below(50)).map(|_| rng.next() as u8).collect::<Vec<u8>>());
    }
    if rng.one_in(4) {
        builder = builder.filename(vec![b'n'; rng.below(50)]);
    }
    if rng.one_in(6) {
        builder = builder.comment(vec![b'c'; rng.below(50)]);
    }
    let mut e = builder.write(Vec::new(), real::Compression::new(rng.below(10) as u32));
    for piece in plain.chunks(1 + rng.below(plain.len() + 1)) {
        e.write_all(piece).unwrap();
        if rng.one_in(6) {
            e.flush().unwrap();
        }
    }
    let mut gz = e.finish().unwrap();
    // flate2 can't write a header checksum, but reads it.
    if rng.one_in(5) {
        gz[3] |= 2;
        let mut at = 10;
        if gz[3] & 4 != 0 {
            at += 2 + gz[10] as usize + 256 * gz[11] as usize;
        }
        for flag in [8, 16] {
            if gz[3] & flag != 0 {
                at += gz[at..].iter().position(|b| *b == 0).unwrap() + 1;
            }
        }
        let mut crc = real::Crc::new();
        crc.update(&gz[..at]);
        let sum = (crc.sum() as u16).to_le_bytes();
        gz.splice(at..at, sum);
    }
    gz
}

fn stream(rng: &mut Rng, format: Format) -> Vec<u8> {
    let mut gz = Vec::new();
    for _ in 0..if rng.one_in(4) { 1 + rng.below(4) } else { 1 } {
        let plain = deflate_gen::plain(rng);
        gz.extend((format.member)(rng, &plain));
    }
    if rng.one_in(8) {
        let count = rng.below(30);
        gz.extend((0..count).map(|i| if i < 2 { [0x1F, 0x8B][i] } else { rng.next() as u8 & 7 }));
    } else if rng.one_in(20) {
        gz.extend(vec![0; rng.below(20)]);
    }
    gz
}

fn chunk(rng: &mut Rng) -> usize {
    [1, 3, 64, 1_000, 100_000][rng.below(5)]
}

/// Runs a case for each seed on four threads, and returns the sum of the results.
fn in_parallel(seed: u64, count: usize, case: impl Fn(&mut Rng) -> usize + Send + Sync) -> usize {
    std::thread::scope(|s| {
        let case = &case;
        let workers: Vec<_> = (0..4u64)
            .map(|worker| {
                s.spawn(move || {
                    let mut rng = Rng(seed + worker);
                    (0..count / 4).map(|_| case(&mut rng)).sum::<usize>()
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).sum()
    })
}

/// Runs a test for each format.
macro_rules! each_format {
    ($($test:ident: $gzip:ident $zlib:ident $raw:ident;)*) => {$(
        #[test]
        fn $gzip() {
            $test(GZIP);
        }

        #[test]
        fn $zlib() {
            $test(ZLIB);
        }

        #[test]
        fn $raw() {
            $test(RAW);
        }
    )*};
}

each_format! {
    inflates_what_flate2_wrote: gzip_by_flate2 zlib_by_flate2 raw_by_flate2;
    mutated_streams: gzip_mutated zlib_mutated raw_mutated;
    streams_with_odd_codes: gzip_with_odd_codes zlib_with_odd_codes raw_with_odd_codes;
    every_chunk_size: gzip_every_chunk_size zlib_every_chunk_size raw_every_chunk_size;
    flaky_readers_and_writers: gzip_flaky zlib_flaky raw_flaky;
    flate2_inflates_ours: gzip_by_ours zlib_by_ours raw_by_ours;
}

fn inflates_what_flate2_wrote(format: Format) {
    let (seed, count) = (format.seed + 1, 200_000);
    let good = in_parallel(seed, count, |rng| {
        let gz = stream(rng, format);
        let most = chunk(rng);
        (format.read)(&gz, rng, false);
        (format.write)(&gz, rng, most, false) as usize
    });
    println!("{} by flate2: seeds {seed:#x} to +3, {count} streams, {good} good", format.name);
}

fn mutated_streams(format: Format) {
    let (seed, count) = (format.seed + 2, 400_000);
    let good = in_parallel(seed, count, |rng| {
        let mut gz = loop {
            let gz = stream(rng, format);
            if gz.len() < 20_000 {
                break gz;
            }
        };
        for _ in 0..1 + rng.below(3) {
            // Near the start more often, where the headers are.
            let limit = if rng.one_in(2) { gz.len().min(80) } else { gz.len() };
            if limit == 0 {
                break;
            }
            let at = rng.below(limit);
            match rng.below(6) {
                0..=2 => gz[at] ^= 1 << rng.below(8),
                3 => gz[at] = rng.next() as u8,
                4 => {
                    gz.remove(at);
                }
                _ => gz.truncate(at),
            }
        }
        let most = chunk(rng);
        (format.read)(&gz, rng, false);
        (format.write)(&gz, rng, most, false) as usize
    });
    println!("{} mutated: seeds {seed:#x} to +3, {count} streams, {good} still good", format.name);
}

fn streams_with_odd_codes(format: Format) {
    let (seed, count) = (format.seed + 3, 600_000);
    let good = in_parallel(seed, count, |rng| {
        let mut bits = deflate_gen::Bits::new(Vec::new());
        deflate_gen::odd_stream(rng, &mut bits);
        // The right checksum if the stream is good, so that all of it counts.
        let mut plain = Vec::new();
        let _ = real::read::DeflateDecoder::new(&bits.bytes[..]).read_to_end(&mut plain);
        let gz = (format.wrap)(&bits.bytes, &plain);
        let most = chunk(rng);
        (format.read)(&gz, rng, false);
        (format.write)(&gz, rng, most, false) as usize
    });
    assert!(good > count / 10);
    println!("{} with odd codes: seeds {seed:#x} to +3, {count} streams, {good} good", format.name);
}

fn every_chunk_size(format: Format) {
    let seed = format.seed + 4;
    let count = in_parallel(seed, 400, |rng| {
        let plain = deflate_gen::plain(rng);
        let stream = loop {
            // Some zlib headers are bad.
            let stream = (format.member)(rng, &plain);
            if (format.read)(&stream, rng, false) {
                break stream;
            }
        };
        for size in 1..=64 {
            (format.check)(&(format.chunks)(&stream, &plain, size), &plain);
        }
        64
    });
    println!("{} every chunk size: seeds {seed:#x} to +3, {count} runs, chunks of 1 to 64 bytes each way", format.name);
}

fn flaky_readers_and_writers(format: Format) {
    let (seed, count) = (format.seed + 5, 100_000);
    in_parallel(seed, count, |rng| {
        let gz = stream(rng, format);
        let most = chunk(rng).max(64);
        (format.read)(&gz, rng, true);
        (format.write)(&gz, rng, most, true);
        // The encoder's own output differs, but not what arrives of the text.
        let plain = deflate_gen::plain(rng);
        (format.check)(&(format.encode_flaky)(rng, &plain), &plain);
        1
    });
    println!("{} flaky readers and writers: seeds {seed:#x} to +3, {count} streams each way", format.name);
}

fn flate2_inflates_ours(format: Format) {
    let (seed, count) = (format.seed + 6, 200_000);
    let (ours_total, real_total) = (AtomicUsize::new(0), AtomicUsize::new(0));
    // Inputs that ours makes more than a tenth longer, and how many times 0.1 % the worst is.
    let (much_longer, worst) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let bytes = in_parallel(seed, count, |rng| {
        let plain = deflate_gen::plain(rng);
        let (gz, flushed) = (format.encode)(rng, &plain);
        (format.check)(&gz, &plain);
        if !flushed {
            let real = (format.size_by_flate2)(&plain);
            if gz.len() > real + real / 10 + 40 {
                much_longer.fetch_add(1, Ordering::Relaxed);
                worst.fetch_max(gz.len() * 1_000 / real, Ordering::Relaxed);
            }
            ours_total.fetch_add(gz.len(), Ordering::Relaxed);
            real_total.fetch_add(real, Ordering::Relaxed);
        }
        plain.len()
    });
    let (a, b) = (ours_total.into_inner(), real_total.into_inner());
    println!(
        "{} by ours: seeds {seed:#x} to +3, {count} inputs, {bytes} bytes; sizes {a} to flate2's {b}, {:.4}; {much_longer:?} inputs over a tenth longer, the worst {worst:?} thousandths",
        format.name,
        a as f64 / b as f64
    );
    assert!(a as f64 <= b as f64 * 1.05);
    // Which matches are found is luck now and then, for odd inputs.
    assert!(much_longer.into_inner() * 10_000 <= count);
}

#[test]
fn encoders_to_read_from() {
    let (seed, count) = (0xC0DEC_0501, 60_000);
    in_parallel(seed, count, |rng| {
        let plain = deflate_gen::plain(rng);
        let source = Rng(rng.next());
        let input = || Flaky { inner: &plain[..], rng: source.clone(), most: 9_000, fails: true };
        let size = 1 + rng.below(3_000);
        let all = |mut e: Box<dyn Read + '_>| {
            let (mut out, mut part) = (Vec::new(), vec![0; size]);
            assert_eq!(e.read(&mut []).unwrap(), 0);
            loop {
                match e.read(&mut part) {
                    Ok(0) => return out,
                    Ok(count) => out.extend_from_slice(&part[..count]),
                    Err(_) => {}
                }
            }
        };
        let level = ours::Compression::default();
        zlib::check(&all(Box::new(ours::read::ZlibEncoder::new(input(), level))), &plain);
        deflate::check(&all(Box::new(ours::read::DeflateEncoder::new(input(), level))), &plain);
        1
    });
    println!("encoders to read from: seeds {seed:#x} to +3, {count} texts, zlib and raw deflate");
}

/// What a caller can do with an encoder after its end.
#[test]
fn encoders_after_the_end() {
    macro_rules! compare {
        ($($Encoder:ident)*) => {$(
            let mut a = ours::write::$Encoder::new(Vec::new(), ours::Compression::default());
            let mut b = real::write::$Encoder::new(Vec::new(), real::Compression::default());
            for e in [&mut a as &mut dyn Write, &mut b] {
                e.write_all(b"text").unwrap();
            }
            a.try_finish().unwrap();
            b.try_finish().unwrap();
            assert_eq!(a.total_out(), b.total_out());
            assert_eq!(show(&a.write(b"more")), show(&b.write(b"more")));
            assert_eq!(show(&a.write(b"")), show(&b.write(b"")));
            assert_eq!(show(&a.flush()), show(&b.flush()));
            assert_eq!(show(&a.try_finish()), show(&b.try_finish()));
            assert_eq!(a.finish().unwrap(), b.finish().unwrap());
        )*};
    }
    compare!(ZlibEncoder DeflateEncoder);
}

#[test]
fn ratio_on_text() {
    let mut rng = Rng(0xC0DEC_0207);
    let xml = oracle_flate2::xml::catalogue(&mut rng, 20_000);
    let mut json = String::from("[");
    for i in 0..40_000 {
        let n = rng.below(1_000_000);
        json.push_str(&format!(
            "{{\"group\":{},\"title\":\"Part {} of {}\",\"start\":\"2026-12-{:02}T{:02}:{:02}:00.000Z\",\"about\":\"{}\"}},",
            i / 50, n % 97, ["News", "Sport", "Caf\u{E9}", "Weather"][n % 4], 1 + n % 28, n % 24, n % 60,
            ["A look at the day's events", "Two friends set out", "", "The last part begins"][n / 7 % 4],
        ));
    }
    let source: Vec<u8> = ["deflate", "inflate", "huffman", "write", "read"]
        .iter()
        .flat_map(|name| std::fs::read(format!("{}/../src/{name}.rs", env!("CARGO_MANIFEST_DIR"))).unwrap())
        .collect();
    for (name, plain) in [("xml", xml.as_bytes()), ("json", json.as_bytes()), ("source", &source)] {
        let mut e = ours::write::GzEncoder::new(Vec::new(), ours::Compression::default());
        e.write_all(plain).unwrap();
        let gz = e.finish().unwrap();
        gz::check(&gz, plain);
        let real = gz::by_flate2(plain);
        println!("ratio {name}: {} bytes, {} ours, {real} flate2, {:.4}", plain.len(), gz.len(), gz.len() as f64 / real as f64);
        assert!(gz.len() as f64 <= real as f64 * 1.05);
    }
}
