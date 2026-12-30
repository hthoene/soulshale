//! How entities enter and leave a world: their spawn, launch and removal, with the events the
//! plugins see. The entities themselves and the access to them are [`crate::state::entities`].

use soulshale_data::entity::{EntityTypeId, ids};
use soulshale_world::entity::EntityId;

use crate::actions::{EffectActions, Game, PluginStateActions};
use crate::hooks::DamageWorld;
use crate::state::minecart::MinecartKind;
use crate::state::vehicle::BoatKind;

mod bow;
mod launch;
mod membership;
mod removal;
mod spawn;

pub(crate) use bow::{Shot, bow_event, bow_shot, shoot_bow_of};

pub use crate::mob_kind::is_mob_kind;
pub use crate::state::entities::access::SplitWorld;
pub use crate::state::entities::kinds::KindData;
pub use crate::state::entities::membership::{EntityCallbacks, Pairing, TrackerView};
pub use crate::state::entities::riding::Riding;
pub use crate::state::entities::{
    Entities, EntityExtra, FallingBlockData, KnotData, PERSISTENT_DATA, PrimedTntData,
    foreign_entity_data, foreign_entity_key, is_position_entity_ticking, java_hash_order_by,
    java_hash_order_by_code, java_hash_order_sized, java_hash_set_order, mod_data_key,
};
pub use crate::state::motion::SupportingBlock;

impl Entities {
    /// `addFreshEntity`'s spawn event (`crate::hooks::EventKind::EntitySpawn`) of an entity just
    /// added with a reason of `crate::hooks::codes::spawn_reason`; `parent` is the parent or spawner
    /// entity (0 for none). `level` is the level these entities were taken out of (plugins
    /// read its blocks and chunks); use [`crate::state::Level::spawned`] while they are in it.
    /// A cancelled spawn removes the entity again (it was never sent to a client). Returns
    /// whether the entity stays. Without listeners one branch.
    pub fn spawned(
        &mut self,
        level: Option<&crate::state::Level>,
        id: EntityId,
        reason: u32,
        parent: u128,
    ) -> bool {
        self.spawned_by(level, id, reason, parent, 0)
    }

    /// [`Self::spawned`] of a boat or minecart `placer` (a player's UUID, 0 for none) placed
    /// from its item: the placer goes with the vehicle's create event.
    pub fn spawned_by(
        &mut self,
        level: Option<&crate::state::Level>,
        id: EntityId,
        reason: u32,
        parent: u128,
        placer: u128,
    ) -> bool {
        if self.has_hooks() {
            self.record_spawn(id, reason);
            let mut data = self.take_spawn_data(id);
            self.unadded.push(id);
            let keep = Self::spawn_event(
                (level, &mut *self).into(),
                id,
                reason,
                parent,
                placer,
                &mut data,
            );
            self.unadded.pop();
            // A placer killed by a handler dropped the item of the vehicle.
            let placer = (placer != 0).then(|| self.player_by_uuid(placer)).flatten();
            let keep = keep && placer.is_none_or(|p| crate::gameplay_actions::still_uses(self, p));
            if !self.finish_spawn_event(id, data, keep) {
                return false;
            }
        }
        if self.added_fresh(id, reason) {
            self.pair_now(level, id);
        }
        true
    }

    pub(crate) fn finish_spawn_event(
        &mut self,
        id: EntityId,
        data: soulshale_nbt::Compound,
        keep: bool,
    ) -> bool {
        if !keep {
            self.despawn_unspawned(id);
        } else if !data.is_empty() {
            self.set_persistent_data(id, Some(data));
        }
        keep
    }

    /// The create event (`crate::hooks::EventKind::VehicleCreate`) of a boat or minecart `id`
    /// about to enter the world by any `addFreshEntity` (its item, a dispenser, `/summon`, a
    /// structure, a plugin), before its spawn event; `placer` is the player who placed it (0 for
    /// none). Whether it may stay; other entities and no listener: `true` at one branch.
    fn vehicle_created(
        world: DamageWorld<'_>,
        id: EntityId,
        placer: u128,
        data: &mut soulshale_nbt::Compound,
    ) -> bool {
        let read = world.read();
        let Some(entities) = read.entities else {
            return true;
        };
        let Some(hooks) = entities.hooks_for(crate::hooks::EventKind::VehicleCreate) else {
            return true;
        };
        let Some((uuid, kind)) = entities.store.get(id).map(|e| (e.uuid(), e.kind())) else {
            return true;
        };
        if BoatKind::of(kind).is_none() && MinecartKind::of(kind).is_none() {
            return true;
        }
        crate::inventory_events::vehicle_create(&*hooks, world, uuid, kind.name(), placer, data)
    }

