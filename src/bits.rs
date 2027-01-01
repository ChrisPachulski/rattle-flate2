//! What both directions of deflate share.

/// The most that a match reaches back.
pub const WINDOW: usize = 32768;

/// The order in which a block gives the lengths of the code for code lengths.
pub const CODE_LENGTH_ORDER: [u8; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// The lengths of the fixed literal and length code.
pub fn fixed_literal_lengths() -> [u8; 288] {
    let mut lengths = [8u8; 288];
    lengths[144..256].fill(9);
    lengths[256..280].fill(7);
    lengths
}

/// Eight bytes, the first one lowest.
pub fn word(bytes: &[u8], at: usize) -> u64 {
    match bytes[at..at + 8].try_into() {
        Ok(eight) => u64::from_le_bytes(eight),
        Err(_) => 0,
    }
}

pub fn reverse(code: u32, len: u32) -> u32 {
    code.reverse_bits() >> (32 - len)
}
