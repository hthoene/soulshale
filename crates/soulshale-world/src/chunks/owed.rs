//! The writes of a store that does not answer for them with its commits
//! ([`super::SaveSettings::commits_answer_for_writes`]): a save is done once the store answered
//! every write submitted before its commit, and what failed is submitted again.

use std::collections::BTreeMap;
use std::io;

use soulshale_base::hash::FxHashMap;
use soulshale_chunk::slots::{RecordKey, StoreOp, StoreResult, Token};

/// The writes a store has not answered yet, and those that failed.
#[derive(Default)]
pub(super) struct Owed {
    /// The last commit started.
    commits: u64,
    batches: FxHashMap<Token, Batch>,
    /// How many batches were submitted after each commit.
    after: BTreeMap<u64, usize>,
    /// The newest write of every record with an answer missing.
    newest: FxHashMap<RecordKey, Newest>,
    /// The newest writes of their records, which failed.
    failed: FxHashMap<RecordKey, StoreOp>,
    /// The last commit that misses a write.
    broken: u64,
    reason: String,
}

struct Batch {
    /// The last commit started before it.
    after: u64,
    /// The records without an answer, by index.
    keys: Vec<Option<RecordKey>>,
}

struct Newest {
    token: Token,
    op: StoreOp,
    /// The writes of the record without an answer.
    waiting: usize,
}

impl Owed {
    /// `ops` go to the store next.
    pub(super) fn submitted(&mut self, token: Token, ops: &[StoreOp]) {
        for op in ops {
            let key = op.key();
            self.failed.remove(&key);
            let waiting = self.newest.get(&key).map_or(0, |n| n.waiting) + 1;
            let op = op.clone();
            self.newest.insert(key, Newest { token, op, waiting });
        }
        let after = self.commits;
        let keys = ops.iter().map(|op| Some(op.key())).collect();
        self.batches.insert(token, Batch { after, keys });
        *self.after.entry(after).or_default() += 1;
    }

    /// The store answered a write. Returns whether it is the first one that failed.
    pub(super) fn answered(&mut self, token: Token, index: usize, result: StoreResult) -> bool {
        let Some(batch) = self.batches.get_mut(&token) else {
            return false;
        };
        let Some(key) = batch.keys.get_mut(index).and_then(Option::take) else {
            return false;
        };
        let after = batch.after;
        if batch.keys.iter().all(Option::is_none) {
            self.batches.remove(&token);
            if let Some(count) = self.after.get_mut(&after) {
                *count -= 1;
                if *count == 0 {
                    self.after.remove(&after);
                }
            }
        }
        let first = self.failed.is_empty();
        let error = match result {
            StoreResult::Done => None,
            StoreResult::Failed(e) => Some(e.to_string()),
            other => Some(format!("unexpected answer {other:?}")),
        };
        let failed = error.is_some();
        if let Some(reason) = error {
            self.reason = reason;
            if after < self.commits {
                self.broken = self.commits;
            }
        }
        let Some(newest) = self.newest.get_mut(&key) else {
            return false;
        };
        newest.waiting -= 1;
        // An older write that failed must not follow a newer one.
        let keep = failed && newest.token == token;
        if keep {
            self.failed.insert(key, newest.op.clone());
        }
        if newest.waiting == 0 {
            self.newest.remove(&key);
        }
        keep && first
    }

    /// Commit `round` starts.
    pub(super) fn commit(&mut self, round: u64) {
        self.commits = round;
        if !self.failed.is_empty() {
            self.broken = round;
        }
    }

    /// Whether every write submitted before commit `round` is answered.
    pub(super) fn settled(&self, round: u64) -> bool {
        self.after.keys().next().is_none_or(|after| *after >= round)
    }

    /// Whether the settled commit `round` has every write submitted before it.
    pub(super) fn result(&self, round: u64) -> io::Result<()> {
        if round > self.broken {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "a record could not be written, it is written again with the next save: {}",
            self.reason
        )))
    }

    /// Why the last write failed.
    pub(super) fn reason(&self) -> &str {
        &self.reason
    }

    /// Whether writes failed and were not submitted again.
    pub(super) fn has_failed(&self) -> bool {
        !self.failed.is_empty()
    }

    /// Takes the failed writes for which `again` holds.
    pub(super) fn take_failed(&mut self, again: impl Fn(&RecordKey) -> bool) -> Vec<StoreOp> {
        self.failed
            .extract_if(|key, _| again(key))
            .map(|(_, op)| op)
            .collect()
    }
}
