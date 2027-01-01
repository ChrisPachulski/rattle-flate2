use crate::Compression;
use crate::read::GzDecoder;
use crate::write::{GzEncoder, MultiGzDecoder};
use std::io::{Read, Write};

/// "hello hello hello hello\n" by gzip -9n.
const HELLO: [u8; 29] = [
    0x1F, 0x8B, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x03, 0xCB, 0x48, 0xCD, 0xC9, 0xC9, 0x57, 0xC8, 0x40,
    0x27, 0xB9, 0x00, 0x00, 0x88, 0x59, 0x0B, 0x18, 0x00, 0x00, 0x00,
];

fn hello() -> Vec<u8> {
    HELLO.to_vec()
}

fn compress(bytes: &[u8]) -> Vec<u8> {
    let mut e = GzEncoder::new(Vec::new(), Compression::default());
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

fn read(gz: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    GzDecoder::new(gz).read_to_end(&mut out)?;
    Ok(out)
}

fn write(gz: &[u8], chunk: usize) -> std::io::Result<Vec<u8>> {
    let mut d = MultiGzDecoder::new(Vec::new());
    for part in gz.chunks(chunk) {
        d.write_all(part)?;
    }
    d.finish()
}

fn message(result: std::io::Result<Vec<u8>>) -> String {
    match result {
        Ok(out) => format!("{} bytes", out.len()),
        Err(error) => error.to_string(),
    }
}

#[test]
fn checksums() {
    let mut crc = crate::Crc::default();
    crc.update(b"123456789");
    assert_eq!(crc.sum(), 0xCBF4_3926);
    crc.update(&[7; 1000]);
    let mut slow = crate::Crc::default();
    for b in b"123456789".iter().chain([7; 1000].iter()) {
        slow.update(&[*b]);
    }
    assert_eq!((crc.sum(), crc.amount()), (slow.sum(), 1009));
    // Long parts, whose words are moved, and short ones, which go through the tables.
    let long: Vec<u8> = (0..100_000u32).map(|i| (i.wrapping_mul(i) >> 7) as u8).collect();
    for size in [6143, 6144, 6145, 7000, 32768, 32769, 99_999] {
        let (mut whole, mut parts) = (crate::Crc::default(), crate::Crc::default());
        whole.update(b"before");
        whole.update(&long[..size]);
        parts.update(b"before");
        for part in long[..size].chunks(999) {
            parts.update(part);
        }
        assert_eq!(whole.sum(), parts.sum());
    }
}

#[test]
fn reads_what_gzip_wrote() {
    assert_eq!(read(&hello()).unwrap(), b"hello hello hello hello\n");
    assert_eq!(write(&hello(), 1).unwrap(), b"hello hello hello hello\n");
}

#[test]
fn round_trips() {
    let mut random: Vec<u8> = Vec::new();
    let mut state = 1u32;
    for _ in 0..200_000 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        random.push((state >> 24) as u8);
    }
    let text = "<programme channel=\"a.us\"><title>News</title></programme>\n".repeat(5_000);
    for bytes in [&b""[..], b"a", b"abcabcabcabc", &[0; 100_000], &random, text.as_bytes()] {
        let gz = compress(bytes);
        assert!(gz.len() <= bytes.len() + bytes.len() / 3_000 + 40);
        assert_eq!(read(&gz).unwrap(), bytes);
        for chunk in [1, 7, 4096, usize::MAX] {
            assert_eq!(write(&gz, chunk).unwrap(), bytes);
        }
    }
}

struct Pipe(std::sync::mpsc::Sender<Vec<u8>>);

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        // Fewer than it is asked to, as a socket may.
        let count = bytes.len().min(100);
        self.0.send(bytes[..count].to_vec()).unwrap();
        Ok(count)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A block that covers more text than the buffer keeps, and isn't short.
#[test]
fn long_blocks() {
    let mut text = String::new();
    let mut state = 7u32;
    while text.len() < 1_000_000 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        text.push_str(&format!("{{\"id\":{},\"title\":\"Episode\"}},", state >> 8));
    }
    let gz = compress(text.as_bytes());
    assert!(gz.len() < text.len() / 5);
    assert_eq!(read(&gz).unwrap(), text.as_bytes());
}

