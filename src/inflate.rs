//! Decompresses deflate and zlib. Like zlib, it gives all the output that the input so far determines,
//! takes no byte that it doesn't need, and refuses the same streams at the same byte.

use crate::adler32::Adler;
use crate::bits::{CODE_LENGTH_ORDER, WINDOW, fixed_literal_lengths, word};
use crate::crc32::Crc;
use crate::huffman::{
    Alphabet, BASE, END_OF_BLOCK, INVALID, LINK, NOT_LITERAL, PAIR, code_bits, make_table, pair_literals, total_bits, value,
};

const LITERAL_ROOT: usize = 11;
const DISTANCE_ROOT: usize = 9;
const CODE_LENGTH_ROOT: usize = 7;

/// The most entries that any code of 288 symbols, or of 32, has in its tables.
const LITERAL_ENTRIES: usize = 2400;
const DISTANCE_ENTRIES: usize = 640;

/// The most that one run writes.
pub const CHUNK: usize = 32 * 1024;
/// Output stays here, so that matches find it, and moves to the front when the end is near.
const BUFFER: usize = WINDOW + 3 * CHUNK;

/// How much output room and input the fast loop needs for one turn.
const FAST_OUTPUT: usize = 6 + 258 + 16;
const FAST_INPUT: usize = 16;

const INVALID_LITERAL: &str = "invalid literal/length code";
const INVALID_DISTANCE: &str = "invalid distance code";
const TOO_FAR: &str = "invalid distance too far back";

/// What is around the deflate stream.
#[derive(Clone, Debug)]
pub enum Wrapper {
    Raw,
    /// The header and the checksum are read here.
    Zlib(Adler),
    /// The checksum is only computed. The caller reads what is around the stream.
    Gzip(Crc),
}

impl Wrapper {
    pub fn zlib() -> Wrapper {
        Wrapper::Zlib(Adler::default())
    }

    pub fn gzip() -> Wrapper {
        Wrapper::Gzip(Crc::default())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    ZlibHeader,
    DictionaryId,
    Dictionary,
    BlockHeader,
    StoredLength,
    Stored,
    TableSizes,
    CodeLengthLengths,
    CodeLengths,
    Symbol,
    Literal,
    LengthExtra,
    Distance,
    DistanceExtra,
    Match,
    Check,
    Done,
    Bad(&'static str),
}

/// Why a run ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    /// It needs more input or more room.
    More,
    /// The stream is over.
    End,
    /// The stream is not valid. The reason is zlib's.
    Corrupt(&'static str),
}

pub struct Inflate {
    wrapper: Wrapper,
    mode: Mode,
    last_block: bool,
    /// Input bits that no symbol has used, the next one lowest.
    hold: u64,
    bits: u32,
    /// A stored block's or a match's length that is left, or a literal.
    length: usize,
    distance: usize,
    extra: u32,
    literal_count: usize,
    distance_count: usize,
    code_length_count: usize,
    have: usize,
    lengths: [u8; 320],
    literals: [u32; LITERAL_ENTRIES],
    distances: [u32; DISTANCE_ENTRIES],
    buffer: Vec<u8>,
    /// The last run's output is between these, and what was before it is in front.
    start: usize,
    end: usize,
    /// The output before this is in the checksum, which waits to do more at once.
    checked: usize,
}

/// One run's input, and the end of its room in the buffer.
struct Run<'a> {
    input: &'a [u8],
    read: usize,
    limit: usize,
}

impl Inflate {
    pub fn new(wrapper: Wrapper) -> Inflate {
        Inflate {
            mode: if let Wrapper::Zlib(_) = &wrapper { Mode::ZlibHeader } else { Mode::BlockHeader },
            wrapper,
            last_block: false,
            hold: 0,
            bits: 0,
            length: 0,
            distance: 0,
            extra: 0,
            literal_count: 0,
            distance_count: 0,
            code_length_count: 0,
            have: 0,
            lengths: [0; 320],
            literals: [0; LITERAL_ENTRIES],
            distances: [0; DISTANCE_ENTRIES],
            buffer: vec![0; BUFFER],
            start: 0,
            end: 0,
            checked: 0,
        }
    }

    /// Starts over with another gzip member.
    pub fn restart_gzip(&mut self) {
        self.wrapper = Wrapper::gzip();
        self.mode = Mode::BlockHeader;
        self.last_block = false;
        self.hold = 0;
        self.bits = 0;
        self.start = 0;
        self.end = 0;
        self.checked = 0;
    }

