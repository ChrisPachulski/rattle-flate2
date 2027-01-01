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
    let mut crc = crate::crc32::Crc::default();
    crc.update(b"123456789");
    assert_eq!(crc.sum(), 0xCBF4_3926);
    crc.update(&[7; 1000]);
    let mut slow = crate::crc32::Crc::default();
    for b in b"123456789".iter().chain([7; 1000].iter()) {
        slow.update(&[*b]);
    }
    assert_eq!(crc.trailer(), slow.trailer());
    // Long parts, whose words are moved, and short ones, which go through the tables.
    let long: Vec<u8> = (0..100_000u32).map(|i| (i.wrapping_mul(i) >> 7) as u8).collect();
    for size in [6143, 6144, 6145, 7000, 32768, 32769, 99_999] {
        let (mut whole, mut parts) = (crate::crc32::Crc::default(), crate::crc32::Crc::default());
        whole.update(b"before");
        whole.update(&long[..size]);
        parts.update(b"before");
        for part in long[..size].chunks(999) {
            parts.update(part);
        }
        assert_eq!(whole.sum(), parts.sum());
    }
    assert_eq!(crc.trailer()[4..], [0xF1, 3, 0, 0]);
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
    let mut adler = crate::adler32::Adler::default();
    adler.update(&out);
    let good: Vec<u8> = [&[0x78, 0xDA][..], &HELLO[10..21], &adler.sum().to_be_bytes()].concat();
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

#[test]
fn adler_by_blocks() {
    let bytes: Vec<u8> = (0..100_000u32).map(|i| (i.wrapping_mul(i) >> 7) as u8 | 0x81).collect();
    let mut whole = crate::adler32::Adler::default();
    whole.update(&bytes);
    let mut slow = crate::adler32::Adler::default();
    for part in bytes.chunks(37) {
        slow.update(part);
    }
    assert_eq!(whole.sum(), slow.sum());
    let mut wikipedia = crate::adler32::Adler::default();
    wikipedia.update(b"Wikipedia");
    assert_eq!(wikipedia.sum(), 0x11E6_0398);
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
    let mut crc = crate::crc32::Crc::default();
    crc.update(&gz);
    gz.extend_from_slice(&crc.sum().to_le_bytes()[..2]);
    gz.extend_from_slice(&hello()[10..]);
    for chunk in 1..gz.len() {
        assert_eq!(write(&gz, chunk).unwrap(), b"hello hello hello hello\n");
    }
    gz[12] = b'w';
    assert_eq!(message(write(&gz, 3)), "corrupt gzip stream does not have a matching checksum");
}
