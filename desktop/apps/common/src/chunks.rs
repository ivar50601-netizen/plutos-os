//! Chunked uploads: how anything over the 64 KB bridge cap goes up (a
//! document body).
//!
//! `begin(total, cap)` opens an upload, `put` adds chunks in order, `finish`
//! hands back the whole text. Every limit is checked before bytes are kept,
//! and a refused call discards that upload, so a half-built body is never
//! used: chunks arrive in order, each at most [`MAX_CHUNK_BYTES`], the total at
//! most `cap` ([`DOCUMENT_CAP`] for documents), at most [`MAX_OPEN`] uploads
//! at once, and an upload idle for [`IDLE`] is dropped.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// The most one chunk may carry, in bytes.
pub const MAX_CHUNK_BYTES: usize = 48 * 1024;
/// The most a document body may be, in bytes.
pub const DOCUMENT_CAP: usize = 5 * 1024 * 1024;
/// Uploads open at once.
pub const MAX_OPEN: usize = 4;
/// How long an upload may sit with no chunk before it is dropped.
pub const IDLE: Duration = Duration::from_secs(60);

/// Host-issued, a plain number on the wire (`u32`; no u64 in a call).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UploadId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkError {
    /// `total` is over the cap (or zero); nothing was opened.
    OverCap,
    /// Four uploads are already open.
    TooManyUploads,
    /// No such upload (never opened, finished, refused or expired).
    Unknown,
    /// `seq` was not the next one; the upload is discarded.
    OutOfOrder,
    /// A chunk over 48 KB; the upload is discarded.
    ChunkTooLarge,
    /// More text than `begin` promised; the upload is discarded.
    OverTotal,
    /// `finish` before all of `total` arrived; the upload is discarded.
    Incomplete,
}

impl ChunkError {
    /// Plain words for the person.
    pub fn words(&self) -> &'static str {
        match self {
            ChunkError::OverCap => "That document is too big to open or save.",
            ChunkError::TooManyUploads => {
                "Plutos is busy saving other documents. Try again in a moment."
            }
            ChunkError::Unknown => "That save took too long and was stopped. Try again.",
            ChunkError::OutOfOrder
            | ChunkError::ChunkTooLarge
            | ChunkError::OverTotal
            | ChunkError::Incomplete => {
                "That save didn't arrive whole, so nothing was changed. Try again."
            }
        }
    }
}

impl std::fmt::Display for ChunkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.words())
    }
}

impl std::error::Error for ChunkError {}

struct Upload {
    total: usize,
    next_seq: u32,
    text: String,
    last: Instant,
}

pub struct Assembler {
    uploads: HashMap<UploadId, Upload>,
    next_id: u32,
    idle: Duration,
}

impl Default for Assembler {
    fn default() -> Self {
        Assembler::new()
    }
}

impl Assembler {
    pub fn new() -> Assembler {
        Assembler {
            uploads: HashMap::new(),
            next_id: 1,
            idle: IDLE,
        }
    }

    /// An assembler with another idle limit (tests); `new()` uses [`IDLE`].
    pub fn with_idle(idle: Duration) -> Assembler {
        Assembler {
            idle,
            ..Assembler::new()
        }
    }

    /// How many uploads are open (after dropping the idle ones).
    pub fn open_count(&mut self) -> usize {
        self.expire(Instant::now());
        self.uploads.len()
    }

    fn expire(&mut self, now: Instant) {
        let idle = self.idle;
        self.uploads
            .retain(|_, u| now.saturating_duration_since(u.last) < idle);
    }

