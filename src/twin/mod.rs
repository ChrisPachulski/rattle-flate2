//! The code of codec/ for compilers that don't read contracts. twin/make.py writes the folders here.
//!
//! Rattle builds the proved crates in codec/ instead, and never this.

#![allow(unused, clippy::all)]

pub mod adler32;
pub mod blocks;
pub mod bytes;
pub mod common;
pub mod crc32;
pub mod gunzip;
pub mod shim;
pub mod symbols;
pub mod unzlib;
pub mod whole;
pub mod zdeflate;
pub mod zencode;
pub mod zinflate;
