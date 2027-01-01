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

/// What came of a stream: all that arrived, how much had arrived at each flush, and how it ended.
struct Story {
    out: Vec<u8>,
    marks: Vec<usize>,
    end: String,
    /// What the calls after a fault say, word for word.
    after: Vec<String>,
}

/// The errors of Flaky, after which a call is made again.
fn is_passing(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock | io::ErrorKind::BrokenPipe)
}

/// An error's text. A fault in a stream has one text, since the decoders find it in different calls.
fn told(error: &io::Error) -> String {
    let text = format!("{:?}: {error}", error.kind());
    if text.contains("deflate decompression error") || text.contains("corrupt deflate stream") {
        "corrupt deflate stream".to_string()
    } else {
        text
    }
}

fn again<T>(mut call: impl FnMut() -> io::Result<T>) -> Result<T, String> {
    loop {
        match call() {
            Ok(value) => return Ok(value),
            Err(error) if is_passing(&error) => {}
            Err(error) => return Err(told(&error)),
        }
    }
}

const CORRUPT: &str = "corrupt deflate stream";

/// The whole text of how a call goes.
fn exactly(mut call: impl FnMut() -> io::Result<()>) -> String {
    loop {
        match call() {
            Err(error) if is_passing(&error) => {}
            Err(error) => return format!("{:?}: {error}", error.kind()),
            Ok(()) => return "()".to_string(),
        }
    }
}

/// Where pieces end, and whether a flush follows.
fn plan(len: usize, rng: &mut Rng, most: usize) -> Vec<(usize, bool)> {
    let (mut all, mut at) = (Vec::new(), 0);
    while at < len {
        at = (at + 1 + rng.below(most)).min(len);
        all.push((at, rng.one_in(10)));
    }
    all
}

fn write_story<D: Write>(
    d: &mut D,
    gz: &[u8],
    plan: &[(usize, bool)],
    mut take: impl FnMut(&mut D) -> Vec<u8>,
    mut try_finish: impl FnMut(&mut D) -> io::Result<()>,
) -> Story {
    let mut story = Story { out: Vec::new(), marks: Vec::new(), end: String::new(), after: Vec::new() };
    let mut at = 0;
    let mut end = None;
    'pieces: for (stop, flushes) in plan {
        while at < *stop {
            match again(|| d.write(&gz[at..*stop])) {
                Ok(0) => {
                    // The stream is over, and what follows it isn't taken.
                    story.marks.push(at);
                    break 'pieces;
                }
                Ok(count) => at += count,
                Err(text) => {
                    end = Some(text);
                    break 'pieces;
                }
            }
        }
        if *flushes {
            if let Err(text) = again(|| d.flush()) {
                end = Some(text);
                break;
            }
            story.out.extend(take(d));
            story.marks.push(story.out.len());
        }
    }
    let last = again(|| try_finish(d)).map_or_else(|text| text, |()| "()".to_string());
    story.out.extend(take(d));
    story.end = end.unwrap_or(last);
    if story.end == CORRUPT {
        for _ in 0..2 {
            story.after.push(exactly(|| d.flush()));
            story.after.push(exactly(|| d.write(b"more").map(|_| ())));
            story.after.push(exactly(|| try_finish(d)));
        }
    }
    story
}

fn read_story<D: Read>(d: &mut D, sizes: &mut Rng, most: usize) -> Story {
    let mut story = Story { out: Vec::new(), marks: Vec::new(), end: String::new(), after: Vec::new() };
    let mut part = vec![0; most];
    for _ in 0..if most < 300 { 3_000 } else { usize::MAX } {
        let size = 1 + sizes.below(most);
        match again(|| d.read(&mut part[..size])) {
            Ok(0) => {
                story.end = "over".to_string();
                break;
            }
            Ok(count) => story.out.extend_from_slice(&part[..count]),
            Err(text) => {
                story.end = text;
                break;
            }
        }
    }
    if story.end == CORRUPT {
        story.after.push(exactly(|| d.read(&mut [0; 9]).map(|_| ())));
    }
    story
}

/// Streams that both refuse, one for a fault and one for its early end.
static UNLIKE: AtomicUsize = AtomicUsize::new(0);

