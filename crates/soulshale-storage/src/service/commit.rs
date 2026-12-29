//! Making the written records durable, and dropping writes another log keeps.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};

use soulshale_base::ChunkPos;
use soulshale_chunk::store::{Stream, Token};

use super::{FileKey, RegionStore, Shard, StoreInner, Work, lock, region};
use crate::format::WorldFormat;
use crate::spread::spread;

/// How many files a save syncs at once: the disk makes several durable in one go.
const SYNCS: usize = 4;

/// The files whose commit failed and the first error of any write or sync.
type Failed = (Vec<FileKey>, Option<io::Error>);

impl RegionStore {
    /// The files that a write of `chunks`, all in `region`, may change.
    pub(crate) fn files_of(
        &self,
        stream: Stream,
        region: (i32, i32),
        chunks: impl Iterator<Item = ChunkPos>,
    ) -> Vec<PathBuf> {
        let key = (stream, region.0, region.1);
        let path = self.inner.path(key);
        let mut files = Vec::new();
        if self.inner.format_for(key) == WorldFormat::Anvil {
            // Chunks too large for the region file have one of their own.
            let name = |pos: ChunkPos| format!("c.{}.{}.mcc", pos.x, pos.z);
            files.extend(chunks.map(|pos| path.with_file_name(name(pos))));
        }
        files.push(path);
        files
    }

    /// Writes and syncs everything submitted so far, several files at once, and waits for it.
    /// Returns the files whose sync failed with the first error.
    pub(crate) fn commit_files(&self) -> Failed {
        self.inner
            .commit_round(self.inner.put_seq.load(Ordering::Relaxed), SYNCS)
    }

    /// Drops the writes that failed: the journal they came from keeps them and writes them
    /// again, maybe in a newer version that an older one must not follow.
    pub(crate) fn forget_failed(&self) {
        for shard in &self.inner.shards {
            for file in lock(&shard.state).files.values_mut() {
                file.writes.retain(|_, write| !write.failed);
            }
        }
        self.inner
            .pool
            .health()
            .report(&self.inner.source(), 0, None);
    }
}

impl StoreInner {
    /// Whether a write of the chunk was refused, or would be.
    pub(super) fn refuses(&self, pos: ChunkPos) -> bool {
        self.blocked.refused(pos) || self.check(pos).is_err()
    }

    /// [`soulshale_chunk::store::ChunkStore::unsaved_since`] of the region files: a write of the
    /// chunk waits or failed, or its files are not committed (then the oldest batch in them
    /// counts, also one of another chunk).
    pub(super) fn unsaved_since(&self, pos: ChunkPos) -> Option<Token> {
        let (x, z) = pos.region();
        let slot = region::slot(pos);
        let oldest = |stream| {
            let key = (stream, x, z);
            let state = lock(&self.shard(key).state);
            let file = state.files.get(&key)?;
            let dirty = file.dirty.then(|| file.dirty_since.unwrap_or(Token(0)));
            let waits = file.writes.get(&slot).map(|write| write.since);
            waits.into_iter().chain(dirty).min()
        };
        Stream::ALL.into_iter().filter_map(oldest).min()
    }

    pub(super) fn run_commit(self: &Arc<Self>, upto: u64) -> io::Result<()> {
        self.commit_round(upto, 1).1.map_or(Ok(()), Err)
    }

