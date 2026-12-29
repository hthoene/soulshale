//! Full chunks that wait for block ticking (`ChunkMap.prepareTickingChunk`).

use std::collections::BTreeMap;

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashMap;

/// Chunks that wait, in the order they came. One leaves at any time without a look at the
/// others: a pregeneration keeps thousands waiting that never tick.
#[derive(Debug, Default)]
pub(super) struct Waiting {
    order: BTreeMap<u64, ChunkPos>,
    places: FxHashMap<ChunkPos, u64>,
    next: u64,
    /// Whether one of them may tick since they were last looked at.
    pub(super) may_start: bool,
}

impl Waiting {
    /// Adds a chunk at the end; one that waits already keeps its place.
    pub(super) fn push(&mut self, pos: ChunkPos) {
        let next = self.next;
        if *self.places.entry(pos).or_insert(next) == next {
            self.order.insert(next, pos);
            self.next += 1;
        }
    }

    /// Takes a chunk out; whether it waited.
    pub(super) fn remove(&mut self, pos: ChunkPos) -> bool {
        let Some(place) = self.places.remove(&pos) else {
            return false;
        };
        self.order.remove(&place);
        true
    }

    /// The waiting chunks, in the order they came.
    pub(super) fn iter(&self) -> impl Iterator<Item = ChunkPos> + '_ {
        self.order.values().copied()
    }

    /// Whether a chunk waits that may tick now.
    pub(super) fn is_due(&self) -> bool {
        self.may_start && !self.order.is_empty()
    }

    /// The chunks to look at now: all, if one of them may tick since the last call.
    pub(super) fn take_due(&mut self) -> Vec<ChunkPos> {
        if std::mem::take(&mut self.may_start) {
            self.iter().collect()
        } else {
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_order_and_is_due_once_per_change() {
        let at = |x| ChunkPos::new(x, 0);
        let mut waiting = Waiting::default();
        for x in [3, 1, 2, 1] {
            waiting.push(at(x));
        }
        assert!(!waiting.is_due());
        assert_eq!(waiting.take_due(), []);
        waiting.may_start = true;
        assert!(waiting.is_due());
        assert_eq!(waiting.take_due(), [at(3), at(1), at(2)]);
        assert_eq!(waiting.take_due(), []);
        assert!(waiting.remove(at(3)) && !waiting.remove(at(3)));
        waiting.push(at(3));
        assert_eq!(waiting.iter().collect::<Vec<_>>(), [at(1), at(2), at(3)]);
    }
}