#[test]
fn a_flush_makes_all_input_readable() {
    let (pipe, received) = std::sync::mpsc::channel();
    let mut e = GzEncoder::new(Pipe(pipe), Compression::default());
    let mut d = MultiGzDecoder::new(Vec::new());
    let mut sent = Vec::new();
    for part in [&b"one two "[..], b"", b"two one two", &[b'x'; 70_000]] {
        e.write_all(part).unwrap();
        e.flush().unwrap();
        sent.extend_from_slice(part);
        for piece in received.try_iter() {
            d.write_all(&piece).unwrap();
        }
        d.flush().unwrap();
        assert_eq!(d.get_mut().as_slice(), sent.as_slice());
    }
}

#[test]
fn zlib_and_raw_streams() {
    use crate::{read, write};
    let mut out = Vec::new();
    read::DeflateDecoder::new(&HELLO[10..]).read_to_end(&mut out).unwrap();
    assert_eq!(out, b"hello hello hello hello\n");
    let good: Vec<u8> = [&[0x78, 0xDA][..], &HELLO[10..21], &adler(&out).to_be_bytes()].concat();
    let text = "some text to compress ".repeat(1_000);
    for (stream, plain) in [(good.clone(), out), (zlib_of(text.as_bytes()), text.into_bytes())] {
        let mut out = Vec::new();
        read::ZlibDecoder::new(&stream[..]).read_to_end(&mut out).unwrap();
        assert!(out == plain);
        let mut d = write::ZlibDecoder::new(Vec::new());
        for byte in stream.chunks(1) {
            d.write_all(byte).unwrap();
        }
        // Nothing is taken after the end.
        assert_eq!(d.write(b"more").unwrap(), 0);
        assert!(d.finish().unwrap() == plain);
    }
    let mut bad = good.clone();
    bad[16] ^= 1;
    assert_eq!(message(read::ZlibDecoder::new(&bad[..]).read_to_end(&mut Vec::new()).map(|_| vec![])), "corrupt deflate stream");
    let mut d = write::ZlibDecoder::new(Vec::new());
    d.write_all(&good[..14]).unwrap();
    assert_eq!(message(d.finish()), "incomplete deflate stream");
}

fn zlib_of(bytes: &[u8]) -> Vec<u8> {
    let mut e = crate::write::ZlibEncoder::new(Vec::new(), Compression::default());
    e.write_all(bytes).unwrap();
    e.try_finish().unwrap();
    let total = e.total_out();
    let out = e.finish().unwrap();
    assert_eq!(out.len() as u64, total);
    let mut read = Vec::new();
    crate::read::ZlibEncoder::new(bytes, Compression::default()).read_to_end(&mut read).unwrap();
    assert!(read == out);
    out
}

