//! What plugins told a viewer to see or not to see ([`TrackerInput::shown`]), as bits by entity
//! index: worked out anew for each check, so nothing has to follow the changes of plugins, of
//! entities that come, go or change worlds, and of players that do.

use super::{SlotSet, ViewerState, index};
use crate::tracking::TrackerInput;

/// The entries that are always looked up. More are if the viewer has more entities around it.
pub(super) const FEW: usize = 64;

/// Calls `each` with the index of every entity the viewer is told about and whether it is told
/// to see it; false if that is more than `most` or cannot be told by UUID.
pub(super) fn each_told(
    input: &TrackerInput<'_>,
    state: &ViewerState,
    most: usize,
    mut each: impl FnMut(u32, bool),
) -> bool {
    let store = input.entities;
    store.uuids_differ()
        && (input.each_shown)(state.entity, most, &mut |uuid, seen| {
            if let Some(id) = store.by_uuid(uuid) {
                each(index(id), seen);
            }
        })
}

/// What one viewer is told.
#[derive(Clone, Copy, Debug)]
pub(super) enum Told<'a> {
    Nothing,
    These(&'a ToldSets),
    /// More than it pays to look up: every entity in its sight is asked for.
    TooMuch,
}

/// The entities one viewer is told to see and not to see, kept for the capacity.
#[derive(Debug, Default)]
pub(super) struct ToldSets {
    pub(super) seen: SlotSet,
    pub(super) unseen: SlotSet,
    /// The members of both.
    members: Vec<u32>,
}

impl ToldSets {
    /// What the viewer is told, in place of the one before it. `near` counts the entities
    /// around it.
    pub(super) fn of(
        &mut self,
        input: &TrackerInput<'_>,
        state: &ViewerState,
        near: impl FnOnce() -> usize,
    ) -> Told<'_> {
        for i in self.members.drain(..) {
            self.seen.remove(i);
            self.unseen.remove(i);
        }
        if !state.filtered {
            return Told::Nothing;
        }
        let ToldSets {
            seen,
            unseen,
            members,
        } = self;
        let mut add = |i, shown| {
            if shown { &mut *seen } else { &mut *unseen }.insert(i);
            members.push(i);
        };
        if each_told(input, state, FEW, &mut add) || each_told(input, state, near() / 2, &mut add) {
            Told::These(self)
        } else {
            Told::TooMuch
        }
    }
}
