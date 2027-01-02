//! Entities that spawners make from their spawn data: `EntityType.loadEntityRecursive`, then
//! `tryAddFreshEntityWithPassengers`.

use std::sync::Arc;

use soulshale_base::Vec3;
use soulshale_nbt::{Compound, List, Tag};
use soulshale_world::entity::{EntityFlags, EntityId, NetworkIds, Rotation};

use super::Level;
use crate::actions::{Game, MobActions, RaidActions, Spawn};
use crate::state::Entities;
use crate::state::entities::PERSISTENT_DATA;
use crate::state::mob::entity_nbt::LoadedMob;

/// What a spawner already made of the entity it adds with [`Level::add_spawned`].
#[derive(Debug)]
pub enum SpawnedRoot {
    /// A mob read from the data, checked and equipped.
    Mob(Box<LoadedMob>),
    /// Nothing but the seed its constructor took from the entity seed stream.
    Other(i64),
}

/// What an entity's data holds for every kind, beside what makes the entity itself.
pub(super) struct CommonData {
    tags: Vec<String>,
    persistent: Option<Compound>,
    foreign: Compound,
    base: Compound,
}

impl CommonData {
    pub(super) fn of(nbt: &Compound) -> Self {
        let tags = match nbt.get("Tags") {
            Some(Tag::List(list)) => list
                .0
                .iter()
                .filter_map(|t| t.as_str().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        };
        let persistent = match nbt.get(PERSISTENT_DATA) {
            Some(Tag::Compound(c)) => Some(c.clone()),
            _ => None,
        };
        CommonData {
            tags,
            persistent,
            foreign: crate::state::entities::foreign_entity_data(nbt),
            base: crate::entity_nbt::base_keys(nbt),
        }
    }

    /// Gives it to the new entity `id`.
    pub(super) fn apply(self, ents: &mut Entities, id: EntityId) {
        crate::entity_nbt::load_base(ents, id, &self.base, false);
        ents.set_tags(id, self.tags);
        ents.set_persistent_data(id, self.persistent);
        ents.set_foreign_data(id, self.foreign);
    }
}

/// A mob read from entity data as an entity; the caller announces it as added to the world.
pub(super) fn make_loaded_mob(
    ents: &mut Entities,
    network_ids: &NetworkIds,
    loaded: LoadedMob,
) -> EntityId {
    let id = Game::make_mob(
        ents,
        network_ids,
        loaded.uuid,
        loaded.pos,
        loaded.rot,
        loaded.data,
    );
    if let Some(mut e) = ents.store.get_mut(id) {
        e.set_velocity(loaded.velocity);
        e.set_flags(EntityFlags::ON_GROUND, loaded.on_ground);
    }
    // `Raider.readAdditionalSaveData`: back into its raid.
    Game::rejoin_loaded(ents, id);
    Game::target_anger_on_load(ents, id);
    id
}

/// The entity data of the `Passengers` of `nbt`.
pub(crate) fn passengers(nbt: &Compound) -> impl Iterator<Item = &Compound> {
    let list = match nbt.get("Passengers") {
        Some(Tag::List(list)) => list.0.as_slice(),
        _ => &[],
    };
    list.iter().filter_map(Tag::as_compound)
}

pub(super) fn take_passengers(nbt: &mut Compound) -> Vec<Tag> {
    match nbt.remove("Passengers") {
        Some(Tag::List(list)) => list.0,
        _ => Vec::new(),
    }
}

fn doubles(at: Vec3) -> List {
    List(vec![
        Tag::Double(at.x),
        Tag::Double(at.y),
        Tag::Double(at.z),
    ])
}

/// The spawners' `snapTo` of every loaded entity: passengers start at the spawn position too.
fn place_passengers(passengers: &mut [Tag], at: Vec3) {
    for tag in passengers {
        if let Tag::Compound(c) = tag {
            c.insert("Pos", doubles(at));
            if let Some(Tag::List(own)) = c.get_mut("Passengers") {
                place_passengers(&mut own.0, at);
            }
        }
    }
}

impl Level {
    /// Loads `passengers` ([`Level::load_with_passengers`]) and lets them ride `vehicle`; `None`
    /// if one is not modelled with `strict`.
    pub(super) fn load_passengers(
        &mut self,
        passengers: Vec<Tag>,
        vehicle: EntityId,
        loaded: &mut Vec<EntityId>,
        strict: bool,
        fresh: bool,
    ) -> Option<()> {
        for tag in passengers {
            let Tag::Compound(c) = tag else {
                continue;
            };
            let passenger = match self.load_with_passengers(c, loaded, strict, fresh) {
                Some(passenger) => passenger,
                None if strict => return None,
                None => None,
            };
            if let Some(passenger) = passenger {
                self.entities.add_passenger(passenger, vehicle, false);
                if let Some(mut e) = self.entities.store.get_mut(passenger) {
                    e.set_flags(EntityFlags::PASSENGER, true);
                }
            }
        }
        Some(())
    }

    /// Gives a new mob the common `Entity` keys of the data it was read from.
    pub(crate) fn load_common_data(&mut self, id: EntityId, nbt: &Compound) {
        CommonData::of(nbt).apply(&mut self.entities, id);
    }

    /// Adds the entity of a spawner's data `nbt` at `at` with its passengers, all with the
    /// plugins' spawn event for `reason`. Its yaw is `y_rot`, that of the passengers
    /// `passenger_yaws` in loading order (without: their own). `None` if it is not modelled or
    /// a plugin cancelled it.
    pub fn add_spawned(
        &mut self,
        mut nbt: Compound,
        root: SpawnedRoot,
        at: Vec3,
        y_rot: f32,
        passenger_yaws: &[f32],
        reason: u32,
    ) -> Option<EntityId> {
        let mut passengers = take_passengers(&mut nbt);
        place_passengers(&mut passengers, at);
        let mut loaded = Vec::new();
        let id = match root {
            SpawnedRoot::Mob(mob) => {
                let mut mob = *mob;
                mob.uuid = nbt
                    .get_uuid("UUID")
                    .unwrap_or_else(|| crate::seeds::new_uuid(&self.seeds));
                mob.pos = at;
                // `Entity.load` turned head and body to the loaded yaw; `snapTo` turns the
                // entity only.
                mob.rot = Rotation {
                    y_rot,
                    x_rot: 0.0,
                    ..mob.rot
                };
                let network_ids = Arc::clone(self.network_ids_arc());
                let id = make_loaded_mob(&mut self.entities, &network_ids, mob);
                self.load_common_data(id, &nbt);
                self.added(id);
                loaded.push(id);
                id
            }
            SpawnedRoot::Other(seed) => {
                nbt.insert("Pos", doubles(at));
                nbt.insert("Rotation", List(vec![Tag::Float(y_rot), Tag::Float(0.0)]));
                self.next_entity_seed = Some(seed);
                let id = self.load_with_passengers(nbt, &mut loaded, false, true);
                self.next_entity_seed = None;
                id??
            }
        };
        let _ = self.load_passengers(passengers, id, &mut loaded, false, true);
        for (&passenger, &y_rot) in loaded.iter().skip(1).zip(passenger_yaws) {
            if let Some(mut e) = self.entities.store.get_mut(passenger) {
                let rot = e.as_ref().rot();
                e.set_rot(Rotation {
                    y_rot,
                    x_rot: 0.0,
                    ..rot
                });
            }
        }
        self.added_new(loaded, reason);
        self.entities.store.contains(id).then_some(id)
    }
}