    /// Writes every put with a sequence number up to `upto`, then syncs the touched files, on up
    /// to `threads` threads. Returns the files whose sync failed and the first error of any write
    /// or sync.
    fn commit_round(self: &Arc<Self>, upto: u64, threads: usize) -> Failed {
        // Writes that failed before are tried once more in this round.
        for shard in &self.shards {
            let mut state = lock(&shard.state);
            for file in state.files.values_mut() {
                for write in file.writes.values_mut() {
                    if write.failed && write.first <= upto {
                        write.failed = false;
                        self.backlog.fetch_add(write.len(), Ordering::Relaxed);
                    }
                }
            }
        }
        let touched: Vec<&Shard> = (self.shards.iter())
            .filter(|shard| {
                let state = lock(&shard.state);
                (state.files.values()).any(|file| file.dirty || !file.writes.is_empty())
            })
            .collect();
        let ended = Mutex::new((Vec::new(), None));
        spread(&touched, threads, |shard| {
            let (failed, error) = self.commit_shard(shard, upto);
            let mut ended = lock(&ended);
            ended.0.extend(failed);
            if let Some(e) = error {
                ended.1.get_or_insert(e);
            }
        });
        let (failed, mut first_error) = ended.into_inner().unwrap_or_else(PoisonError::into_inner);
        let unwritten = self.unwritten();
        if unwritten == 0 && failed.is_empty() {
            lock(&self.backoff).reset();
            self.pool.health().report(&self.source(), 0, None);
        } else {
            self.kept(first_error.as_ref());
        }
        if unwritten > 0 && first_error.is_none() {
            first_error = Some(io::Error::other(format!(
                "{unwritten} records of {} could not be written; they stay in memory and are \
                 written again with the next save",
                self.dir.display()
            )));
        }
        (failed, first_error)
    }

    /// The part of [`StoreInner::commit_round`] in one shard.
    fn commit_shard(self: &Arc<Self>, shard: &Shard, upto: u64) -> Failed {
        let mut first_error = None;
        // Files whose commit failed in this round: they stay dirty for the next round.
        let mut failed: Vec<FileKey> = Vec::new();
        loop {
            let mut state = lock(&shard.state);
            let pending = state.files.iter().find_map(|(&fk, f)| {
                f.writes
                    .values()
                    .any(|w| w.first <= upto && !w.failed)
                    .then_some((fk, f.busy))
            });
            if let Some((fk, busy)) = pending {
                if busy {
                    drop(
                        shard
                            .idle
                            .wait(state)
                            .unwrap_or_else(PoisonError::into_inner),
                    );
                } else {
                    drop(state);
                    self.run_file(fk);
                }
                continue;
            }
            let dirty = state
                .files
                .iter()
                .find(|(fk, f)| f.dirty && (f.region.is_some() || f.busy) && !failed.contains(fk))
                .map(|(&fk, f)| (fk, f.busy));
            let Some((fk, busy)) = dirty else {
                return (failed, first_error);
            };
            if busy {
                drop(
                    shard
                        .idle
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner),
                );
                continue;
            }
            // `dirty` stays set until the commit is done, so a concurrent round waits.
            #[allow(
                clippy::expect_used,
                reason = "found above under the same lock; `dirty` files are open"
            )]
            let file = state.files.get_mut(&fk).expect("found above");
            file.busy = true;
            #[allow(
                clippy::expect_used,
                reason = "found above under the same lock; `dirty` files are open"
            )]
            let mut region = file.region.take().expect("dirty files are open");
            drop(state);
            let result = region.commit(self.settings.sync);
            let ok = result.is_ok();
            if let Err(e) = result {
                log::error!("Couldn't sync {}: {e}", self.path(fk).display());
                first_error.get_or_insert(e);
                failed.push(fk);
            }
            let mut state = lock(&shard.state);
            #[allow(
                clippy::expect_used,
                reason = "a busy file stays in the table until its worker clears `busy`"
            )]
            let file = state
                .files
                .get_mut(&fk)
                .expect("a busy file stays in the table");
            file.busy = false;
            file.synced(ok);
            file.region = Some(region);
            let requeue = (file.has_work() && file.queued.is_none()).then(|| file.best_priority());
            if let Some(priority) = requeue {
                file.queued = Some(priority);
            }
            drop(state);
            shard.idle.notify_all();
            if let Some(priority) = requeue {
                self.pool.push(priority, Work::File(Arc::clone(self), fk));
            }
        }
    }
}
