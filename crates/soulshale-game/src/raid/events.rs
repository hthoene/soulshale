//! The plugin events of raids (`RAID_TRIGGER`, `RAID_SPAWN_WAVE`, `RAID_FINISH`, `RAID_STOP`;
//! Bukkit's `Raid*Event`), fired only when a plugin listens.

use soulshale_base::BlockPos;
use soulshale_world::entity::EntityId;

use super::Raid;
use crate::hooks::{DamageWorld, EventKind};
use crate::output::Effect;
use crate::state::{Entities, Level};

/// Fires a raid event when a plugin listens: whether it goes on (not cancelled).
fn raid_event(
    world: DamageWorld<'_>,
    kind: crate::hooks::EventKind,
    raid: i32,
    center: BlockPos,
    fill: impl FnOnce(&mut crate::hooks::Event),
) -> bool {
    let hooks = world.read().entities.and_then(|ents| ents.hooks_for(kind));
    let Some(hooks) = hooks else {
        return true;
    };
    let mut ev = crate::hooks::Event {
        value: i64::from(raid),
        pos: center,
        ..crate::hooks::Event::new(kind)
    };
    fill(&mut ev);
    world.fire(&*hooks, &mut ev, None);
    !ev.cancelled
}

/// `RAID_TRIGGER` (Bukkit's `RaidTriggerEvent`) of `player`'s omen starting or growing the raid
/// `raid`: whether it goes on. Cancelled, the omen stays and a new raid is dropped again.
pub(super) fn trigger(
    level: Option<&Level>,
    ents: &mut Entities,
    raid: i32,
    center: BlockPos,
    player: EntityId,
) -> bool {
    let uuid = ents.store.get(player).map_or(0, |e| e.uuid());
    let world = (level, ents).into();
    raid_event(world, EventKind::RaidTrigger, raid, center, |ev| {
        ev.player = uuid;
    })
}

impl Raid {
    /// `stop` with `RAID_STOP` (`reason` from `raid_stop_reason`).
    pub(super) fn stop_because(
        &mut self,
        level: &mut Level,
        raid: i32,
        reason: u32,
        out: &mut Vec<Effect>,
    ) {
        if !self.is_stopped() {
            raid_event(level.into(), EventKind::RaidStop, raid, self.center, |ev| {
                ev.cause = reason;
            });
        }
        self.stop(out);
    }

    /// `RAID_FINISH` (Bukkit's `RaidFinishEvent`) of a won raid with its heroes.
    pub(super) fn finish_event(&self, level: &mut Level, raid: i32) {
        if level.hooks_for(EventKind::RaidFinish).is_none() {
            return;
        }
        let heroes = crate::hooks::ids_text(self.heroes.iter().copied());
        raid_event(
            level.into(),
            EventKind::RaidFinish,
            raid,
            self.center,
            |ev| {
                ev.text = heroes;
            },
        );
    }

    /// `RAID_SPAWN_WAVE` (Bukkit's `RaidSpawnWaveEvent`) of the wave just spawned.
    pub(super) fn wave_event(&self, level: &mut Level, raid: i32, wave: i32) {
        if level.hooks_for(EventKind::RaidSpawnWave).is_none() {
            return;
        }
        let uuid = |id: EntityId| level.entities.store.get(id).map_or(0, |e| e.uuid());
        let raiders: Vec<u128> = self
            .groups
            .iter()
            .filter(|g| g.0 == wave)
            .flat_map(|g| g.1.iter().map(|m| uuid(m.id)))
            .collect();
        let leader = self
            .leaders
            .iter()
            .find(|l| l.0 == wave)
            .map_or(0, |l| uuid(l.1));
        raid_event(
            level.into(),
            EventKind::RaidSpawnWave,
            raid,
            self.center,
            |ev| {
                ev.other = leader;
                ev.text = crate::hooks::ids_text(raiders.into_iter());
            },
        );
    }
}
