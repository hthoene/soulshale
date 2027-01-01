//! Chunks with many entities in the re-check of one moved viewer.
//!
//! Holograms, item frames and armor stands stand close together and never move, so nearly every
//! check of a player that walks or looks around finds what it found last tick. The entities of
//! such a chunk have the bounds of what [`super::is_visible`] reads of them here. A viewer that
//! has all of them in or out of sight and already sees all or none of them passes over the chunk
//! as a whole. What plugins told the viewer to see or not ([`super::told`]) changes what it is
//! expected to see of them. Every other chunk is checked entity by entity, in the same order as
//! without this.

use std::ops::Range;

use rustc_hash::FxHashMap;
use soulshale_base::ChunkPos;

use super::groups::{Lite, Targets, Viewers, sight};
use super::square::{for_square, in_square};
use super::told::{Told, ToldSets};
use super::{Target, Tracked, ViewerState, index};
use crate::entity::EntityFlags;
use crate::tracking::TrackerInput;

/// Entities of one chunk with the same range and default visibility.
#[derive(Debug)]
struct Group {
    bounds: Targets,
    /// Only who is told to see them does ([`EntityFlags::HIDDEN_BY_DEFAULT`]).
    hidden: bool,
    /// Its members in [`Dense::words`].
    words: Range<usize>,
    members: u32,
}

/// The chunks with many entities in this update.
#[derive(Debug)]
pub(super) struct Dense {
    /// The groups of each of these chunks, in `groups`.
    chunks: FxHashMap<i64, Range<usize>>,
    groups: Vec<Group>,
    /// Entity indices as words of a [`super::SlotSet`]: the word and its bits.
    words: Vec<(u32, u64)>,
    /// The bits of the group being added, by word; all 0 in between.
    bits: Vec<u64>,
    /// The number of entities in `groups`.
    members: usize,
    /// Entities from which a chunk is one of these, and moved viewers from which it pays.
    pub(super) from: usize,
    pub(super) viewers_from: usize,
}

impl Default for Dense {
    fn default() -> Dense {
        Dense {
            chunks: FxHashMap::default(),
            groups: Vec::new(),
            words: Vec::new(),
            bits: Vec::new(),
            members: 0,
            from: 16,
            viewers_from: 3,
        }
    }
}

impl Dense {
    /// Whether working out the groups costs less than `moved` viewers save.
    pub(super) fn pays(&self, moved: usize) -> bool {
        moved >= self.viewers_from
    }

    /// About how many of `all` entities a viewer checks.
    pub(super) fn checks(&self, all: usize) -> usize {
        all.saturating_sub(self.members) + self.members / 8
    }

    pub(super) fn release(&mut self) {
        self.chunks = FxHashMap::default();
        self.groups = Vec::new();
        self.words = Vec::new();
        self.bits = Vec::new();
    }

    /// Takes the chunks with many entities from `by_chunk`, whose records in `lite` are of the
    /// update `stamp`.
    pub(super) fn fill(&mut self, by_chunk: &FxHashMap<i64, Vec<u32>>, lite: &[Lite], stamp: u32) {
        self.chunks.clear();
        self.groups.clear();
        self.words.clear();
        self.members = 0;
        for (&chunk, list) in by_chunk {
            if list.len() < self.from {
                continue;
            }
            let (groups, words) = (self.groups.len(), self.words.len());
            if self.add(list, lite, stamp).is_some() {
                self.chunks.insert(chunk, groups..self.groups.len());
                self.members += list.len();
            } else {
                self.groups.truncate(groups);
                self.words.truncate(words);
            }
        }
    }

    /// Adds the groups of one chunk; `None` if an entity in it has no record of this update.
    fn add(&mut self, list: &[u32], lite: &[Lite], stamp: u32) -> Option<()> {
        let record = |i: u32| lite.get(i as usize).filter(|entry| entry.stamp == stamp);
        if !list.iter().all(|&i| record(i).is_some()) {
            return None;
        }
        let words = lite.len().div_ceil(64);
        if self.bits.len() < words {
            self.bits.resize(words, 0);
        }
        let first = self.groups.len();
        for (at, &i) in list.iter().enumerate() {
            let (mut bounds, hidden) = bounds_of(&record(i)?.target);
            let known = &self.groups[first..];
            if (known.iter()).any(|g| g.hidden == hidden && g.bounds.same_range(&bounds)) {
                continue;
            }
            let start = self.words.len();
            let mut members = 0;
            for &i in &list[at..] {
                let (one, one_hidden) = bounds_of(&record(i)?.target);
                if one_hidden != hidden || !one.same_range(&bounds) {
                    continue;
                }
                bounds.join(one);
                members += 1;
                let word = &mut self.bits[i as usize / 64];
                if *word == 0 {
                    self.words.push((i / 64, 0));
                }
                *word |= 1 << (i % 64);
            }
            for (word, bits) in &mut self.words[start..] {
                *bits = std::mem::take(&mut self.bits[*word as usize]);
            }
            self.groups.push(Group {
                bounds,
                hidden,
                words: start..self.words.len(),
                members,
            });
        }
        Some(())
    }

