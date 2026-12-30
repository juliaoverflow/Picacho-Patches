//! Limits on what reading a file may take.
//!
//! A file says how its blocks and pages are linked, and can link one block
//! any number of times: a few kilobytes then read as gigabytes. Reading
//! past these limits fails, as reading a damaged file does.
//!
//! The limits are process-wide, so that an application can set them once
//! for every file it opens.

use std::{
    io,
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
};

/// The default for [`max_tree_bytes`]: 512 MiB.
pub const DEFAULT_MAX_TREE_BYTES: u64 = 512 << 20;
/// The default for [`max_object_bytes`]: 1 GiB.
pub const DEFAULT_MAX_OBJECT_BYTES: u64 = 1 << 30;
/// The default for [`max_table_rows`]: 4 million.
pub const DEFAULT_MAX_TABLE_ROWS: usize = 4_000_000;

static MAX_TREE_BYTES: AtomicU64 = AtomicU64::new(DEFAULT_MAX_TREE_BYTES);
static MAX_OBJECT_BYTES: AtomicU64 = AtomicU64::new(DEFAULT_MAX_OBJECT_BYTES);
static MAX_TABLE_ROWS: AtomicUsize = AtomicUsize::new(DEFAULT_MAX_TABLE_ROWS);

/// The most bytes one data tree may hold: an attachment, a large property,
/// the blocks of a heap or of a table's rows. A block listed again counts
/// again.
pub fn max_tree_bytes() -> u64 {
    MAX_TREE_BYTES.load(Ordering::Relaxed)
}

/// Sets [`max_tree_bytes`].
pub fn set_max_tree_bytes(bytes: u64) {
    MAX_TREE_BYTES.store(bytes, Ordering::Relaxed);
}

/// The most bytes the values read for one object (a store, folder, message,
/// attachment or table) may take together: each property may name the same
/// data again.
pub fn max_object_bytes() -> u64 {
    MAX_OBJECT_BYTES.load(Ordering::Relaxed)
}

/// Sets [`max_object_bytes`].
pub fn set_max_object_bytes(bytes: u64) {
    MAX_OBJECT_BYTES.store(bytes, Ordering::Relaxed);
}

/// The most rows a table may have.
pub fn max_table_rows() -> usize {
    MAX_TABLE_ROWS.load(Ordering::Relaxed)
}

/// Sets [`max_table_rows`].
pub fn set_max_table_rows(rows: usize) {
    MAX_TABLE_ROWS.store(rows, Ordering::Relaxed);
}

/// The most members one list of texts or binaries may have: each takes far
/// more memory than the four bytes the file spends on an empty one.
pub const MAX_LIST_VALUES: usize = 1_000_000;

std::thread_local! {
    static BYTES_READ: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The bytes this thread has read from data trees. The limits above are for
/// one tree or object: an application that reads many objects of one file
/// can hold them to a total by the difference.
pub fn bytes_read() -> u64 {
    BYTES_READ.get()
}

pub(crate) fn exceeded(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{what} past its limit"))
}

/// What is left of one data tree's bytes and blocks.
pub(crate) struct Budget {
    bytes: u64,
    blocks: u64,
}

impl Budget {
    pub(crate) fn new() -> Self {
        let bytes = max_tree_bytes();
        // Far more blocks than that many bytes take, filled as they are;
        // blocks of almost nothing must end too.
        Self {
            bytes,
            blocks: bytes / 512 + 4096,
        }
    }

    /// One more block of `bytes`.
    pub(crate) fn take(&mut self, bytes: u64) -> io::Result<()> {
        self.blocks = self
            .blocks
            .checked_sub(1)
            .ok_or_else(|| exceeded("A data tree"))?;
        self.bytes = self
            .bytes
            .checked_sub(bytes)
            .ok_or_else(|| exceeded("A data tree"))?;
        BYTES_READ.set(BYTES_READ.get().saturating_add(bytes));
        Ok(())
    }
}

/// What an object's values have taken so far.
#[derive(Default)]
pub(crate) struct Taken(std::cell::Cell<u64>);

impl Taken {
    pub(crate) fn add(&self, bytes: u64) -> io::Result<()> {
        let taken = self.0.get().saturating_add(bytes);
        self.0.set(taken);
        if taken > max_object_bytes() {
            return Err(exceeded("An object's values"));
        }
        Ok(())
    }

    /// How many bytes are left.
    pub(crate) fn left(&self) -> u64 {
        max_object_bytes().saturating_sub(self.0.get())
    }
}
