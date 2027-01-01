//! The codec's decoders and encoders behind one interface each.
//!
//! Rattle builds the proved crates in codec/, and other compilers the same code without its contracts.

#[cfg(not(feature = "rattle"))]
use crate::twin::{adler32 as flate2_adler32, crc32 as flate2_crc32, zdeflate as flate2_zdeflate, zencode as flate2_zencode};
#[cfg(not(feature = "rattle"))]
use crate::twin::zinflate as flate2_zinflate;

use crate::Compression;
use flate2_adler32::Adler32;
use flate2_crc32::Crc32;
use flate2_zdeflate::Deflate;
pub use flate2_zdeflate::Ask;
use flate2_zdeflate::Status as Flow;
use flate2_zencode::Format;
use flate2_zinflate::{Fault, Inflate, Status};

/// Why a run ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    /// It needs more input or more room.
    More,
    /// The stream is over.
    End,
    /// The stream is not valid. The reason is zlib's, as far as it is known.
    Corrupt(&'static str),
}

/// What is around the deflate stream.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wrapper {
    Raw,
    /// The header and the checksum are read here.
    Zlib,
    /// The checksum is only computed. The caller reads what is around the stream.
    Gzip,
}

enum Check {
    None,
    Adler(Adler32),
    /// The sum, and the length modulo 2^32.
    Crc(Crc32, u32),
}

