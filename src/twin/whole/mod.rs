// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
//! Whole buffers in one call, each way.
//!
//! The contracts name the reference decoders: `gunzip`, and `stream` and `inflate` of Rattle's `examples/zlib`.

use crate::twin::shim::Zeroed;
use crate::twin::gunzip::{Gunzip, Status as GzipStatus};
use crate::twin::zencode::{Ask, Encoder, Format};

/// Compresses `text` into one gzip member or one zlib stream. Level 0 only stores, and levels go up to 10.
pub fn compress(format: Format, text: &[u8], level: u8) -> Vec<u8>
{
    let mut out = Vec::zeroed(text.len() + 6 * (text.len() / 1024) + 31);
    let mut encoder = Encoder::new(format, level);
    let part = encoder.feed(text, &mut out, Ask::End);
    out.truncate(part.wrote);
    out
}

/// What a gzip file holds, which may have many members. It is `None` if the file is malformed or cut short.
///
/// That it ends isn't proved, since no contract says how soon a decoder refuses a malformed file.
pub fn decompress(file: &[u8]) -> Option<Vec<u8>>
{
    let mut out = Vec::zeroed(hint(file));
    let mut decoder = Gunzip::new();
    let (mut read, mut wrote) = (0, 0);
    'parts: loop {
        let part = decoder.feed(file.split_at(read).1, out.split_at_mut(wrote).1);
        read += part.read;
        wrote += part.wrote;

        match part.status {
            GzipStatus::NeedOutput => out.extend_zeroed(ROOM),
            GzipStatus::NeedInput => {
                if !decoder.is_complete() {
                    return None;
                }
                out.truncate(wrote);
                return Some(out);
            }
            _ => return None,
        }
    }
}

/// How much room is added at a time
const ROOM: usize = 1 << 20;

/// How much room to begin with. The last four bytes of a file with one member say how long its content is.
fn hint(file: &[u8]) -> usize
{
    let most = file.len().min(1 << 22) * 1032;
    match file.split_last_chunk::<4>() {
        Some((_, size)) => (u32::from_le_bytes(*size) as usize).min(most) + 1,
        None => 1,
    }
}

/// What goes in comes out.
pub fn round_trip(text: &[u8], level: u8) -> Option<Vec<u8>>
{
    decompress(&compress(Format::Gzip, text, level))
}