    /// Whether a gzip member's last eight bytes are right, once the stream is over.
    pub fn is_trailer(&self, bytes: &[u8]) -> bool {
        match &self.wrapper {
            Wrapper::Gzip(crc) => crc.trailer()[..] == *bytes,
            _ => false,
        }
    }

    /// What the last run wrote.
    pub fn output(&self) -> &[u8] {
        &self.buffer[self.start..self.end]
    }

    /// Forgets the last run's output, except as what matches copy.
    pub fn clear_output(&mut self) {
        self.start = self.end;
    }

    /// Decompresses as much as it can, up to room or CHUNK bytes. The result has the number of bytes
    /// read. The output is there until the next run.
    pub fn run(&mut self, input: &[u8], room: usize) -> (usize, Outcome) {
        self.start = self.end;
        if let Mode::Bad(_) = self.mode {
            return (0, Outcome::Corrupt("repeated call with bad state"));
        }
        let room = room.min(CHUNK);
        if self.end + room > BUFFER {
            self.check();
            self.buffer.copy_within(self.end - WINDOW..self.end, 0);
            self.start = WINDOW;
            self.end = WINDOW;
            self.checked = WINDOW;
        }
        let mut run = Run { input, read: 0, limit: self.end + room };
        self.decode(&mut run);
        let outcome = match self.mode {
            Mode::Done => {
                self.check();
                Outcome::End
            }
            Mode::Dictionary => Outcome::Corrupt("requires a dictionary"),
            Mode::Bad(reason) => Outcome::Corrupt(reason),
            _ => Outcome::More,
        };
        (run.read, outcome)
    }

    /// Adds the output so far to the checksum.
    fn check(&mut self) {
        let bytes = &self.buffer[self.checked..self.end];
        match &mut self.wrapper {
            Wrapper::Raw => {}
            Wrapper::Zlib(adler) => adler.update(bytes),
            Wrapper::Gzip(crc) => crc.update(bytes),
        }
        self.checked = self.end;
    }

    /// Reads one byte, or returns false if the input is over.
    fn pull(&mut self, run: &mut Run<'_>) -> bool {
        if run.read == run.input.len() {
            return false;
        }
        self.hold |= (run.input[run.read] as u64) << self.bits;
        run.read += 1;
        self.bits += 8;
        true
    }

    /// Reads bytes until there are this many bits, up to 32. False means that the input is over.
    fn need(&mut self, run: &mut Run<'_>, bits: u32) -> bool {
        while self.bits < bits {
            if !self.pull(run) {
                return false;
            }
        }
        true
    }

    fn take(&mut self, bits: u32) -> usize {
        let value = self.hold & ((1 << bits) - 1);
        self.hold >>= bits;
        self.bits -= bits;
        value as usize
    }

    /// Decodes one code word without dropping it. The result has the entry and the word's length, or
    /// is None if the input ends inside of it.
    fn peek(&mut self, run: &mut Run<'_>, distances: bool, root: usize) -> Option<(u32, u32)> {
        loop {
            let table = if distances { self.distances.as_slice() } else { self.literals.as_slice() };
            let mut entry = table[self.hold as usize & ((1 << root) - 1)];
            let mut len = code_bits(entry);
            if entry & LINK != 0 {
                let index = (self.hold >> root) as usize & ((1 << len) - 1);
                entry = table[value(entry) + index];
                len = root as u32 + code_bits(entry);
            }
            // Bits that aren't there yet count as 0, but then the word is longer than what is there.
            if len <= self.bits {
                return Some((entry, len));
            }
            if !self.pull(run) {
                return None;
            }
        }
    }