    /// The spawn event of [`Self::spawned`] with what plugins may read; whether the entity may
    /// stay (the caller removes it otherwise).
    pub(crate) fn spawn_event(
        mut world: DamageWorld<'_>,
        id: EntityId,
        reason: u32,
        parent: u128,
        placer: u128,
        data: &mut soulshale_nbt::Compound,
    ) -> bool {
        if !Self::vehicle_created(world.lend(), id, placer, data) {
            return false;
        }
        let read = world.read();
        let Some(entities) = read.entities else {
            return true;
        };
        let Some(hooks) = entities.hooks_for(crate::hooks::EventKind::EntitySpawn) else {
            return true;
        };
        let Some(e) = entities.store.get(id) else {
            return false;
        };
        if e.kind() == ids::PLAYER {
            return true;
        }
        let mut ev = Self::spawn_notification(&e, reason, parent);
        hooks.event_spawn(world, &mut ev, data);
        !ev.cancelled
    }

    pub(crate) fn spawn_notification(
        e: &soulshale_world::entity::EntityRef<'_>,
        reason: u32,
        parent: u128,
    ) -> crate::hooks::Event {
        let r = e.rot();
        crate::hooks::Event {
            entity: e.uuid(),
            entity_type: e.kind().name().to_owned(),
            cause: reason,
            other: parent,
            to: crate::hooks::Place::looking(e.pos(), r.y_rot, r.x_rot),
            ..crate::hooks::Event::new(crate::hooks::EventKind::EntitySpawn)
        }
    }

    /// The transform event (`crate::hooks::EventKind::EntityTransform`, `convertTo`) of `id`
    /// about to become an entity of `into` with the UUID `new_uuid`, for a reason of
    /// `crate::hooks::codes::transform_reason`. Returns whether it may (`false`: it stays as it is).
    /// Without listeners one branch.
    pub fn transforming(
        &mut self,
        level: Option<&crate::state::Level>,
        id: EntityId,
        into: EntityTypeId,
        new_uuid: u128,
        cause: impl Into<crate::output::TransformCause>,
    ) -> bool {
        let Some(hooks) = self.hooks_for(crate::hooks::EventKind::EntityTransform) else {
            return true;
        };
        let Some(e) = self.store.get(id) else {
            return true;
        };
        let crate::output::TransformCause { reason, bolt } = cause.into();
        let thrower = bolt.and_then(|b| self.bolt(b)).and_then(|b| b.cause);
        let uuid =
            |id: Option<EntityId>| id.and_then(|i| self.store.get(i)).map_or(0, |e| e.uuid());
        let mut ev = crate::hooks::Event {
            entity: e.uuid(),
            entity_type: e.kind().name().to_owned(),
            key: into.name().to_owned(),
            other: new_uuid,
            cause: reason,
            source: uuid(bolt),
            player: uuid(thrower),
            ..crate::hooks::Event::new(crate::hooks::EventKind::EntityTransform)
        };
        DamageWorld::from((level, self)).fire(&*hooks, &mut ev, None);
        !ev.cancelled
    }

    /// [`Entities::transforming`] into the mob `new`, made with the old one's data before the
    /// event as Paper makes it: handlers read and write it, while the plugins' entity queries
    /// leave it out until it is added ([`Entities::unadded`]). The caller removes it unannounced
    /// when this returns `false` ([`Entities::despawn_unspawned`]), or adds it.
    pub fn transforming_into(
        &mut self,
        level: &crate::state::Level,
        id: EntityId,
        new: EntityId,
        cause: impl Into<crate::output::TransformCause>,
    ) -> bool {
        let Some((kind, uuid)) = self.store.get(new).map(|e| (e.kind(), e.uuid())) else {
            return true;
        };
        self.unadded.push(new);
        let go = self.transforming(Some(level), id, kind, uuid, cause);
        self.unadded.pop();
        go
    }

    /// `addEffect` on a living entity (player or mob) from outside its tick (bosses, block
    /// entities): `canBeAffected` and the kinds that refuse every effect are checked here,
    /// `can_be_affected` is an extra verdict of the caller. The client packets, flags and
    /// attributes follow with the entity's next tick. Returns whether it was added or changed.
    pub fn add_effect(
        &mut self,
        game_data: Option<&soulshale_gamedata::GameData>,
        level: Option<&crate::state::Level>,
        id: EntityId,
        effect: soulshale_item::effect::EffectInstance,
        can_be_affected: bool,
    ) -> bool {
        can_be_affected && Game::add_detached(game_data, level, self, id, effect)
    }

    /// Replaces the keys of another server an entity keeps (loading).
    pub fn set_foreign_data(&mut self, id: EntityId, mut data: soulshale_nbt::Compound) {
        if !self.store.contains(id) {
            return;
        }
        self.load_spawn_info(id, &mut data);
        if data.is_empty() {
            if let Some(kinds) = self.kinds_of_mut(id) {
                kinds.foreign.remove(&id);
            }
        } else {
            Game::load_paper(self, id, &data);
            if let Some(kinds) = self.kinds_of_mut(id) {
                kinds.foreign.insert(id, data);
            }
        }
    }
}

