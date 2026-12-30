//! Plugins are asked before a mob follows a player who holds its food (Paper's `TEMPT`).

use super::*;
use crate::hooks::codes::target_reason;
use crate::hooks::{Event, EventKind, GameHooks, HookWorld};
use crate::mob::brain::behavior::Behavior;
use crate::mob::brain::tests::{level_with, with_tick};
use crate::mob::brain::{self, Status};
use crate::mob::goals::{Goal, Which, tick_selector};
use crate::mob::{Kind, MobData};
use soulshale_base::Vec3;

/// Records mob, target and reason of the target events; cancels them with `cancel`.
struct Asked {
    cancel: bool,
    seen: Mutex<Vec<(u128, u128, u32)>>,
}

impl GameHooks for Asked {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::EntityTarget
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        event.cancelled = self.cancel;
        let seen = (event.entity, event.other, event.cause);
        self.seen.lock().unwrap().push(seen);
    }
}

/// Whether the mob follows a player with wheat.
fn follows(m: &MobData) -> bool {
    m.goals
        .slots
        .iter()
        .any(|s| s.running && matches!(s.goal, Goal::Tempt { .. }))
        || m.brain.as_ref().is_some_and(|b| {
            (0u16..).zip(&b.nodes).any(|(n, node)| {
                matches!(node.behavior, Behavior::FollowTemptation { .. })
                    && b.status(n) == Status::Running
            })
        })
}

/// A mob of `kind` next to a player with wheat ticks for two seconds.
fn tempted(kind: Kind, cancel: bool) {
    let (mut level, id) = level_with(kind, 5);
    level.set_game_data(Some(soulshale_gamedata::test_support::vanilla_data()));
    let mode = soulshale_config::GameMode::Survival;
    let at = Vec3::new(4.5, -60.0, 0.5);
    let player = crate::block::spawner_tests::add_player(&mut level, at, mode);
    let wheat = crate::item::ItemStack::new(soulshale_data::item::ids::WHEAT.0, 1);
    (level.entities.player_mut(player).expect("player").inventory).set(0, wheat);
    let hooks = Arc::new(Asked {
        cancel,
        seen: Mutex::default(),
    });
    level.set_hooks(hooks.clone());
    let mut followed = false;
    for time in 100..140 {
        with_tick(&mut level, id, time, |t| {
            if t.mob_ref().brain.is_some() {
                brain::tick(t);
            } else {
                tick_selector(t, Which::Goals);
            }
            followed |= follows(t.mob_ref());
        });
    }
    assert_eq!(followed, !cancel, "{kind:?}");
    let uuid = |id| level.entities.store.get(id).map_or(0, |e| e.uuid());
    let expected = (uuid(id), uuid(player), target_reason::TEMPT);
    let seen = hooks.seen.lock().unwrap();
    assert!(!seen.is_empty(), "{kind:?} asks");
    assert!(seen.iter().all(|s| *s == expected), "{kind:?}: {seen:?}");
}

#[test]
fn a_plugin_decides_whether_a_cow_follows_wheat() {
    tempted(Kind::Cow, false);
    tempted(Kind::Cow, true);
}

#[test]
fn a_plugin_decides_whether_a_goat_with_its_brain_follows_wheat() {
    tempted(Kind::Goat, false);
    tempted(Kind::Goat, true);
}
