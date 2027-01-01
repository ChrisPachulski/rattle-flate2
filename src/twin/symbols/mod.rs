// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// From zstream-rt, commit 4f65d5d5 (Apache-2.0). Changed for rattle_flate2: crate names.
// Copyright 2026 Anthropic PBC
// SPDX-License-Identifier: Apache-2.0
// Changed for zstream

//! The symbols of a deflate block, by tables whose entries are up to two literals or a whole match.
//!
//! It is `examples/zlib/inflate` of Rattle, changed so that it can go on later: it stops before whatever it can't take
//! whole, and its contract holds for any input that begins with this one.

mod fixed;
mod header;
mod symbols;
mod table;
mod tables;

pub use header::header;
pub use symbols::symbols;
pub use tables::Tables;
