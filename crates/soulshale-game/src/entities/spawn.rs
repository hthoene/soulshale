//! Adding entities of each kind to a world, with (`spawn_*`) or without (`make_*`) the
//! announcement to the plugins.

use soulshale_base::{BlockPos, Vec3};
use soulshale_data::entity::ids;
use soulshale_world::entity::{EntityFlags, EntityId, NetworkId, NetworkIds, NewEntity, Rotation};

use crate::actions::{EffectActions, Game};
use crate::mob_kind::Kind;
use crate::state::entities::kinds::KindData;
use crate::state::entities::{FallingBlockData, PrimedTntData};
use crate::state::experience_orb::ExperienceOrbData;
use crate::state::item_entity::ItemData;
use crate::state::mob::boss::special::SpecialData;
use crate::state::mob::brain::memory::{MemValue, MemoryType};
use crate::state::mob::projectile::ArrowData;
use crate::state::{Entities, MobData, PlayerData};
use soulshale_item::effect::attribute::Attribute;

impl Entities {
    /// Adds an entity (`store.spawn`) with its kind data: `kind_row` pushes the data into its
    /// kind store and returns the row.
    #[inline]
    pub fn spawn_with(
        &mut self,
        new: NewEntity,
        kind_row: impl FnOnce(&mut KindData, EntityId) -> u32,
    ) -> EntityId {
        let kinds = &mut self.kinds;
        let id = self.store.spawn(new, |id| kind_row(kinds, id));
        self.entered(id);
        id
    }

    /// Adds a player entity.
    pub fn spawn_player(
        &mut self,
        network_ids: &NetworkIds,
        uuid: u128,
        pos: Vec3,
        rot: Rotation,
        data: PlayerData,
    ) -> EntityId {
        self.spawn_player_as(network_ids.next(), uuid, pos, rot, data)
    }

    /// Adds a player entity with a given network id (a respawned player keeps its id).
    pub fn spawn_player_as(
        &mut self,
        network_id: soulshale_world::entity::NetworkId,
        uuid: u128,
        pos: Vec3,
        rot: Rotation,
        mut data: PlayerData,
    ) -> EntityId {
        let survival = &mut data.survival;
        survival.effects.modifiers.set_limits(&self.limits);
        survival.health = survival.health.min(survival.max_health());
        let mut new = NewEntity::new(ids::PLAYER, network_id, uuid, pos);
        new.rot = rot;
        new.flags.set(
            EntityFlags::HIDDEN_BY_DEFAULT,
            data.connection.presence.hidden_by_default(),
        );
        let id = self.spawn_with(new, |kinds, id| kinds.players.push(id, data));
        self.by_network_id.insert(network_id.0, id);
        self.players_by_uuid.insert(uuid, id);
        id
    }

    /// Adds a lightning bolt; [`crate::gameplay_actions::added_to_world`] is the caller's.
    pub fn spawn_bolt(
        &mut self,
        new: NewEntity,
        data: crate::state::lightning::LightningData,
    ) -> EntityId {
        self.spawn_with(new, |kinds, id| kinds.bolts.push(id, data))
    }