    /// Goes on until the stream ends, is bad, or needs more input or room.
    fn decode(&mut self, run: &mut Run<'_>) {
        loop {
            match self.mode {
                Mode::ZlibHeader => {
                    if !self.need(run, 16) {
                        return;
                    }
                    let (method, window, flags) = (self.take(4), self.take(4), self.take(8));
                    self.mode = if ((window << 4 | method) << 8 | flags) % 31 != 0 {
                        Mode::Bad("incorrect header check")
                    } else if method != 8 {
                        Mode::Bad("unknown compression method")
                    } else if window > 7 {
                        Mode::Bad("invalid window size")
                    } else if flags & 0x20 != 0 {
                        Mode::DictionaryId
                    } else {
                        Mode::BlockHeader
                    };
                }
                Mode::DictionaryId => {
                    if !self.need(run, 32) {
                        return;
                    }
                    self.take(32);
                    self.mode = Mode::Dictionary;
                }
                Mode::BlockHeader => {
                    if self.last_block {
                        let partial = self.bits % 8;
                        self.take(partial);
                        self.mode = if let Wrapper::Zlib(_) = &self.wrapper { Mode::Check } else { Mode::Done };
                        continue;
                    }
                    if !self.need(run, 3) {
                        return;
                    }
                    self.last_block = self.take(1) == 1;
                    self.mode = match self.take(2) {
                        0 => Mode::StoredLength,
                        1 => {
                            make_table(Alphabet::Literals, &fixed_literal_lengths(), LITERAL_ROOT, &mut self.literals);
                            pair_literals(LITERAL_ROOT, &mut self.literals);
                            make_table(Alphabet::Distances, &[5; 32], DISTANCE_ROOT, &mut self.distances);
                            Mode::Symbol
                        }
                        2 => Mode::TableSizes,
                        _ => Mode::Bad("invalid block type"),
                    };
                }
                Mode::StoredLength => {
                    // Entered again after a pause, bits are a multiple of eight already.
                    let partial = self.bits % 8;
                    self.take(partial);
                    if !self.need(run, 32) {
                        return;
                    }
                    let (length, inverted) = (self.take(16), self.take(16));
                    self.length = length;
                    self.mode = if length == inverted ^ 0xFFFF {
                        Mode::Stored
                    } else {
                        Mode::Bad("invalid stored block lengths")
                    };
                }
                Mode::Stored => {
                    while self.length > 0 {
                        let count = self.length.min(run.input.len() - run.read).min(run.limit - self.end);
                        if count == 0 {
                            return;
                        }
                        self.buffer[self.end..self.end + count]
                            .copy_from_slice(&run.input[run.read..run.read + count]);
                        run.read += count;
                        self.end += count;
                        self.length -= count;
                    }
                    self.mode = Mode::BlockHeader;
                }
                Mode::TableSizes => {
                    if !self.need(run, 14) {
                        return;
                    }
                    self.literal_count = self.take(5) + 257;
                    self.distance_count = self.take(5) + 1;
                    self.code_length_count = self.take(4) + 4;
                    self.have = 0;
                    self.lengths = [0; 320];
                    let too_many = self.literal_count > 286 || self.distance_count > 30;
                    self.mode = if too_many {
                        Mode::Bad("too many length or distance symbols")
                    } else {
                        Mode::CodeLengthLengths
                    };
                }
                Mode::CodeLengthLengths => {
                    while self.have < self.code_length_count {
                        if !self.need(run, 3) {
                            return;
                        }
                        self.lengths[CODE_LENGTH_ORDER[self.have] as usize] = self.take(3) as u8;
                        self.have += 1;
                    }
                    self.have = 0;
                    let lengths = &self.lengths[..19];
                    let good = make_table(Alphabet::CodeLengths, lengths, CODE_LENGTH_ROOT, &mut self.literals);
                    self.mode = if good { Mode::CodeLengths } else { Mode::Bad("invalid code lengths set") };
                }
                Mode::CodeLengths => {
                    if !self.read_code_lengths(run) {
                        return;
                    }
                }
                Mode::Symbol => {
                    self.decode_fast(run);
                    if self.mode != Mode::Symbol {
                        continue;
                    }
                    let (entry, len) = match self.peek(run, false, LITERAL_ROOT) {
                        Some(found) => found,
                        None => return,
                    };
                    self.take(len);
                    self.length = value(entry);
                    self.mode = if entry & BASE != 0 {
                        self.extra = total_bits(entry) - code_bits(entry);
                        Mode::LengthExtra
                    } else if entry & END_OF_BLOCK != 0 {
                        Mode::BlockHeader
                    } else if entry & INVALID != 0 {
                        Mode::Bad(INVALID_LITERAL)
                    } else {
                        Mode::Literal
                    };
                }
                Mode::Literal => {
                    if self.end == run.limit {
                        return;
                    }
                    // A pair's first byte is the low one, and only that one is dropped from the input.
                    self.buffer[self.end] = self.length as u8;
                    self.end += 1;
                    self.mode = Mode::Symbol;
                }
                Mode::LengthExtra => {
                    if !self.need(run, self.extra) {
                        return;
                    }
                    self.length += self.take(self.extra);
                    self.mode = Mode::Distance;
                }
                Mode::Distance => {
                    let (entry, len) = match self.peek(run, true, DISTANCE_ROOT) {
                        Some(found) => found,
                        None => return,
                    };
                    self.take(len);
                    self.distance = value(entry);
                    self.extra = total_bits(entry) - code_bits(entry);
                    self.mode = if entry & INVALID != 0 { Mode::Bad(INVALID_DISTANCE) } else { Mode::DistanceExtra };
                }
                Mode::DistanceExtra => {
                    if !self.need(run, self.extra) {
                        return;
                    }
                    self.distance += self.take(self.extra);
                    self.mode = Mode::Match;
                }
                Mode::Match => {
                    if self.end == run.limit {
                        return;
                    }
                    // All output is in the buffer, or at least as much as a distance reaches.
                    if self.distance > self.end {
                        self.mode = Mode::Bad(TOO_FAR);
                        continue;
                    }
                    let count = self.length.min(run.limit - self.end);
                    for i in self.end..self.end + count {
                        self.buffer[i] = self.buffer[i - self.distance];
                    }
                    self.end += count;
                    self.length -= count;
                    if self.length == 0 {
                        self.mode = Mode::Symbol;
                    }
                }
                Mode::Check => {
                    if !self.need(run, 32) {
                        return;
                    }
                    self.check();
                    let given = (self.take(32) as u32).swap_bytes();
                    let good = match &self.wrapper {
                        Wrapper::Zlib(adler) => adler.sum() == given,
                        _ => true,
                    };
                    self.mode = if good { Mode::Done } else { Mode::Bad("incorrect data check") };
                }
                Mode::Dictionary | Mode::Done | Mode::Bad(_) => return,
            }
        }
    }