/// The tick loop's check of an entity in the tick order (`ServerLevel.tick`): players always
/// tick, other entities only in entity ticking range (`inEntityTickingRange`).
pub fn in_ticking_range(level: &crate::state::Level, id: EntityId) -> bool {
    level.entities.store.get(id).is_some_and(|entity| {
        entity.kind() == ids::PLAYER || {
            let pos = entity.pos();
            let chunk = soulshale_base::ChunkPos::new(
                soulshale_base::math::floor(pos.x) >> 4,
                soulshale_base::math::floor(pos.z) >> 4,
            );
            level.chunks.in_entity_ticking_range(chunk)
        }
    })
}

#[cfg(test)]
mod tests {
    use soulshale_base::Vec3;
    use soulshale_world::entity::{NetworkId, NewEntity, Rotation};

    use super::*;
    use crate::state::PlayerData;

    #[test]
    fn player_transfer_discards_only_own_hook() {
        use crate::mob::{MissileData, MissileKind};

        let mut ents = Entities::new();
        let mut player = |n| {
            ents.spawn_player_as(
                NetworkId(n),
                u128::try_from(n).expect("positive id"),
                Vec3::ZERO,
                Rotation::default(),
                PlayerData::placeholder(),
            )
        };
        let owner = player(1);
        let traveller = player(2);
        let mut data = MissileData::new(MissileKind::FishingBobber);
        data.owner = Some(owner);
        data.owner_uuid = Some(1);
        data.bobber = Some(Box::default());
        let hook = ents.spawn_missile(
            None,
            NewEntity::new(data.kind.type_id(), NetworkId(3), 3, Vec3::ZERO),
            data,
        );
        for id in [owner, traveller] {
            ents.player_mut(id).expect("player").survival.fishing = Some(hook);
        }
        let (_, moved) = ents.despawn_player(traveller).expect("traveller");
        assert!(moved.survival.fishing.is_none());
        assert!(!ents.missile(hook).expect("foreign hook").removed);
        let (_, moved) = ents.despawn_player(owner).expect("owner");
        assert!(moved.survival.fishing.is_none());
        assert!(ents.missile(hook).expect("own hook").removed);
    }

    /// Entities that leave for good hand their network ids on (plugins' views of them go); a
    /// player moving to another world keeps its id and its views.
    #[test]
    fn gone_entities_name_their_network_ids() {
        use crate::mob::{MissileData, MissileKind};

        let mut ents = Entities::new();
        let mut player = |n| {
            ents.spawn_player_as(
                NetworkId(n),
                u128::try_from(n).expect("positive id"),
                Vec3::ZERO,
                Rotation::default(),
                PlayerData::placeholder(),
            )
        };
        let (traveller, quitter) = (player(1), player(2));
        let mut missile = |n| {
            let data = MissileData::new(MissileKind::Snowball);
            let new = NewEntity::new(
                data.kind.type_id(),
                NetworkId(n),
                u128::try_from(n).expect("positive id"),
                Vec3::ZERO,
            );
            ents.spawn_missile(None, new, data)
        };
        let (killed, unloaded) = (missile(3), missile(4));
        assert!(ents.despawn_player(traveller).is_some());
        assert!(ents.despawn(killed).is_some());
        assert!(ents.despawn_kept(None, unloaded).is_some());
        assert!(ents.despawn(quitter).is_some());
        let mut seen = Vec::new();
        ents.drain_gone_network_ids(|gone| seen.extend_from_slice(gone));
        assert_eq!(seen, vec![3, 4, 2]);
        ents.drain_gone_network_ids(|gone| assert_eq!(gone, &[] as &[i32]));
    }

    #[test]
    fn kill_credit_follows_the_attacker_not_its_id_into_another_world() {
        use crate::survival::player::{forget_last_hurt_by_mob, kill_credit};

        let spawn = |ents: &mut Entities, uuid: u128| {
            let n = i32::try_from(uuid).expect("small uuid");
            ents.spawn_player_as(
                NetworkId(n),
                uuid,
                Vec3::ZERO,
                Rotation::default(),
                PlayerData::placeholder(),
            )
        };
        let (mut from, mut to) = (Entities::new(), Entities::new());
        let attacker = spawn(&mut from, 1);
        let traveller = spawn(&mut from, 2);
        let uninvolved = spawn(&mut to, 3);
        assert_eq!(attacker, uninvolved, "worlds hand out the same ids");
        let s = &mut from.player_mut(traveller).expect("traveller").survival;
        s.last_hurt_by_mob = Some((Some(attacker), 0));
        s.last_hurt_by_player = Some((Some(attacker), 100));
        s.last_hurt_by_player_uuid = 0;
        let (_, data) = from.despawn_player(traveller).expect("traveller");
        let arrived = to.spawn_player_as(NetworkId(2), 2, Vec3::ZERO, Rotation::default(), data);
        forget_last_hurt_by_mob(&mut to, arrived, true);
        let s = &to.player(arrived).expect("arrived").survival;
        assert_eq!(kill_credit(s), None);
        assert_eq!(
            (s.last_hurt_by_player_uuid, s.last_hurt_by_mob_uuid),
            (1, 1)
        );
        let followed = spawn(&mut to, 1);
        forget_last_hurt_by_mob(&mut to, arrived, true);
        let s = &to.player(arrived).expect("arrived").survival;
        assert_eq!(kill_credit(s), Some(followed));
    }