    /// How many entities of `chunk` the viewer sees if no pair of them changes for certain.
    #[inline]
    fn unchanged(
        &self,
        chunk: i64,
        viewer: &Viewers,
        told: Told<'_>,
        state: &ViewerState,
    ) -> Option<u32> {
        let mut count = 0;
        for group in &self.groups[self.chunks.get(&chunk)?.clone()] {
            let near = sight(viewer, &group.bounds)?;
            let words = &self.words[group.words.clone()];
            // The members it sees are all or none, or those of `all` that it is not told
            // otherwise.
            let (all, otherwise) = match told {
                _ if !near => (false, None),
                Told::Nothing => (!group.hidden, None),
                Told::These(sets) if group.hidden => (false, Some(&sets.seen)),
                Told::These(sets) => (true, Some(&sets.unseen)),
                Told::TooMuch => return None,
            };
            let expected = if all { u64::MAX } else { 0 };
            let differs = if let Some(otherwise) = otherwise {
                let mut differs = 0;
                for &(word, bits) in words {
                    let other = otherwise.word(word as usize);
                    differs |= (state.viewing.word(word as usize) ^ expected ^ other) & bits;
                    let other = other & bits;
                    if other != 0 && all {
                        count -= other.count_ones().cast_signed();
                    } else if other != 0 {
                        count += other.count_ones().cast_signed();
                    }
                }
                differs
            } else {
                words.iter().fold(0, |differs, &(word, bits)| {
                    differs | ((state.viewing.word(word as usize) ^ expected) & bits)
                })
            };
            if all {
                count += group.members.cast_signed();
            }
            // Nobody sees itself: that may be the one pair that differs.
            if differs != 0 {
                let own = index(state.entity);
                let only_own = words.iter().all(|&(word, bits)| {
                    let other = otherwise.map_or(0, |set| set.word(word as usize));
                    let others = if word == own / 64 {
                        !(1 << (own % 64))
                    } else {
                        u64::MAX
                    };
                    (state.viewing.word(word as usize) ^ expected ^ other) & bits & others == 0
                });
                if !only_own {
                    return None;
                }
                count -= 1;
            }
        }
        u32::try_from(count).ok()
    }
}

/// The bounds of an entity for those who may see it, and whether it is hidden by default.
fn bounds_of(target: &Target) -> (Targets, bool) {
    let mut target = *target;
    let hidden = target.flags.contains(EntityFlags::HIDDEN_BY_DEFAULT);
    target.flags.set(EntityFlags::HIDDEN_BY_DEFAULT, false);
    (Targets::of(&target), hidden)
}

/// The entities a moved viewer is checked against, in Vanilla's candidate order: those in its
/// square (the centre and the radius), then those it sees outside of it. Leaves out the chunks
/// of `dense` in which nothing changes.
#[allow(clippy::too_many_arguments, reason = "hot path: plain inputs")]
pub(super) fn candidates(
    input: &TrackerInput<'_>,
    tracked: &[Option<Tracked>],
    by_chunk: &FxHashMap<i64, Vec<u32>>,
    dense: Option<&Dense>,
    state: &ViewerState,
    (square, radius): (ChunkPos, i32),
    told: &mut ToldSets,
    out: &mut Vec<u32>,
) {
    out.clear();
    let told = dense.map_or(Told::Nothing, |_| {
        told.of(input, state, || {
            let mut near = 0;
            for_square(square, radius, |chunk| {
                near += by_chunk.get(&chunk.as_long()).map_or(0, Vec::len);
            });
            near
        })
    });
    let viewer = Viewers::of(state, true);
    // How many of the entities it sees are in the square.
    let mut inside = 0;
    for_square(square, radius, |chunk| {
        let key = chunk.as_long();
        let Some(list) = by_chunk.get(&key) else {
            return;
        };
        if let Some(dense) = dense.filter(|dense| list.len() >= dense.from)
            && let Some(seen) = dense.unchanged(key, &viewer, told, state)
        {
            inside += seen;
            return;
        }
        for &i in list {
            inside += u32::from(state.viewing.contains(i));
        }
        out.extend_from_slice(list);
    });
    if inside == state.viewing.count() {
        return;
    }
    out.extend(state.viewing.iter().filter(|&i| {
        tracked
            .get(i as usize)
            .and_then(Option::as_ref)
            .and_then(|t| t.chunk)
            .is_none_or(|chunk| !in_square(square, radius, chunk))
    }));
}