/// Whether they ended alike. A stream that is cut short and has a fault too may fail for either: zlib-rs finds some faults
/// only when it gets to use a code, and some before all of a code's bits are there.
fn same_end(ours: &Story, real: &Story) -> bool {
    const BOTH: [&str; 2] = ["corrupt deflate stream", "UnexpectedEof: incomplete deflate stream"];
    if ours.end != real.end && BOTH.contains(&ours.end.as_str()) && BOTH.contains(&real.end.as_str()) {
        UNLIKE.fetch_add(1, Ordering::Relaxed);
        return false;
    }
    assert_eq!(ours.end, real.end);
    assert_eq!(ours.after, real.after);
    ours.end != BOTH[0]
}

fn same(ours: &Story, real: &Story) {
    if same_end(ours, real) {
        assert_eq!(ours.marks, real.marks);
        assert!(ours.out == real.out);
    }
    assert!(ours.out.starts_with(&real.out) && ours.out.len() <= real.out.len() + 1, "{} {}; {} {}; {:?} {:?}", ours.out.len(), real.out.len(), ours.end, real.end, ours.marks, real.marks);
}

/// At a fault, both drop what the failing call decompressed. With `pieces` the input came in many: then one may see a fault
/// that is at the end of a piece a call before the other, and so drop another call's output.
fn same_read(ours: &Story, real: &Story, pieces: bool) {
    assert!(ours.out.starts_with(&real.out) || real.out.starts_with(&ours.out));
    if ours.end.is_empty() || real.end.is_empty() {
        // It was told to stop before the end.
        return;
    }
    let alike = same_end(ours, real);
    if ours.end == real.end && ours.out.len() != real.out.len() {
        assert!(pieces && !alike, "{} {} {}", ours.out.len(), real.out.len(), ours.end);
        UNLIKE.fetch_add(1, Ordering::Relaxed);
    }
}