    /// An attacker that stays in the world the player left keeps the kill credit there, as
    /// long as it is the same player (not after it respawned or left the server).
    #[test]
    fn kill_credit_stays_with_the_attacker_left_behind() {
        use crate::state::presence::{Elsewhere, PlayersElsewhere, RemotePlayer, life};
        use crate::survival::player::{KillCredit, forget_last_hurt_by_mob, kill_credit_at};
        use std::sync::{Arc, Mutex};

        struct Away(Mutex<Option<RemotePlayer>>);
        impl PlayersElsewhere for Away {
            fn find(&self, uuid: u128) -> Option<RemotePlayer> {
                (uuid == 1).then(|| *self.0.lock().expect("away")).flatten()
            }
        }
        let away = |lives| RemotePlayer {
            eye: Vec3::ZERO,
            pos: Vec3::ZERO,
            rot: (0.0, 0.0),
            alive: true,
            spectator: false,
            world: 0,
            velocity: Vec3::ZERO,
            fall_flying: false,
            rocket_hand: Vec3::ZERO,
            network_id: 1,
            lives,
            luck: 0.0,
        };
        let (mut from, mut to) = (Entities::new(), Entities::new());
        let new = |ents: &mut Entities, n: i32, uuid| {
            let data = PlayerData::placeholder();
            ents.spawn_player_as(NetworkId(n), uuid, Vec3::ZERO, Rotation::default(), data)
        };
        let attacker = new(&mut from, 1, 1);
        let traveller = new(&mut from, 2, 2);
        let s = &mut from.player_mut(traveller).expect("traveller").survival;
        s.last_hurt_by_mob = Some((Some(attacker), 0));
        s.last_hurt_by_player = Some((Some(attacker), 100));
        (s.last_hurt_by_mob_uuid, s.last_hurt_by_player_uuid) = (1, 1);
        s.last_hurt_by_lives = (life(1, 0), life(1, 0));
        s.last_hurt_by_names.1 = Some(soulshale_protocol::text::Component::text("Attacker"));
        let (_, data) = from.despawn_player(traveller).expect("traveller");
        let remote = Arc::new(Away(Mutex::new(Some(away(0)))));
        to.elsewhere = Elsewhere(Some(remote.clone()));
        let arrived = to.spawn_player_as(NetworkId(2), 2, Vec3::ZERO, Rotation::default(), data);
        let credit = |to: &mut Entities| {
            forget_last_hurt_by_mob(to, arrived, true);
            let s = &to.player(arrived).expect("arrived").survival;
            (
                kill_credit_at(s),
                crate::survival::kill_credit_name(s).is_some(),
            )
        };
        assert_eq!(credit(&mut to), (Some(KillCredit::Elsewhere(1, 0)), true));
        // Respawned: another player object with the same UUID.
        *remote.0.lock().expect("away") = Some(away(1));
        assert_eq!(credit(&mut to), (None, false));
        // Left the server.
        *remote.0.lock().expect("away") = None;
        assert_eq!(credit(&mut to), (None, false));
    }

    #[test]
    fn players_ride_in_front() {
        let mut ents = Entities::new();
        let mut add = |kind, n| {
            ents.store
                .spawn(NewEntity::new(kind, NetworkId(n), 0, Vec3::ZERO), |_| 0)
        };
        let (v, mob, player) = (add(ids::PIG, 1), add(ids::PIG, 2), add(ids::PLAYER, 3));
        ents.add_passenger(mob, v, false);
        assert!(ents.player_goes_first(v));
        ents.add_passenger(player, v, true);
        assert!(!ents.player_goes_first(v));
        assert_eq!(ents.passengers_of(v), &[player, mob]);
        assert_eq!(ents.remove_passenger(player), Some(v));
        assert_eq!(ents.passengers_of(v), &[mob]);
        assert_eq!(ents.remove_passenger(mob), Some(v));
        assert!(ents.riding_is_empty());
    }
}