    /// Reads the lengths of a block's two codes and makes their tables. False means that it needs
    /// more input.
    fn read_code_lengths(&mut self, run: &mut Run<'_>) -> bool {
        let total = self.literal_count + self.distance_count;
        while self.have < total {
            let (entry, len) = match self.peek(run, false, CODE_LENGTH_ROOT) {
                Some(found) => found,
                None => return false,
            };
            let symbol = value(entry) as u8;
            if symbol < 16 {
                self.take(len);
                self.lengths[self.have] = symbol;
                self.have += 1;
                continue;
            }
            let (extra, least) = match symbol {
                16 => (2, 3),
                17 => (3, 3),
                _ => (7, 11),
            };
            if !self.need(run, len + extra) {
                return false;
            }
            self.take(len);
            let repeats = least + self.take(extra);
            if (symbol == 16 && self.have == 0) || self.have + repeats > total {
                self.mode = Mode::Bad("invalid bit length repeat");
                return true;
            }
            let length = if symbol == 16 { self.lengths[self.have - 1] } else { 0 };
            self.lengths[self.have..self.have + repeats].fill(length);
            self.have += repeats;
        }
        let (literals, distances) = self.lengths[..total].split_at(self.literal_count);
        self.mode = if literals[256] == 0 {
            Mode::Bad("invalid code -- missing end-of-block")
        } else if !make_table(Alphabet::Literals, literals, LITERAL_ROOT, &mut self.literals) {
            Mode::Bad("invalid literal/lengths set")
        } else if !make_table(Alphabet::Distances, distances, DISTANCE_ROOT, &mut self.distances) {
            Mode::Bad("invalid distances set")
        } else {
            pair_literals(LITERAL_ROOT, &mut self.literals);
            Mode::Symbol
        };
        true
    }