macro_rules! compared {
    ($module:ident, $Writer:ident, $Reader:ident, $Encoder:ident) => {
        mod $module {
            use super::*;

            /// Writes a stream in pieces to both decoders, and compares all that arrives after each flush, how
            /// much they take, and how they end.
            pub fn compare_write(gz: &[u8], rng: &mut Rng, most: usize, flaky: bool) -> bool {
                let seed = rng.next();
                let sink = || Flaky { inner: Vec::new(), rng: Rng(seed), most: if flaky { 3_000 } else { usize::MAX }, fails: flaky };
                let plan = plan(gz.len(), rng, most);
                let mut a = ours::write::$Writer::new(sink());
                let mut b = real::write::$Writer::new(sink());
                let x = write_story(&mut a, gz, &plan, |d| std::mem::take(&mut d.get_mut().inner), |d| d.try_finish());
                let y = write_story(&mut b, gz, &plan, |d| std::mem::take(&mut d.get_mut().inner), |d| d.try_finish());
                same(&x, &y);
                x.end == "()"
            }

            pub fn compare_read(gz: &[u8], rng: &mut Rng, flaky: bool) -> bool {
                let seed = rng.next();
                let source = || Flaky {
                    inner: gz,
                    rng: Rng(seed),
                    most: if flaky { 700 } else { usize::MAX },
                    fails: flaky,
                };
                let most = [1, 7, 300, 40_000, 140_000][rng.below(5)];
                let sizes = Rng(rng.next());
                let x = read_story(&mut ours::read::$Reader::new(source()), &mut sizes.clone(), most);
                let y = read_story(&mut real::read::$Reader::new(source()), &mut sizes.clone(), most);
                same_read(&x, &y, true);
                // With a buffer, what follows the stream stays there.
                let (mut a, mut b) = (ours::bufread::$Reader::new(gz), real::bufread::$Reader::new(gz));
                let x = read_story(&mut a, &mut sizes.clone(), most);
                let y = read_story(&mut b, &mut sizes.clone(), most);
                same_read(&x, &y, false);
                if x.end == "over" {
                    assert_eq!(a.into_inner(), b.into_inner());
                }
                x.end == "over"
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
                    if rng.one_in(8) {
                        // It may fail half way, and isn't tried again.
                        let _ = e.flush();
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
                    for d in [&mut a as &mut dyn Write, &mut b] {
                        d.write_all(piece).unwrap();
                        d.flush().unwrap();
                    }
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
    let unlike = UNLIKE.load(Ordering::Relaxed);
    println!("{} mutated: seeds {seed:#x} to +3, {count} streams, {good} still good; in this process so far, {unlike} bad ones failed for another reason or a call apart", format.name);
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
    // Level 6 tries fewer codes and looks less far than zlib-rs, which shows for two random symbols and for short runs.
    assert!(much_longer.into_inner() * 2_500 <= count);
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
    let source: Vec<u8> = ["engine", "bufread", "gz", "write", "read"]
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

/// Every level, each way, for the three formats and with any header.
#[test]
fn every_level() {
    let (seed, count) = (0xC0DEC_0601, 20_000);
    let sizes: Vec<AtomicUsize> = (0..11).map(|_| AtomicUsize::new(0)).collect();
    in_parallel(seed, count, |rng| {
        let plain = deflate_gen::plain(rng);
        for level in 0..=10 {
            let ours_level = ours::Compression::new(level);
            let mut e = ours::write::DeflateEncoder::new(Vec::new(), ours_level);
            for piece in plain.chunks(1 + rng.below(plain.len() + 1)) {
                e.write_all(piece).unwrap();
            }
            let raw = e.finish().unwrap();
            deflate::check(&raw, &plain);
            sizes[level as usize].fetch_add(raw.len(), Ordering::Relaxed);
            let mut z = Vec::new();
            ours::read::ZlibEncoder::new(&plain[..], ours_level).read_to_end(&mut z).unwrap();
            zlib::check(&z, &plain);
        }
        1
    });
    println!("every level: seeds {seed:#x} to +3, {count} inputs, bytes by level {sizes:?}");
}

/// The same builder calls give the same header, and both read it alike.
#[test]
fn headers_by_builder() {
    let (seed, count) = (0xC0DEC_0701, 40_000);
    in_parallel(seed, count, |rng| {
        let (mut a, mut b) = (ours::GzBuilder::new(), real::GzBuilder::new());
        if rng.one_in(2) {
            let time = rng.next() as u32;
            (a, b) = (a.mtime(time), b.mtime(time));
        }
        if rng.one_in(2) {
            let system = rng.next() as u8;
            (a, b) = (a.operating_system(system), b.operating_system(system));
        }
        if rng.one_in(2) {
            let most = if rng.one_in(50) { 65_536 } else { 50 };
            let extra: Vec<u8> = (0..rng.below(most)).map(|_| rng.next() as u8).collect();
            (a, b) = (a.extra(extra.clone()), b.extra(extra));
        }
        let mut text = || (0..rng.below(60)).map(|_| 1 + rng.below(255) as u8).collect::<Vec<u8>>();
        let (name, comment) = (text(), text());
        if rng.one_in(2) {
            (a, b) = (a.filename(name.clone()), b.filename(name));
        }
        if rng.one_in(2) {
            (a, b) = (a.comment(comment.clone()), b.comment(comment));
        }
        let level = rng.below(10) as u32;
        let (mut x, mut y) = (Vec::new(), Vec::new());
        a.clone().read(&b""[..], ours::Compression::new(level)).read_to_end(&mut x).unwrap();
        b.read(&b""[..], real::Compression::new(level)).read_to_end(&mut y).unwrap();
        // The same but for how the empty stream is written, which takes 2 bytes, or 5 if it is stored.
        let head = y.len() - if level == 0 { 13 } else { 10 };
        assert!(x[..head] == y[..head], "{head} {x:02x?} {y:02x?}");
        let (ours_read, real_read) = (ours::read::MultiGzDecoder::new(&x[..]), real::read::MultiGzDecoder::new(&x[..]));
        let (p, q) = (ours_read.header().unwrap(), real_read.header().unwrap());
        assert_eq!((p.filename(), p.extra(), p.comment()), (q.filename(), q.extra(), q.comment()));
        assert_eq!((p.operating_system(), p.mtime(), p.mtime_as_datetime()), (q.operating_system(), q.mtime(), q.mtime_as_datetime()));
        1
    });
    println!("headers by builder: seeds {seed:#x} to +3, {count} headers");
}

/// Several members from a reader, good and damaged.
#[test]
fn members_to_read() {
    let (seed, count) = (0xC0DEC_0801, 200_000);
    let good = in_parallel(seed, count, |rng| {
        let mut gz = stream(rng, GZIP);
        if rng.one_in(2) && !gz.is_empty() {
            let at = rng.below(gz.len());
            gz[at] ^= 1 << rng.below(8);
        }
        let most = [1, 7, 300, 40_000, 140_000][rng.below(5)];
        let sizes = Rng(rng.next());
        let x = read_story(&mut ours::read::MultiGzDecoder::new(&gz[..]), &mut sizes.clone(), most);
        let y = read_story(&mut real::read::MultiGzDecoder::new(&gz[..]), &mut sizes.clone(), most);
        same_read(&x, &y, true);
        // And one member to a writer.
        let plan = plan(gz.len(), rng, most);
        let (mut a, mut b) = (ours::write::GzDecoder::new(Vec::new()), real::write::GzDecoder::new(Vec::new()));
        let p = write_story(&mut a, &gz, &plan, |d| std::mem::take(d.get_mut()), |d| d.try_finish());
        let q = write_story(&mut b, &gz, &plan, |d| std::mem::take(d.get_mut()), |d| d.try_finish());
        same(&p, &q);
        (x.end == "over") as usize
    });
    println!("members to read: seeds {seed:#x} to +3, {count} files, {good} good");
}

/// Compress and Decompress, each against the other crate's, with small and large buffers.
#[test]
fn buffer_to_buffer() {
    let (seed, count) = (0xC0DEC_0901, 60_000);
    in_parallel(seed, count, |rng| {
        let mut plain = deflate_gen::plain(rng);
        let zlib = rng.one_in(2);
        let small = if rng.one_in(2) { 100 } else { 70_000 };
        plain.truncate(small * 20);
        let (most_in, most_out) = (1 + rng.below(small), 20 + rng.below(small));
        let level = rng.below(10) as u32;
        macro_rules! both_ways {
            ($from:ident $to:ident) => {{
                let mut c = $from::Compress::new($from::Compression::new(level), zlib);
                let (mut stream, mut out) = (Vec::new(), vec![0; most_out]);
                loop {
                    let at = c.total_in() as usize;
                    let end = (at + most_in).min(plain.len());
                    let flush = if end == plain.len() { $from::FlushCompress::Finish } else if rng.one_in(9) { $from::FlushCompress::Sync } else { $from::FlushCompress::None };
                    let before = c.total_out() as usize;
                    let status = c.compress(&plain[at..end], &mut out, flush).unwrap();
                    stream.extend_from_slice(&out[..c.total_out() as usize - before]);
                    if status == $from::Status::StreamEnd {
                        break;
                    }
                }
                assert_eq!(stream.len() as u64, c.total_out());
                let mut d = $to::Decompress::new(zlib);
                let mut all = Vec::new();
                loop {
                    let (at, before) = (d.total_in() as usize, d.total_out() as usize);
                    let status = d.decompress(&stream[at..(at + most_in).min(stream.len())], &mut out, $to::FlushDecompress::None).unwrap();
                    all.extend_from_slice(&out[..d.total_out() as usize - before]);
                    if status == $to::Status::StreamEnd {
                        break;
                    }
                }
                assert!(all == plain && d.total_in() == stream.len() as u64);
            }};
        }
        both_ways!(ours real);
        both_ways!(real ours);
        both_ways!(ours ours);
        1
    });
    println!("buffer to buffer: seeds {seed:#x} to +3, {count} texts, three ways");
}

/// Streams that stop anywhere and go on in another reader, by into_parts.
#[test]
fn parts() {
    let (seed, count) = (0xC0DEC_0A01, 40_000);
    in_parallel(seed, count, |rng| {
        let mut plain = deflate_gen::plain(rng);
        plain.truncate(60_000);
        let (zlib, level) = (rng.one_in(2), rng.below(10) as u32);
        let extra = rng.one_in(3);
        let seed = rng.next();
        macro_rules! all {
            ($from:ident $Encoder:ident $Decoder:ident) => {{
                let mut rng = Rng(seed);
                let mut told = Vec::new();
                let (mut stream, mut room) = (Vec::new(), vec![0; 1 + rng.below(9_000)]);
                let mut encoder = $from::bufread::$Encoder::new(&plain[..], $from::Compression::new(level));
                loop {
                    let count = encoder.read(&mut room).unwrap();
                    if count == 0 {
                        break;
                    }
                    stream.extend_from_slice(&room[..count]);
                    let (rest, state) = encoder.into_parts();
                    encoder = $from::bufread::$Encoder::new_with_compress(rest, state);
                }
                // A stream that is over takes no more text, until it is reset.
                let (_, state) = encoder.into_parts();
                let mut encoder = $from::bufread::$Encoder::new_with_compress(if extra { &b"more"[..] } else { &[] }, state);
                told.push(format!("{:?}", encoder.read(&mut room)));
                let (_, mut state) = encoder.into_parts();
                state.reset();
                let mut again = Vec::new();
                $from::bufread::$Encoder::new_with_compress(&plain[..], state).read_to_end(&mut again).unwrap();
                assert!(again == stream);

                let (mut decoder, mut out) = ($from::bufread::$Decoder::new(&stream[..]), Vec::new());
                loop {
                    let count = decoder.read(&mut room).unwrap();
                    if count == 0 {
                        break;
                    }
                    out.extend_from_slice(&room[..count]);
                    let (rest, state) = decoder.into_parts();
                    decoder = $from::bufread::$Decoder::new_with_decompress(rest, state);
                }
                assert!(out == plain);
                let (rest, state) = decoder.into_parts();
                told.push(format!("{} {} {}", rest.len(), state.total_out(), state.total_in() == stream.len() as u64));
                let mut decoder = $from::bufread::$Decoder::new_with_decompress(&b"more"[..], state);
                told.push(format!("{:?}", decoder.read(&mut room)));

                // A writer takes an ended stream too.
                let mut state = $from::Compress::new($from::Compression::new(level), true);
                state.compress_vec(b"text", &mut Vec::with_capacity(99), $from::FlushCompress::Finish).unwrap();
                let mut encoder = $from::write::ZlibEncoder::new_with_compress(Vec::new(), state);
                told.push(format!("{:?}", encoder.write(b"more")));
                told.push(format!("{:?}", encoder.try_finish()));
                told
            }};
        }
        if zlib {
            assert_eq!(all!(ours ZlibEncoder ZlibDecoder), all!(real ZlibEncoder ZlibDecoder));
        } else {
            assert_eq!(all!(ours DeflateEncoder DeflateDecoder), all!(real DeflateEncoder DeflateDecoder));
        }
        1
    });
    println!("parts: seeds {seed:#x} to +3, {count} texts, zlib and raw deflate");
}

/// Whole buffers at each level, read back by flate2 and by ours.
#[test]
fn whole_buffers() {
    use ours::whole::{gunzip, gzip, zlib};
    let (seed, count) = (0xC0DEC_0B01, 60_000);
    in_parallel(seed, count, |rng| {
        let mut plain = deflate_gen::plain(rng);
        if rng.one_in(30) {
            plain = plain.repeat(1 + 200_000 / (plain.len() + 1));
        }
        // Level 1 has an encoder of its own.
        let level = ours::Compression::new(if rng.one_in(2) { 1 } else { rng.below(11) as u32 });
        let (gz, z) = (gzip(&plain, level), zlib(&plain, level));
        let (mut a, mut b) = (Vec::new(), Vec::new());
        real::bufread::MultiGzDecoder::new(&gz[..]).read_to_end(&mut a).unwrap();
        let mut decoder = real::bufread::ZlibDecoder::new(&z[..]);
        decoder.read_to_end(&mut b).unwrap();
        assert!(a == plain && b == plain && decoder.into_inner().is_empty());
        assert!(gunzip(&gz).unwrap() == plain);
        1
    });
    println!("whole buffers: seeds {seed:#x} to +3, {count} texts, gzip and zlib");
}