    /// Opens an upload of exactly `total` bytes. Refused, with nothing kept,
    /// when `total` is zero or over `cap`, or four uploads are open.
    pub fn begin(&mut self, total: usize, cap: usize) -> Result<UploadId, ChunkError> {
        let now = Instant::now();
        self.expire(now);
        if total == 0 || total > cap {
            return Err(ChunkError::OverCap);
        }
        if self.uploads.len() >= MAX_OPEN {
            return Err(ChunkError::TooManyUploads);
        }
        let id = UploadId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1).max(1);
        // The text grows as chunks arrive; nothing is reserved up front, so
        // a promise of 5 MiB costs nothing until it is kept.
        self.uploads.insert(
            id,
            Upload {
                total,
                next_seq: 0,
                text: String::new(),
                last: now,
            },
        );
        Ok(id)
    }

    /// Adds chunk number `seq` (the first is 0). Any refusal discards the upload.
    pub fn put(&mut self, id: UploadId, seq: u32, text: &str) -> Result<(), ChunkError> {
        let now = Instant::now();
        self.expire(now);
        let Some(up) = self.uploads.get_mut(&id) else {
            return Err(ChunkError::Unknown);
        };
        let problem = if seq != up.next_seq {
            Some(ChunkError::OutOfOrder)
        } else if text.len() > MAX_CHUNK_BYTES {
            Some(ChunkError::ChunkTooLarge)
        } else if up.text.len() + text.len() > up.total {
            Some(ChunkError::OverTotal)
        } else {
            None
        };
        if let Some(e) = problem {
            self.uploads.remove(&id);
            return Err(e);
        }
        up.text.push_str(text);
        up.next_seq += 1;
        up.last = now;
        Ok(())
    }

    /// The whole text, once exactly `total` bytes have arrived. The upload is
    /// closed either way.
    pub fn finish(&mut self, id: UploadId) -> Result<String, ChunkError> {
        self.expire(Instant::now());
        let Some(up) = self.uploads.remove(&id) else {
            return Err(ChunkError::Unknown);
        };
        if up.text.len() != up.total {
            return Err(ChunkError::Incomplete);
        }
        Ok(up.text)
    }

    /// Drops an upload (the window closed, or the person cancelled).
    pub fn abort(&mut self, id: UploadId) {
        self.uploads.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAP: usize = 1000;

    #[test]
    fn a_whole_upload_in_order_comes_back_whole() {
        let mut a = Assembler::new();
        let id = a.begin(11, CAP).unwrap();
        a.put(id, 0, "hello ").unwrap();
        a.put(id, 1, "world").unwrap();
        assert_eq!(a.finish(id).unwrap(), "hello world");
        assert_eq!(a.open_count(), 0);
    }

    #[test]
    fn a_big_upload_arrives_in_chunks_of_the_largest_size() {
        let mut a = Assembler::new();
        let chunk = "x".repeat(MAX_CHUNK_BYTES);
        let id = a.begin(MAX_CHUNK_BYTES * 2, DOCUMENT_CAP).unwrap();
        a.put(id, 0, &chunk).unwrap();
        a.put(id, 1, &chunk).unwrap();
        assert_eq!(a.finish(id).unwrap().len(), MAX_CHUNK_BYTES * 2);
    }

    #[test]
    fn ids_differ_between_uploads() {
        let mut a = Assembler::new();
        let one = a.begin(1, CAP).unwrap();
        let two = a.begin(1, CAP).unwrap();
        assert_ne!(one, two);
    }

    #[test]
    fn begin_refuses_zero_and_over_the_cap_and_opens_nothing() {
        let mut a = Assembler::new();
        assert_eq!(a.begin(0, CAP), Err(ChunkError::OverCap));
        assert_eq!(a.begin(CAP + 1, CAP), Err(ChunkError::OverCap));
        assert_eq!(a.open_count(), 0);
        assert!(a.begin(CAP, CAP).is_ok());
    }

    #[test]
    fn a_fifth_upload_is_refused_until_one_closes() {
        let mut a = Assembler::new();
        let ids: Vec<_> = (0..MAX_OPEN).map(|_| a.begin(1, CAP).unwrap()).collect();
        assert_eq!(a.begin(1, CAP), Err(ChunkError::TooManyUploads));
        assert_eq!(a.open_count(), MAX_OPEN);
        a.abort(ids[0]);
        assert!(a.begin(1, CAP).is_ok());
    }

    #[test]
    fn an_unknown_upload_is_refused_everywhere() {
        let mut a = Assembler::new();
        let ghost = UploadId(99);
        assert_eq!(a.put(ghost, 0, "x"), Err(ChunkError::Unknown));
        assert_eq!(a.finish(ghost), Err(ChunkError::Unknown));
    }

    #[test]
    fn a_finished_upload_is_gone() {
        let mut a = Assembler::new();
        let id = a.begin(1, CAP).unwrap();
        a.put(id, 0, "x").unwrap();
        a.finish(id).unwrap();
        assert_eq!(a.finish(id), Err(ChunkError::Unknown));
        assert_eq!(a.put(id, 1, "y"), Err(ChunkError::Unknown));
    }

    #[test]
    fn a_chunk_out_of_order_is_refused_and_the_upload_dropped() {
        let mut a = Assembler::new();
        let id = a.begin(4, CAP).unwrap();
        a.put(id, 0, "ab").unwrap();
        assert_eq!(a.put(id, 2, "cd"), Err(ChunkError::OutOfOrder));
        assert_eq!(a.open_count(), 0);
        assert_eq!(a.put(id, 1, "cd"), Err(ChunkError::Unknown));
    }

    #[test]
    fn a_repeated_chunk_number_is_out_of_order() {
        let mut a = Assembler::new();
        let id = a.begin(4, CAP).unwrap();
        a.put(id, 0, "ab").unwrap();
        assert_eq!(a.put(id, 0, "ab"), Err(ChunkError::OutOfOrder));
    }

    #[test]
    fn a_chunk_over_the_limit_is_refused_and_the_upload_dropped() {
        let mut a = Assembler::new();
        let id = a.begin(DOCUMENT_CAP, DOCUMENT_CAP).unwrap();
        let big = "x".repeat(MAX_CHUNK_BYTES + 1);
        assert_eq!(a.put(id, 0, &big), Err(ChunkError::ChunkTooLarge));
        assert_eq!(a.open_count(), 0);
        assert_eq!(a.finish(id), Err(ChunkError::Unknown));
    }

    #[test]
    fn more_text_than_promised_is_refused_and_the_upload_dropped() {
        let mut a = Assembler::new();
        let id = a.begin(5, CAP).unwrap();
        a.put(id, 0, "abc").unwrap();
        assert_eq!(a.put(id, 1, "def"), Err(ChunkError::OverTotal));
        assert_eq!(a.open_count(), 0);
        assert_eq!(a.finish(id), Err(ChunkError::Unknown));
    }

    #[test]
    fn finishing_early_is_incomplete_and_the_upload_is_dropped() {
        let mut a = Assembler::new();
        let id = a.begin(5, CAP).unwrap();
        a.put(id, 0, "abc").unwrap();
        assert_eq!(a.finish(id), Err(ChunkError::Incomplete));
        assert_eq!(a.open_count(), 0);
        assert_eq!(a.finish(id), Err(ChunkError::Unknown));
    }

    #[test]
    fn abort_drops_an_upload() {
        let mut a = Assembler::new();
        let id = a.begin(1, CAP).unwrap();
        a.abort(id);
        assert_eq!(a.put(id, 0, "x"), Err(ChunkError::Unknown));
        a.abort(id);
    }

    /// Pretends `id` last got a chunk `ago` ago, without waiting. False when
    /// the machine hasn't been up that long, so the clock can't go back.
    fn age(a: &mut Assembler, id: UploadId, ago: Duration) -> bool {
        match Instant::now().checked_sub(ago) {
            Some(t) => {
                a.uploads.get_mut(&id).unwrap().last = t;
                true
            }
            None => false,
        }
    }

    /// Lets `by` pass for the assembler, without waiting.
    fn pass(a: &mut Assembler, by: Duration) {
        a.expire(Instant::now() + by);
    }

    #[test]
    fn an_idle_upload_is_forgotten() {
        let mut a = Assembler::new();
        let id = a.begin(2, CAP).unwrap();
        a.put(id, 0, "a").unwrap();
        pass(&mut a, IDLE + Duration::from_secs(1));
        assert_eq!(a.uploads.len(), 0);
        assert_eq!(a.put(id, 1, "b"), Err(ChunkError::Unknown));
    }

    #[test]
    fn with_idle_sets_how_long_an_upload_may_sit() {
        let mut a = Assembler::with_idle(Duration::ZERO);
        let id = a.begin(1, CAP).unwrap();
        assert_eq!(a.open_count(), 0);
        assert_eq!(a.put(id, 0, "x"), Err(ChunkError::Unknown));
    }

    #[test]
    fn an_idle_upload_does_not_hold_a_place() {
        let mut a = Assembler::new();
        for _ in 0..MAX_OPEN {
            a.begin(1, CAP).unwrap();
        }
        assert_eq!(a.begin(1, CAP), Err(ChunkError::TooManyUploads));
        pass(&mut a, IDLE + Duration::from_secs(1));
        assert!(a.begin(1, CAP).is_ok());
    }

    #[test]
    fn a_chunk_restarts_the_idle_clock() {
        let mut a = Assembler::new();
        let id = a.begin(2, CAP).unwrap();
        a.put(id, 0, "a").unwrap();
        // Nearly idle for too long ...
        if !age(&mut a, id, IDLE - Duration::from_secs(1)) {
            return;
        }
        // ... but this chunk restarts the clock, so a little more time is fine.
        a.put(id, 1, "b").unwrap();
        pass(&mut a, Duration::from_secs(2));
        assert_eq!(a.finish(id).unwrap(), "ab");
    }

    #[test]
    fn begin_and_put_drop_idle_uploads_themselves() {
        let mut a = Assembler::with_idle(Duration::ZERO);
        let id = a.begin(1, CAP).unwrap();
        // `put` forgets the idle upload before it looks for it.
        assert_eq!(a.put(id, 0, "x"), Err(ChunkError::Unknown));
        // `begin` forgets idle ones before it counts the open ones.
        for _ in 0..=MAX_OPEN {
            a.begin(1, CAP).unwrap();
        }
    }

    #[test]
    fn every_error_has_words() {
        for e in [
            ChunkError::OverCap,
            ChunkError::TooManyUploads,
            ChunkError::Unknown,
            ChunkError::OutOfOrder,
            ChunkError::ChunkTooLarge,
            ChunkError::OverTotal,
            ChunkError::Incomplete,
        ] {
            assert!(!e.words().is_empty());
            assert_eq!(e.to_string(), e.words());
        }
    }
}