    /// Adds an item entity (`new ItemEntity`): a random yaw like Vanilla's constructor.
    #[allow(clippy::too_many_arguments, reason = "split borrows of world state")]
    pub fn spawn_item<'a>(
        &mut self,
        level: impl Into<Option<&'a crate::state::Level>>,
        network_id: NetworkId,
        uuid: u128,
        pos: Vec3,
        velocity: Vec3,
        y_rot: f32,
        data: ItemData,
    ) -> EntityId {
        let level = level.into();
        let id = self.make_item(network_id, uuid, pos, velocity, y_rot, data);
        crate::gameplay_actions::added_to_world(level, self, id);
        id
    }

    /// [`Entities::spawn_item`] before the item is announced as added to the world.
    pub fn make_item(
        &mut self,
        network_id: NetworkId,
        uuid: u128,
        pos: Vec3,
        velocity: Vec3,
        y_rot: f32,
        data: ItemData,
    ) -> EntityId {
        let mut new = NewEntity::new(ids::ITEM, network_id, uuid, pos);
        new.velocity = velocity;
        new.rot = Rotation {
            y_rot,
            x_rot: 0.0,
            y_head_rot: y_rot,
        };
        self.spawn_with(new, |kinds, id| kinds.items.push(id, data))
    }

    /// Adds a falling block entity.
    pub fn spawn_falling_block<'a>(
        &mut self,
        level: impl Into<Option<&'a crate::state::Level>>,
        new: NewEntity,
        data: FallingBlockData,
    ) -> EntityId {
        let level = level.into();
        let id = self.make_falling_block(new, data);
        crate::gameplay_actions::added_to_world(level, self, id);
        id
    }

    /// [`Self::spawn_falling_block`] before it is announced as added to the world
    /// ([`crate::state::Level::added`]).
    pub fn make_falling_block(&mut self, new: NewEntity, data: FallingBlockData) -> EntityId {
        self.spawn_with(new, |kinds, id| kinds.falling_blocks.push(id, data))
    }

    /// Adds a mob.
    pub fn spawn_mob<'a>(
        &mut self,
        level: impl Into<Option<&'a crate::state::Level>>,
        new: NewEntity,
        data: MobData,
    ) -> EntityId {
        let level = level.into();
        let id = self.make_mob(new, data);
        crate::gameplay_actions::added_to_world(level, self, id);
        id
    }

    /// [`Self::spawn_mob`] before it is announced as added to the world
    /// ([`crate::state::Level::added`]).
    pub fn make_mob(&mut self, new: NewEntity, mut data: MobData) -> EntityId {
        Game::mob_enters_world(&mut data, &self.limits);
        let network_id = new.network_id.0;
        let parts = if data.kind == Kind::EnderDragon { 8 } else { 0 };
        let waypoint = has_waypoint_range(&data);
        let id = self.spawn_with(new, |kinds, id| kinds.mobs.push(id, data));
        if waypoint {
            self.waypoint_mobs.insert(id);
        }
        self.note_job_site(id);
        self.by_network_id.insert(network_id, id);
        for i in 1..=parts {
            self.by_network_id.insert(network_id.wrapping_add(i), id);
        }
        id
    }

    /// Lists the job site a mob remembers: called wherever one gains that memory.
    pub(crate) fn note_job_site(&mut self, id: EntityId) {
        let Some(pos) = self.job_site(id) else {
            return;
        };
        let mut sites = std::mem::take(&mut self.job_sites);
        sites.add(pos, id, |id, pos| self.job_site(id) == Some(pos));
        self.job_sites = sites;
    }

    /// Where the job site is that a mob remembers, in whichever dimension.
    pub(crate) fn job_site(&self, id: EntityId) -> Option<BlockPos> {
        match self.mob(id)?.brain.as_deref()?.get(MemoryType::JobSite)? {
            MemValue::GlobalPos(g) => Some(g.pos),
            _ => None,
        }
    }

    /// Adds an arrow.
    pub fn spawn_arrow<'a>(
        &mut self,
        level: impl Into<Option<&'a crate::state::Level>>,
        new: NewEntity,
        data: ArrowData,
    ) -> EntityId {
        let level = level.into();
        let id = self.make_arrow(new, data);
        crate::gameplay_actions::added_to_world(level, self, id);
        id
    }

    /// [`Self::spawn_arrow`] of an arrow whose shot plugins may still stop: the caller announces
    /// it (`added_to_world`) once it flies.
    pub fn make_arrow(&mut self, new: NewEntity, data: ArrowData) -> EntityId {
        self.spawn_with(new, |kinds, id| kinds.arrows.push(id, data))
    }

    /// Adds a projectile of the missile store.
    pub fn spawn_missile<'a>(
        &mut self,
        level: impl Into<Option<&'a crate::state::Level>>,
        new: NewEntity,
        data: crate::state::mob::missile::MissileData,
    ) -> EntityId {
        let level = level.into();
        let id = self.make_missile(new, data);
        crate::gameplay_actions::added_to_world(level, self, id);
        id
    }

    /// [`Self::spawn_missile`] of a projectile whose shot plugins may still stop, as
    /// [`Self::make_arrow`].
    pub fn make_missile(
        &mut self,
        new: NewEntity,
        data: crate::state::mob::missile::MissileData,
    ) -> EntityId {
        let network_id = new.network_id.0;
        let id = self.spawn_with(new, |kinds, id| kinds.missiles.push(id, data));
        // Players hit fireballs, wind charges and shulker bullets.
        self.by_network_id.insert(network_id, id);
        id
    }

    /// Adds a special entity (see [`crate::mob::boss::special`]).
    pub fn spawn_special<'a>(
        &mut self,
        level: impl Into<Option<&'a crate::state::Level>>,
        new: NewEntity,
        data: SpecialData,
    ) -> EntityId {
        let level = level.into();
        let id = self.make_special(new, data);
        crate::gameplay_actions::added_to_world(level, self, id);
        id
    }

    /// [`Self::spawn_special`] before it is announced as added to the world
    /// ([`crate::state::Level::added`]).
    pub fn make_special(&mut self, new: NewEntity, data: SpecialData) -> EntityId {
        let network_id = new.network_id.0;
        let id = self.spawn_with(new, |kinds, id| kinds.specials.push(id, data));
        // End crystals are attacked by players.
        self.by_network_id.insert(network_id, id);
        id
    }

    /// Adds a primed TNT entity.
    pub fn spawn_primed_tnt<'a>(
        &mut self,
        level: impl Into<Option<&'a crate::state::Level>>,
        new: NewEntity,
        data: PrimedTntData,
    ) -> EntityId {
        let level = level.into();
        let id = self.make_primed_tnt(new, data);
        crate::gameplay_actions::added_to_world(level, self, id);
        id
    }

    /// [`Self::spawn_primed_tnt`] before it is announced as added to the world
    /// ([`crate::state::Level::added`]).
    pub fn make_primed_tnt(&mut self, new: NewEntity, data: PrimedTntData) -> EntityId {
        self.spawn_with(new, |kinds, id| kinds.primed_tnts.push(id, data))
    }

    /// Adds an area effect cloud.
    pub fn spawn_cloud<'a>(
        &mut self,
        level: impl Into<Option<&'a crate::state::Level>>,
        new: NewEntity,
        data: crate::state::effect::cloud::CloudData,
    ) -> EntityId {
        let level = level.into();
        let id = self.make_cloud(new, data);
        crate::gameplay_actions::added_to_world(level, self, id);
        id
    }

    /// [`Self::spawn_cloud`] before it is announced as added to the world
    /// ([`crate::state::Level::added`]).
    pub fn make_cloud(
        &mut self,
        new: NewEntity,
        data: crate::state::effect::cloud::CloudData,
    ) -> EntityId {
        self.spawn_with(new, |kinds, id| kinds.clouds.push(id, data))
    }

    /// Adds an experience orb.
    pub fn spawn_experience_orb<'a>(
        &mut self,
        level: impl Into<Option<&'a crate::state::Level>>,
        new: NewEntity,
        data: ExperienceOrbData,
    ) -> EntityId {
        let level = level.into();
        let id = self.make_experience_orb(new, data);
        crate::gameplay_actions::added_to_world(level, self, id);
        id
    }

    /// [`Self::spawn_experience_orb`] before it is announced as added to the world
    /// ([`crate::state::Level::added`]).
    pub fn make_experience_orb(&mut self, new: NewEntity, data: ExperienceOrbData) -> EntityId {
        self.spawn_with(new, |kinds, id| kinds.experience_orbs.push(id, data))
    }

    /// Adds a decoration entity (players hit and use them by network id).
    pub fn spawn_decor<'a>(
        &mut self,
        level: impl Into<Option<&'a crate::state::Level>>,
        new: NewEntity,
        data: crate::state::decoration::Decor,
    ) -> EntityId {
        let level = level.into();
        let id = self.make_decor(new, data);
        crate::gameplay_actions::added_to_world(level, self, id);
        id
    }

    /// [`Self::spawn_decor`] before it is announced as added to the world
    /// ([`crate::state::Level::added`]).
    pub fn make_decor(
        &mut self,
        new: NewEntity,
        data: crate::state::decoration::Decor,
    ) -> EntityId {
        let network_id = new.network_id.0;
        let id = self.spawn_with(new, |kinds, id| kinds.decor.push(id, data));
        self.by_network_id.insert(network_id, id);
        id
    }
}

/// Whether a mob was given a `waypoint_transmit_range` of its own (a base value or a
/// modifier): only then may it transmit a waypoint (its type's default is 0).
fn has_waypoint_range(m: &MobData) -> bool {
    let modifiers = &m.effects.modifiers;
    modifiers.base(Attribute::WAYPOINT_TRANSMIT_RANGE).is_some()
        || modifiers
            .of(Attribute::WAYPOINT_TRANSMIT_RANGE)
            .next()
            .is_some()
}