/// By RFC 1950.
fn adler(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1, 0);
    for byte in bytes {
        a = (a + *byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    b << 16 | a
}

#[test]
fn adler_by_blocks() {
    assert_eq!(adler(b"Wikipedia"), 0x11E6_0398);
    let bytes: Vec<u8> = (0..100_000u32).map(|i| (i.wrapping_mul(i) >> 7) as u8 | 0x81).collect();
    let stream = zlib_of(&bytes);
    assert_eq!(stream[stream.len() - 4..], adler(&bytes).to_be_bytes());
}

#[test]
fn members_in_a_row() {
    let mut two = hello();
    two.extend_from_slice(&compress(b"more"));
    assert_eq!(write(&two, 5).unwrap(), b"hello hello hello hello\nmore");
    assert_eq!(read(&two).unwrap(), b"hello hello hello hello\n");
    two.extend_from_slice(b"some garbage");
    assert_eq!(message(write(&two, 5)), "invalid gzip header");
}

#[test]
fn refuses_damage() {
    let gz = hello();
    assert_eq!(message(write(&gz[..19], 64)), "incomplete deflate stream");
    assert_eq!(message(write(&gz[..25], 64)), "corrupt gzip stream does not have a matching checksum");
    assert_eq!(message(read(&gz[..25])), "unexpected end of file");
    let mut bad = gz.clone();
    bad[24] = 25;
    assert_eq!(message(read(&bad)), "corrupt gzip stream does not have a matching checksum");
    // A block of type 3.
    bad[10] = 7;
    assert_eq!(message(read(&bad)), "corrupt deflate stream");
    assert_eq!(message(write(&bad, 1)), "corrupt deflate stream");
    assert_eq!(message(read(b"plain")), "unexpected end of file");
    assert_eq!(message(read(b"plain text, not gzip")), "invalid gzip header");
}

#[test]
fn headers_with_everything() {
    let mut gz = vec![0x1F, 0x8B, 8, 0b11110, 1, 2, 3, 4, 0, 3, 3, 0, b'x', b'y', b'z'];
    gz.extend_from_slice(b"name\0comment\0");
    let mut crc = crate::Crc::default();
    crc.update(&gz);
    gz.extend_from_slice(&crc.sum().to_le_bytes()[..2]);
    gz.extend_from_slice(&hello()[10..]);
    for chunk in 1..gz.len() {
        assert_eq!(write(&gz, chunk).unwrap(), b"hello hello hello hello\n");
    }
    gz[12] = b'w';
    assert_eq!(message(write(&gz, 3)), "corrupt gzip stream does not have a matching checksum");
}

#[test]
fn checksums_combine() {
    let bytes: Vec<u8> = (0..50_000u32).map(|i| (i.wrapping_mul(i) >> 9) as u8).collect();
    for at in [0, 1, 7, 4096, 49_999, 50_000] {
        let (mut whole, mut first, mut second) = (crate::Crc::new(), crate::Crc::new(), crate::Crc::new());
        whole.update(&bytes);
        first.update(&bytes[..at]);
        second.update(&bytes[at..]);
        first.combine(&second);
        assert_eq!((first.sum(), first.amount()), (whole.sum(), whole.amount()));
        first.update(b"more");
        whole.update(b"more");
        assert_eq!(first.sum(), whole.sum());
    }
}

#[test]
fn members_from_a_reader() {
    use crate::{bufread, read};
    let mut two = hello();
    two.extend_from_slice(&compress(b"more"));
    let mut out = Vec::new();
    read::MultiGzDecoder::new(&two[..]).read_to_end(&mut out).unwrap();
    assert_eq!(out, b"hello hello hello hello\nmore");
    // What follows the first member stays.
    let mut first = bufread::GzDecoder::new(&two[..]);
    out.clear();
    first.read_to_end(&mut out).unwrap();
    assert_eq!(first.into_inner(), &two[29..]);
    two.push(0);
    let error = read::MultiGzDecoder::new(&two[..]).read_to_end(&mut out).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
}

#[test]
fn header_fields() {
    use crate::{GzBuilder, read, write};
    let builder = GzBuilder::new().mtime(7).operating_system(3).extra("xyz").filename("name").comment("");
    let mut e = builder.clone().write(Vec::new(), Compression::best());
    e.write_all(b"text").unwrap();
    let gz = e.finish().unwrap();
    assert_eq!(gz[..27], *b"\x1F\x8B\x08\x1C\x07\0\0\0\x02\x03\x03\0xyzname\0\0\x2B\x49\xAD\x28\x01\0".first_chunk::<27>().unwrap());
    let mut again = Vec::new();
    builder.read(&b"text"[..], Compression::best()).read_to_end(&mut again).unwrap();
    assert_eq!(gz, again);
    let d = read::GzDecoder::new(&gz[..]);
    let header = d.header().unwrap();
    assert_eq!((header.mtime(), header.operating_system()), (7, 3));
    assert_eq!((header.extra(), header.filename(), header.comment()), (Some(&b"xyz"[..]), Some(&b"name"[..]), Some(&b""[..])));
    let mut d = write::GzDecoder::new(Vec::new());
    assert!(d.header().is_none());
    d.write_all(&gz).unwrap();
    assert_eq!(d.header().unwrap().filename(), Some(&b"name"[..]));
    // A single member is all that it takes.
    assert_eq!(d.write(&gz).unwrap(), 0);
    assert_eq!(d.finish().unwrap(), b"text");
}

#[test]
fn from_buffer_to_buffer() {
    use crate::{Compress, Decompress, FlushCompress, FlushDecompress, Status};
    let text = "from one buffer to another ".repeat(3_000);
    for zlib in [false, true] {
        let mut c = Compress::new(Compression::fast(), zlib);
        let mut stream = Vec::with_capacity(10_000);
        assert_eq!(c.compress_vec(text.as_bytes(), &mut stream, FlushCompress::Finish).unwrap(), Status::StreamEnd);
        assert_eq!((c.total_in(), c.total_out()), (text.len() as u64, stream.len() as u64));
        assert!(c.compress(b"more", &mut [0; 9], FlushCompress::None).is_err());
        let mut d = Decompress::new(zlib);
        let (mut out, mut at) = (Vec::new(), 0);
        loop {
            let mut part = Vec::with_capacity(1_000);
            let status = d.decompress_vec(&stream[at..], &mut part, FlushDecompress::None).unwrap();
            at = d.total_in() as usize;
            out.extend_from_slice(&part);
            if status == Status::StreamEnd {
                break;
            }
        }
        assert!(out == text.as_bytes() && at == stream.len());
        assert_eq!(d.decompress(&[], &mut [0; 9], FlushDecompress::None).unwrap(), Status::StreamEnd);
    }
    // FDICT, and the checksum of a dictionary.
    let error = Decompress::new(true).decompress(&[0x78, 0xBB, 1, 2, 3, 4], &mut [0; 9], FlushDecompress::None).unwrap_err();
    assert_eq!(error.needs_dictionary(), Some(0x0102_0304));
}

/// A flush that has no room for its output, and then the end.
#[test]
fn an_end_after_half_a_flush() {
    use crate::{Compress, Decompress, FlushCompress, FlushDecompress, Status};
    for zlib in [false, true] {
        let mut c = Compress::new(Compression::default(), zlib);
        let (mut stream, mut few) = (Vec::new(), [0; 3]);
        assert_eq!(c.compress(b"some text", &mut few, FlushCompress::Sync).unwrap(), Status::Ok);
        stream.extend_from_slice(&few);
        loop {
            let before = c.total_out();
            let status = c.compress(b"", &mut few, FlushCompress::Finish).unwrap();
            stream.extend_from_slice(&few[..(c.total_out() - before) as usize]);
            if status == Status::StreamEnd {
                break;
            }
        }
        let mut text = Vec::with_capacity(100);
        assert_eq!(Decompress::new(zlib).decompress_vec(&stream, &mut text, FlushDecompress::None).unwrap(), Status::StreamEnd);
        assert_eq!(text, b"some text");
    }
}

#[test]
fn whole_buffers() {
    use crate::whole::{gunzip, gzip, zlib};
    let text = "a whole text at once ".repeat(70_000);
    for (part, level) in [0, 1, 50, 20_000, 100_000, text.len()].into_iter().flat_map(|part| [0, 1, 6].map(|level| (part, level))) {
        let part = &text.as_bytes()[..part];
        let gz = gzip(part, Compression::new(level));
        assert_eq!(gunzip(&gz).unwrap(), part);
        assert_eq!(read(&gz).unwrap(), part);
        assert_eq!(gunzip(&[&gz[..], &gz[..]].concat()).unwrap(), [part, part].concat());
        assert!(gunzip(&gz[..gz.len() - 1]).is_none());
        let mut out = Vec::new();
        crate::read::ZlibDecoder::new(&zlib(part, Compression::fast())[..]).read_to_end(&mut out).unwrap();
        assert_eq!(out, part);
    }
    assert!(gunzip(b"").is_none() && gunzip(b"abc").is_none());
}

#[test]
fn levels() {
    let text: String = (0..20_000u32).map(|i| format!("{{\"id\":{},\"n\":{}}},", i, i.wrapping_mul(7919) % 1000)).collect();
    let mut sizes = Vec::new();
    for level in 0..=10 {
        let mut e = GzEncoder::new(Vec::new(), Compression::new(level));
        e.write_all(text.as_bytes()).unwrap();
        let gz = e.finish().unwrap();
        assert_eq!(read(&gz).unwrap(), text.as_bytes());
        sizes.push(gz.len());
    }
    assert!(sizes[0] > text.len() && sizes[1] > sizes[6] && sizes[6] >= sizes[9]);
}