impl Check {
    fn new(wrapper: Wrapper) -> Check {
        match wrapper {
            Wrapper::Raw => Check::None,
            Wrapper::Zlib => Check::Adler(Adler32::new()),
            Wrapper::Gzip => Check::Crc(Crc32::new(), 0),
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        match self {
            Check::None => {}
            Check::Adler(adler) => adler.update(bytes),
            Check::Crc(crc, amount) => {
                crc.update(bytes);
                *amount = amount.wrapping_add(bytes.len() as u32);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Mode {
    /// So many bytes of a zlib header, or of the dictionary's name after it, are in `few`.
    Header(usize),
    Dictionary(usize),
    Body,
    /// So many bytes of a zlib trailer are in `few`.
    Trailer(usize),
    Done,
    /// It needs a dictionary, which nobody can give it.
    Waits,
    /// A match reaches too far back, which the next run says.
    Far,
    /// It is not valid, for this reason. All later runs say so too.
    Bad(&'static str),
}

const TOO_FAR: &str = "invalid distance too far back";

/// Why the codec refused a stream, in zlib's words.
fn reason(inflate: &Inflate) -> &'static str {
    match inflate.fault() {
        Fault::Block => "invalid block type",
        Fault::Stored => "invalid stored block lengths",
        Fault::Counts => "too many length or distance symbols",
        // zlib takes a code without symbols, and then misses the end of the block in what it reads with that.
        Fault::First(count) if inflate.first_lengths().iter().take(count).all(|length| *length == 0) => NO_END,
        Fault::First(_) => "invalid code lengths set",
        Fault::Run => "invalid bit length repeat",
        Fault::Codes(literals) => {
            let lengths = inflate.code_lengths();
            if lengths.get(256).is_none_or(|length| *length == 0) {
                NO_END
            } else if !is_code(lengths.get(..literals).unwrap_or(&[])) {
                "invalid literal/lengths set"
            } else {
                "invalid distances set"
            }
        }
        Fault::Symbol => "invalid literal/length code",
        Fault::Distance => "invalid distance code",
        Fault::Far | Fault::Nothing => TOO_FAR,
    }
}

const NO_END: &str = "invalid code -- missing end-of-block";

/// Whether zlib makes a code of these lengths: one that is complete, or has only one symbol, of one bit.
fn is_code(lengths: &[u8]) -> bool {
    let (mut filled, mut longest) = (0u32, 0);
    for length in lengths {
        if *length > 0 {
            filled += 1 << (15 - (*length).min(15));
            longest = longest.max(*length);
        }
    }
    filled == 1 << 15 || filled < 1 << 15 && longest <= 1
}

/// What a zlib header says, or why it is refused.
fn judge(first: u8, second: u8) -> Result<Mode, &'static str> {
    if !(first as u32 * 256 + second as u32).is_multiple_of(31) {
        Err("incorrect header check")
    } else if first % 16 != 8 {
        Err("unknown compression method")
    } else if first / 16 > 7 {
        Err("invalid window size")
    } else if second & 0x20 != 0 {
        Ok(Mode::Dictionary(0))
    } else {
        Ok(Mode::Body)
    }
}

pub struct Decoder {
    inflate: Box<Inflate>,
    wrapper: Wrapper,
    check: Check,
    mode: Mode,
    few: [u8; 4],
    /// Whether there may be output that no room was left for.
    holds: bool,
    pub total_in: u64,
    pub total_out: u64,
}

impl Decoder {
    pub fn new(wrapper: Wrapper) -> Decoder {
        let mut decoder = Decoder {
            inflate: Box::new(Inflate::new()),
            wrapper,
            check: Check::None,
            mode: Mode::Body,
            few: [0; 4],
            holds: false,
            total_in: 0,
            total_out: 0,
        };
        decoder.begin(wrapper);
        decoder
    }

    fn begin(&mut self, wrapper: Wrapper) {
        self.wrapper = wrapper;
        self.check = Check::new(wrapper);
        self.mode = if wrapper == Wrapper::Zlib { Mode::Header(0) } else { Mode::Body };
        self.holds = false;
        self.total_in = 0;
        self.total_out = 0;
    }

    /// Starts over with another stream, in the same memory.
    pub fn reset(&mut self, wrapper: Wrapper) {
        self.inflate.reset();
        self.begin(wrapper);
    }

    /// Whether output may be waiting that needs no more input.
    pub fn holds(&self) -> bool {
        self.holds
    }

    /// The checksum of the dictionary that a zlib stream waits for.
    pub fn dictionary(&self) -> Option<u32> {
        match self.mode {
            Mode::Waits => Some(u32::from_be_bytes(self.few)),
            _ => None,
        }
    }

    /// Whether a gzip member's last eight bytes are right, once the stream is over.
    pub fn is_trailer(&mut self, bytes: &[u8]) -> bool {
        match &mut self.check {
            Check::Crc(crc, amount) => bytes.len() == 8 && bytes[..4] == crc.value().to_le_bytes() && bytes[4..] == amount.to_le_bytes(),
            _ => false,
        }
    }

    /// Decompresses as much as it can. The result has the numbers of bytes read and written.
    pub fn run(&mut self, input: &[u8], out: &mut [u8]) -> (usize, usize, Outcome) {
        if let Mode::Bad(reason) = self.mode {
            return (0, 0, Outcome::Corrupt(reason));
        }
        let (mut read, mut wrote) = (0, 0);
        let outcome = loop {
            match self.mode {
                Mode::Body => {
                    let part = self.inflate.feed(&input[read..], out);
                    self.check.update(&out[..part.wrote]);
                    read += part.read;
                    wrote = part.wrote;
                    self.holds = part.status == Status::NeedOutput;
                    match part.status {
                        Status::NeedInput | Status::NeedOutput => break Outcome::More,
                        // zlib looks at a match's distance only once there is room for the match.
                        Status::Invalid if self.inflate.fault() == Fault::Far && wrote == out.len() => {
                            self.mode = Mode::Far;
                            self.holds = true;
                            break Outcome::More;
                        }
                        Status::Invalid => {
                            let reason = reason(&self.inflate);
                            self.mode = Mode::Bad(reason);
                            break Outcome::Corrupt(reason);
                        }
                        Status::Done => self.mode = if self.wrapper == Wrapper::Zlib { Mode::Trailer(0) } else { Mode::Done },
                    }
                }
                Mode::Done => break Outcome::End,
                Mode::Waits => break Outcome::Corrupt("requires a dictionary"),
                Mode::Far if out.is_empty() => break Outcome::More,
                Mode::Far => {
                    self.mode = Mode::Bad(TOO_FAR);
                    self.holds = false;
                    break Outcome::Corrupt(TOO_FAR);
                }
                Mode::Bad(reason) => break Outcome::Corrupt(reason),
                Mode::Header(_) | Mode::Dictionary(_) | Mode::Trailer(_) => {
                    if read == input.len() {
                        break Outcome::More;
                    }
                    let byte = input[read];
                    read += 1;
                    if let Err(reason) = self.byte(byte) {
                        self.mode = Mode::Bad(reason);
                        break Outcome::Corrupt(reason);
                    }
                }
            }
        };
        self.total_in += read as u64;
        self.total_out += wrote as u64;
        (read, wrote, outcome)
    }

    /// Takes a byte of what is around a zlib stream's body.
    fn byte(&mut self, byte: u8) -> Result<(), &'static str> {
        match self.mode {
            Mode::Header(at) => {
                self.few[at] = byte;
                self.mode = if at == 0 { Mode::Header(1) } else { judge(self.few[0], byte)? };
            }
            Mode::Dictionary(at) => {
                self.few[at] = byte;
                self.mode = if at < 3 { Mode::Dictionary(at + 1) } else { Mode::Waits };
            }
            Mode::Trailer(at) => {
                self.few[at] = byte;
                self.mode = if at < 3 {
                    Mode::Trailer(at + 1)
                } else {
                    match &mut self.check {
                        Check::Adler(adler) if adler.value().to_be_bytes() != self.few => return Err("incorrect data check"),
                        _ => Mode::Done,
                    }
                };
            }
            _ => {}
        }
        Ok(())
    }
}

/// The fields of a gzip header that a caller can choose.
#[derive(Clone, Copy)]
pub struct Title<'a> {
    pub extra: Option<&'a [u8]>,
    pub name: Option<&'a [u8]>,
    pub comment: Option<&'a [u8]>,
    pub time: u32,
    /// XFL, which says how hard the encoder tried.
    pub hint: u8,
    pub system: u8,
}

enum Body {
    Raw(Deflate),
    Wrapped(flate2_zencode::Encoder),
}

pub struct Encoder {
    body: Box<Body>,
    /// Whether there may be output that no room was left for.
    holds: bool,
    pub total_in: u64,
    pub total_out: u64,
}

fn number(level: Compression) -> u8 {
    level.level().min(10) as u8
}

impl Encoder {
    pub fn raw(level: Compression) -> Encoder {
        Encoder::around(Body::Raw(Deflate::new(number(level))))
    }

    pub fn zlib(level: Compression) -> Encoder {
        Encoder::around(Body::Wrapped(flate2_zencode::Encoder::new(Format::Zlib, number(level))))
    }

    /// Panics if the name or the comment has a zero byte, or the extra field more than 65535 bytes.
    pub fn gzip(level: Compression, title: Title<'_>) -> Encoder {
        let mut body = flate2_zencode::Encoder::new(Format::Gzip, number(level));
        let Title { extra, name, comment, time, hint, system } = title;
        let has = (extra.is_some(), name.is_some(), comment.is_some());
        let (extra, name, comment) = (extra.unwrap_or(&[]), name.unwrap_or(&[]), comment.unwrap_or(&[]));
        if !body.entitle(has, extra, name, comment, time, hint, system) {
            panic!("a field that a gzip header can't hold");
        }
        Encoder::around(Body::Wrapped(body))
    }

    fn around(body: Body) -> Encoder {
        Encoder { body: Box::new(body), holds: false, total_in: 0, total_out: 0 }
    }

    /// Starts over with another stream, in the same memory. A gzip header gets no name, no time and no comment.
    pub fn reset(&mut self) {
        match &mut *self.body {
            Body::Raw(body) => body.reset(),
            Body::Wrapped(body) => body.reset(),
        }
        self.holds = false;
        self.total_in = 0;
        self.total_out = 0;
    }

    /// Whether output may be waiting that needs no more input.
    pub fn holds(&self) -> bool {
        self.holds
    }

    /// Compresses as much as it has input and room for, and then does what is asked. The result has the numbers of bytes
    /// read and written, and whether it is done with that.
    pub fn run(&mut self, input: &[u8], out: &mut [u8], ask: Ask) -> (usize, usize, bool) {
        let part = match &mut *self.body {
            Body::Raw(body) => body.drive(input, out, ask),
            Body::Wrapped(body) => body.drive(input, out, ask),
        };
        self.holds = part.status == Flow::NeedOutput;
        self.total_in += part.read as u64;
        self.total_out += part.wrote as u64;
        (part.read, part.wrote, !self.holds)
    }
}
