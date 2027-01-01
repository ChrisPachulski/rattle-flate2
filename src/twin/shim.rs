//! What the code in codec/ uses of Rattle's library and Rust's doesn't have.

use std::ops::BitXor;

pub trait Zeroable: Copy + Default {}

impl<T: Copy + Default> Zeroable for T {}

pub trait Zeroed<T> {
    fn zeroed(len: usize) -> Self;
    fn extend_zeroed(&mut self, more: usize);
    fn extend_from_bytes(&mut self, bytes: &[T]);
}

impl<T: Zeroable> Zeroed<T> for Vec<T> {
    fn zeroed(len: usize) -> Vec<T> {
        vec![T::default(); len]
    }

    fn extend_zeroed(&mut self, more: usize) {
        if self.is_empty() && self.capacity() == 0 {
            *self = Vec::zeroed(more);
        } else {
            self.resize(self.len() + more, T::default());
        }
    }

    fn extend_from_bytes(&mut self, bytes: &[T]) {
        self.extend_from_slice(bytes);
    }
}

/// The array that starts at a place.
#[inline(always)]
pub fn chunk_at_mut<const N: usize>(s: &mut [u8], at: usize) -> &mut [u8; N] {
    match s[at..].first_chunk_mut() {
        Some(chunk) => chunk,
        None => panic!("no room for a chunk"),
    }
}

/// Bytes that are worked on together.
#[derive(Clone, Copy)]
pub struct Simd<T, const N: usize>([T; N]);

#[allow(non_camel_case_types)]
pub type u8x16 = Simd<u8, 16>;
#[allow(non_camel_case_types)]
pub type u8x32 = Simd<u8, 32>;

impl<const N: usize> Simd<u8, N> {
    #[inline(always)]
    pub fn from_slice(s: &[u8]) -> Simd<u8, N> {
        match s.first_chunk() {
            Some(chunk) => Simd(*chunk),
            None => panic!("too few lanes"),
        }
    }

    #[inline(always)]
    pub fn to_array(self) -> [u8; N] {
        self.0
    }
}

impl<const N: usize> BitXor for Simd<u8, N> {
    type Output = Simd<u8, N>;

    #[inline(always)]
    fn bitxor(self, other: Simd<u8, N>) -> Simd<u8, N> {
        let mut out = self.0;
        for (a, b) in out.iter_mut().zip(other.0) {
            *a ^= b;
        }
        Simd(out)
    }
}

/// Which lanes are equal.
pub struct Mask(u64);

impl Mask {
    #[inline(always)]
    pub fn to_bitmask(self) -> u64 {
        self.0
    }
}

pub trait SimdPartialEq {
    fn simd_eq(self, other: Self) -> Mask;
}

impl SimdPartialEq for Simd<u8, 32> {
    #[inline(always)]
    fn simd_eq(self, other: Simd<u8, 32>) -> Mask {
        let mut mask = 0;
        for (i, (a, b)) in self.0.chunks_exact(8).zip(other.0.chunks_exact(8)).enumerate() {
            let mut lanes = 0u64;
            for k in 0..8 {
                lanes |= ((a[k] == b[k]) as u64) << k;
            }
            mask |= lanes << (8 * i);
        }
        Mask(mask)
    }
}
