// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// From zstream-rt, commit 4f65d5d5 (Apache-2.0). Changed for rattle_flate2: crate names, Fault.
//! A deflate decoder (RFC 1951) that can stop anywhere and go on later.
//!
//! In contracts an `Inflate` is a function: it maps the bytes that are still to come to the output that is
//! still to come and the bytes after the stream. A new one is the reference decoder, `inflate` of
//! `Rattle.format.specs.Deflate`.

mod bits;
mod decode;
mod stream;

pub use decode::Fault;
pub use stream::{Inflate, Progress, Status};