    /// Decodes whole symbols while there is plenty of input and room, then leaves the rest to decode.
    fn decode_fast(&mut self, run: &mut Run<'_>) {
        let input = run.input;
        if input.len() < run.read + FAST_INPUT || run.limit < self.end + FAST_OUTPUT {
            return;
        }
        let last_read = input.len() - FAST_INPUT;
        let last_end = run.limit - FAST_OUTPUT;
        let (mut hold, mut bits) = (self.hold, self.bits);
        let (mut read, mut end) = (run.read, self.end);
        let (literals, distances) = (&self.literals, &self.distances);
        let output = self.buffer.as_mut_slice();
        while read <= last_read && end <= last_end {
            // Now there are at least 56 bits. Those above are right too, and are read again.
            hold |= word(input, read) << (bits & 63);
            read += ((63 - bits) >> 3) as usize;
            bits |= 56;

            // Three entries of one or two literals take at most 33 bits, and leave 23 for a length.
            let mut entry = literals[hold as usize & ((1 << LITERAL_ROOT) - 1)];
            if entry & NOT_LITERAL == 0 {
                end += put_literals(output, end, entry);
                hold >>= total_bits(entry);
                bits -= total_bits(entry);
                entry = literals[hold as usize & ((1 << LITERAL_ROOT) - 1)];
                if entry & NOT_LITERAL == 0 {
                    end += put_literals(output, end, entry);
                    hold >>= total_bits(entry);
                    bits -= total_bits(entry);
                    entry = literals[hold as usize & ((1 << LITERAL_ROOT) - 1)];
                    if entry & NOT_LITERAL == 0 {
                        end += put_literals(output, end, entry);
                        hold >>= total_bits(entry);
                        bits -= total_bits(entry);
                        continue;
                    }
                }
            }
            if entry & LINK != 0 {
                hold >>= LITERAL_ROOT;
                bits -= LITERAL_ROOT as u32;
                entry = literals[value(entry) + (hold as usize & ((1 << code_bits(entry)) - 1))];
            }
            let before = hold;
            hold >>= total_bits(entry);
            bits -= total_bits(entry);
            if entry & BASE == 0 {
                if entry & NOT_LITERAL == 0 {
                    output[end] = (entry >> 16) as u8;
                    end += 1;
                    continue;
                }
                self.mode = if entry & END_OF_BLOCK != 0 { Mode::BlockHeader } else { Mode::Bad(INVALID_LITERAL) };
                break;
            }
            let length = value(entry) + extra_value(before, entry);

            // A distance takes at most 28 bits.
            hold |= word(input, read) << (bits & 63);
            read += ((63 - bits) >> 3) as usize;
            bits |= 56;
            let mut entry = distances[hold as usize & ((1 << DISTANCE_ROOT) - 1)];
            if entry & LINK != 0 {
                hold >>= DISTANCE_ROOT;
                bits -= DISTANCE_ROOT as u32;
                entry = distances[value(entry) + (hold as usize & ((1 << code_bits(entry)) - 1))];
            }
            let before = hold;
            hold >>= total_bits(entry);
            bits -= total_bits(entry);
            if entry & BASE == 0 {
                self.mode = Mode::Bad(INVALID_DISTANCE);
                break;
            }
            let distance = value(entry) + extra_value(before, entry);
            if distance > end {
                self.mode = Mode::Bad(TOO_FAR);
                break;
            }
            copy_match(output, end, distance, length);
            end += length;
        }
        // Whole bytes that weren't needed go back, if they are from this run.
        let unused = ((bits / 8) as usize).min(read - run.read);
        bits -= unused as u32 * 8;
        self.hold = hold & ((1 << bits) - 1);
        self.bits = bits;
        run.read = read - unused;
        self.end = end;
    }
}

/// Writes an entry's one or two literals, and returns how many they are.
fn put_literals(output: &mut [u8], at: usize, entry: u32) -> usize {
    output[at..at + 2].copy_from_slice(&((entry >> 16) as u16).to_le_bytes());
    1 + (entry / PAIR & 1) as usize
}

/// The extra bits of an entry's symbol, which come after its code word.
fn extra_value(hold: u64, entry: u32) -> usize {
    ((hold & ((1 << total_bits(entry)) - 1)) >> code_bits(entry)) as usize
}

/// Copies bytes from a distance back, which may be less than their number. Up to fifteen bytes too
/// many are written, which are then overwritten.
fn copy_match(output: &mut [u8], to: usize, distance: usize, length: usize) {
    let from = to - distance;
    if distance >= 16 {
        let mut copied = 0;
        while copied < length {
            let mut sixteen = [0u8; 16];
            sixteen.copy_from_slice(&output[from + copied..from + copied + 16]);
            output[to + copied..to + copied + 16].copy_from_slice(&sixteen);
            copied += 16;
        }
    } else if distance >= 8 {
        let mut copied = 0;
        while copied < length {
            let eight = word(output, from + copied).to_le_bytes();
            output[to + copied..to + copied + 8].copy_from_slice(&eight);
            copied += 8;
        }
    } else if distance == 1 {
        let byte = output[from];
        output[to..to + length].fill(byte);
    } else {
        for i in to..to + length {
            output[i] = output[i - distance];
        }
    }
}
