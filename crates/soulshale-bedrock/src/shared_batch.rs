//! Batches compressed once for all Bedrock players who get the same packet: chunks, item and
//! recipe lists, skins. Every session encrypts its own copy.

use std::collections::VecDeque;
use std::hash::{BuildHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};

use rustc_hash::{FxHashMap, FxHasher};

/// Compressed bytes kept for each player beside the first ...
const BYTES_PER_PLAYER: usize = 1 << 20;
/// ... and at most: a few view distances.
const MAX_BYTES: usize = 8 << 20;

/// What a packet consists of: a hash keyed with a per-process random key, so players cannot
/// build content that collides with others, and an independent second one.
pub type Key = (u64, u64);

/// The [`Key`] of `content`.
pub fn key_of(random: &std::collections::hash_map::RandomState, content: impl Hash) -> Key {
    let mut keyed = random.build_hasher();
    content.hash(&mut keyed);
    let mut fx = FxHasher::default();
    content.hash(&mut fx);
    (keyed.finish(), fx.finish())
}

/// The batches, oldest out first.
#[derive(Debug, Default)]
pub struct SharedBatches {
    inner: Mutex<Inner>,
    random: std::collections::hash_map::RandomState,
}

#[derive(Debug, Default)]
struct Inner {
    map: FxHashMap<Key, Arc<[u8]>>,
    order: VecDeque<Key>,
    bytes: usize,
    players: usize,
}

impl Inner {
    /// A player alone shares with nobody and keeps nothing.
    fn room(&self) -> usize {
        let others = self.players.saturating_sub(1);
        others.saturating_mul(BYTES_PER_PLAYER).min(MAX_BYTES)
    }

    fn evict(&mut self) {
        while self.bytes > self.room() {
            let Some(old) = self.order.pop_front() else {
                return;
            };
            if let Some(batch) = self.map.remove(&old) {
                self.bytes = self.bytes.saturating_sub(batch.len());
            }
        }
        if self.map.is_empty() {
            (self.map, self.order) = Default::default();
        }
    }
}

/// A player who shares batches, until dropped.
#[derive(Debug)]
pub struct Member(Arc<SharedBatches>);

impl Drop for Member {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.0.inner.lock() {
            inner.players = inner.players.saturating_sub(1);
            inner.evict();
        }
    }
}

impl SharedBatches {
    /// Adds a player.
    pub fn join(self: &Arc<Self>) -> Member {
        if let Ok(mut inner) = self.inner.lock() {
            inner.players = inner.players.saturating_add(1);
        }
        Member(Arc::clone(self))
    }

    /// The key of a packet by its bytes.
    pub fn key(&self, packet: u32, body: &[u8]) -> Key {
        key_of(&self.random, (packet, body))
    }

    /// The batch `key`, made with `compress` unless it is there; `None` while nobody shares.
    pub fn get(&self, key: Key, compress: impl FnOnce() -> Vec<u8>) -> Option<Arc<[u8]>> {
        {
            let inner = self.inner.lock().ok()?;
            if let Some(batch) = inner.map.get(&key) {
                return Some(Arc::clone(batch));
            }
            if inner.room() == 0 {
                return None;
            }
        }
        // Without the lock: two sessions rarely compress the same one at once.
        let batch: Arc<[u8]> = compress().into();
        if let Ok(mut inner) = self.inner.lock()
            && !inner.map.contains_key(&key)
        {
            inner.map.insert(key, Arc::clone(&batch));
            inner.order.push_back(key);
            inner.bytes = inner.bytes.saturating_add(batch.len());
            inner.evict();
        }
        Some(batch)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "tests build input by hand")]
mod tests {
    use super::*;

    #[test]
    fn players_share_a_batch_and_keep_a_bounded_amount() {
        let batches = Arc::new(SharedBatches::default());
        let key = |n: u8| batches.key(1, &[n]);
        let first = batches.join();
        assert_eq!(batches.get(key(0), || unreachable!()), None, "alone");
        let second = batches.join();
        assert_eq!(batches.get(key(0), || vec![7]).as_deref(), Some(&[7][..]));
        let again = batches.get(key(0), || unreachable!());
        assert_eq!(again.as_deref(), Some(&[7][..]));
        for n in 1..9 {
            batches.get(key(n), || vec![n; 300 << 10]).unwrap();
            assert!(batches.inner.lock().unwrap().bytes <= BYTES_PER_PLAYER);
        }
        assert!(batches.get(key(8), || unreachable!()).is_some());
        assert!(!batches.inner.lock().unwrap().map.contains_key(&key(0)));
        drop(second);
        assert_eq!(batches.inner.lock().unwrap().bytes, 0);
        drop(first);
    }
}
