//! The guard of the event kinds' walk flags ([`soulshale_abi::meta::EventRecord::walk`]):
//! [`EveryKind`] listens to every event kind and changes nothing, and notes each kind a lane
//! round asks for although its flag says it cannot fire in the entity walk. An entity round
//! only waits for the plugins subscribed to flagged kinds, so such a kind would reach a plugin
//! that is not region-safe; `lane_identity` runs with it and fails on every kind it notes.

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

use soulshale_game::hooks::GameHooks;

/// Game hooks that want every event kind and leave every event as it is.
#[derive(Debug, Default)]
pub struct EveryKind {
    /// The kinds a round asked for without their walk flag.
    unflagged: Mutex<BTreeSet<u32>>,
}

impl EveryKind {
    /// The kinds a round asked for without their walk flag, by name.
    pub fn unflagged(&self) -> Vec<String> {
        let kinds = self
            .unflagged
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        kinds
            .iter()
            .map(|&kind| {
                soulshale_abi::events::LAYOUT
                    .consts
                    .iter()
                    .find(|c| c.name.starts_with("event::") && c.value == i64::from(kind))
                    .map_or_else(|| format!("{kind:#x}"), |c| c.name.to_owned())
            })
            .collect()
    }
}

impl GameHooks for EveryKind {
    fn wants(&self, kind: u32) -> bool {
        if soulshale_base::order::in_round() && !soulshale_abi::meta::fires_in_walk(kind) {
            soulshale_base::order::escape("an event kind without its walk flag");
            self.unflagged
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(kind);
        }
        true
    }
}
