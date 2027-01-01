// Made by twin/make.py from a proved .rt file, which is the one to edit. Nothing is proved of this copy.
// Copyright 2026 Anthropic PBC
// SPDX-License-Identifier: Apache-2.0

//! Where a writer puts its bytes.

/// Bytes at the start of the caller's slice. Those that don't fit wait in `over`, since a writer may take them back.
pub struct Target<'a> {
    room: &'a mut [u8],
    used: usize,
    over: Vec<u8>,
}

impl<'a> Target<'a> {
    pub fn new(room: &'a mut [u8]) -> Target<'a>
    {
        Target {
            room,
            used: 0,
            over: Vec::new(),
        }
    }

    pub fn len(&self) -> usize
    {
        self.used + self.over.len()
    }

    pub fn extend(&mut self, bytes: &[u8])
    {
        let (fits, more) = bytes.split_at(bytes.len().min(self.room.len() - self.used));
        crate::twin::bytes::put(self.room, self.used, fits);
        self.used += fits.len();
        self.over.extend_from_slice(more);
    }

    pub fn truncate(&mut self, len: usize)
    {
        self.over.truncate(len.saturating_sub(self.used));
        self.used = self.used.min(len);
    }

    /// Gives the count of bytes, which may be more than fit.
    pub fn finish(self) -> usize
    {
        let Target {
            room: _,
            used,
            over,
        } = self;
        used + over.len()
    }
}
