// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// From zstream-rt, commit 4f65d5d5 (Apache-2.0). Changed for rattle_flate2: crate names.
//! A DEFLATE encoder (RFC 1951) that takes its input and gives its output in parts.

mod fast;
mod links;
mod part;
mod planned;
mod prices;
mod stream;

pub use stream::{Ask, Deflate, Progress, Status};
