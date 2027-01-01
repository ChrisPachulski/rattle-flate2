//! The checksum of a zlib stream.

const MODULUS: u64 = 65521;
/// How many bytes are added up before the sums are reduced, and in how many rows.
const BLOCK: usize = 4096;
const LANES: usize = 16;
const ROWS: usize = BLOCK / LANES;
// The sums of a lane start at 0 in each block, so this is the most that one can be. It is what lets
// `update` add without a test for overflow.
const _: () = assert!(255 * ROWS * (ROWS + 1) / 2 <= u32::MAX as usize);

#[derive(Clone, Debug)]
pub struct Adler {
    a: u64,
    b: u64,
}

impl Default for Adler {
    fn default() -> Adler {
        Adler { a: 1, b: 0 }
    }
}

impl Adler {
    pub fn sum(&self) -> u32 {
        (self.b << 16 | self.a) as u32
    }

    /// a is the sum of all bytes, and b that of all values of a. A byte counts in b as often as there
    /// are bytes from it on. Each lane adds up every sixteenth byte, which a compiler can do at once.
    pub fn update(&mut self, bytes: &[u8]) {
        let mut blocks = bytes.chunks_exact(BLOCK);
        for block in &mut blocks {
            let mut sums = [0u32; LANES];
            let mut sums_of_sums = [0u32; LANES];
            // These two sums cannot wrap around, since a block has at most `ROWS` rows: that is asserted
            // above. Compilers that test each for overflow would add up one lane after the other.
            for row in block.chunks_exact(LANES) {
                for lane in 0..LANES {
                    sums[lane] = sums[lane].wrapping_add(row[lane] as u32);
                    sums_of_sums[lane] = sums_of_sums[lane].wrapping_add(sums[lane]);
                }
            }
            self.b += self.a * BLOCK as u64;
            for lane in 0..LANES {
                self.a += sums[lane] as u64;
                self.b += sums_of_sums[lane] as u64 * LANES as u64;
                self.b -= sums[lane] as u64 * lane as u64;
            }
            self.a %= MODULUS;
            self.b %= MODULUS;
        }
        for byte in blocks.remainder().iter() {
            self.a += *byte as u64;
            self.b += self.a;
        }
        self.a %= MODULUS;
        self.b %= MODULUS;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The definition: two sums, each modulo 65521 after every byte.
    fn reference(bytes: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for byte in bytes {
            a = (a + *byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        b << 16 | a
    }

    #[test]
    fn sums_of_any_length() {
        let mut state = 5u32;
        let mut random = Vec::new();
        for _ in 0..20_000 {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            random.push((state >> 16) as u8);
        }
        // The largest sums that there can be, which must be tried for exactly one block, for several, and
        // for one with every rest: the sums of a lane are added without a test for overflow.
        let highest = vec![255u8; 5 * BLOCK];
        // Every rest of a row, after few rows and after nearly a block of them.
        let mut lengths: Vec<usize> = (0..=100).chain(BLOCK - 100..=BLOCK + 100).collect();
        lengths.extend([2 * BLOCK - 1, 2 * BLOCK, 2 * BLOCK + 1, 4 * BLOCK, 20_000]);
        for i in 0..3000usize {
            lengths.push(random[i] as usize * 64 + random[i + 3000] as usize % 64);
        }
        for bytes in [random.as_slice(), highest.as_slice()] {
            for length in &lengths {
                let bytes = &bytes[..*length];
                let mut whole = Adler::default();
                whole.update(bytes);
                assert_eq!(whole.sum(), reference(bytes), "{} bytes", length);
                // In two parts, the first of which is no whole number of rows.
                let (first, second) = bytes.split_at(*length / 3);
                let mut parts = Adler::default();
                parts.update(first);
                parts.update(second);
                assert_eq!(parts.sum(), whole.sum(), "{} bytes in two parts", length);
            }
        }
    }
}
