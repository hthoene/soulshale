//! Who rides what and who holds whom on a leash.

use soulshale_base::hash::FxHashMap;
use soulshale_data::entity::ids;
use soulshale_world::entity::EntityId;

use super::Entities;

/// Who rides what (`Entity.vehicle`, `Entity.passengers`).
#[derive(Debug, Default)]
pub struct Riding {
    pub(crate) vehicle: FxHashMap<EntityId, EntityId>,
    pub(crate) passengers: FxHashMap<EntityId, Vec<EntityId>>,
    /// The network ids of what rides an entity only for the clients
    /// ([`Entities::set_shown_passengers`]).
    shown: FxHashMap<EntityId, Vec<i32>>,
}

impl Riding {
    /// The vehicle `id` rides.
    pub fn vehicle_of(&self, id: EntityId) -> Option<EntityId> {
        self.vehicle.get(&id).copied()
    }

    /// The passengers of `id` in order (the first one controls).
    pub fn passengers_of(&self, id: EntityId) -> &[EntityId] {
        self.passengers.get(&id).map_or(&[], Vec::as_slice)
    }

    /// Whether anything rides anything.
    pub fn is_empty(&self) -> bool {
        self.vehicle.is_empty()
    }
}

/// `getRootVehicle`: the lowest vehicle under `id`, or `id` itself.
pub fn root_vehicle(ents: &Entities, id: EntityId) -> EntityId {
    let mut root = id;
    while let Some(v) = ents.vehicle_of(root) {
        root = v;
    }
    root
}

impl Entities {
    /// The vehicle `id` rides (`getVehicle`).
    #[inline]
    pub fn vehicle_of(&self, id: EntityId) -> Option<EntityId> {
        if self.riding.is_empty() {
            return None;
        }
        self.riding.vehicle_of(id)
    }

    /// The passengers of `id` in order (the first one controls).
    #[inline]
    pub fn passengers_of(&self, id: EntityId) -> &[EntityId] {
        if self.riding.passengers.is_empty() {
            return &[];
        }
        self.riding.passengers_of(id)
    }

    /// The network ids of what rides `id` only for the clients.
    #[inline]
    pub fn shown_passengers(&self, id: EntityId) -> &[i32] {
        if self.riding.shown.is_empty() {
            return &[];
        }
        self.riding.shown.get(&id).map_or(&[], Vec::as_slice)
    }

    /// Entities that only clients know, as a plugin sends them, ride `id`: every
    /// `set_passengers` of `id` names them after its own passengers. They end with the entity
    /// (removal, respawn, another world) and are never saved.
    pub fn set_shown_passengers(&mut self, id: EntityId, network_ids: &[i32]) {
        if network_ids.is_empty() {
            self.riding.shown.remove(&id);
        } else {
            self.riding.shown.insert(id, network_ids.to_vec());
        }
    }

    /// Whether nothing rides anything.
    #[inline]
    pub fn riding_is_empty(&self) -> bool {
        self.riding.is_empty()
    }

    /// Adds `passenger` to `vehicle` (`addPassenger`), in front with `first` (a player while
    /// the first passenger is no player, see [`Entities::player_goes_first`]).
    pub fn add_passenger(&mut self, passenger: EntityId, vehicle: EntityId, first: bool) {
        // The passenger moves from its own record into its new root vehicle's.
        self.cut_mark_record(passenger);
        self.cut_mark_record(vehicle);
        self.riding.vehicle.insert(passenger, vehicle);
        let list = self.riding.passengers.entry(vehicle).or_default();
        if first {
            list.insert(0, passenger);
        } else {
            list.push(passenger);
        }
    }

    /// `addPassenger` puts a player in front unless the first passenger is a player already.
    pub fn player_goes_first(&self, vehicle: EntityId) -> bool {
        self.passengers_of(vehicle)
            .first()
            .is_none_or(|&p| self.store.loc(p).is_none_or(|l| l.kind != ids::PLAYER))
    }

    /// Removes `passenger` from its vehicle (`removeVehicle`); returns the vehicle.
    pub fn remove_passenger(&mut self, passenger: EntityId) -> Option<EntityId> {
        // The passenger moves from its root vehicle's record into its own.
        self.vehicle_of(passenger)?;
        self.cut_mark_record(passenger);
        let vehicle = self.riding.vehicle.remove(&passenger)?;
        let passengers = &mut self.riding.passengers;
        if let Some(list) = passengers.get_mut(&vehicle) {
            list.retain(|&p| p != passenger);
            if list.is_empty() {
                passengers.remove(&vehicle);
            }
        }
        self.cut_mark_record(passenger);
        Some(vehicle)
    }

    /// The vehicles that have passengers, sorted (never in the map's order, which depends on
    /// its history).
    pub fn vehicles(&self) -> Vec<EntityId> {
        let mut vehicles: Vec<EntityId> = self.riding.passengers.keys().copied().collect();
        vehicles.sort_unstable();
        vehicles
    }

    /// What holds `id` on a leash (`getLeashHolder`).
    #[inline]
    pub fn leash_holder(&self, id: EntityId) -> Option<EntityId> {
        if self.leashes.is_empty() {
            return None;
        }
        self.leashes.get(&id).copied()
    }

    /// Whether `id` is leashed.
    #[inline]
    pub fn is_leashed(&self, id: EntityId) -> bool {
        self.leash_holder(id).is_some()
    }

    /// Leashes `id` to `holder` (`setLeashedTo`'s link).
    pub fn set_leash(&mut self, id: EntityId, holder: EntityId) {
        self.leashes.insert(id, holder);
    }

    /// Drops the leash link of `id`; returns the holder.
    pub fn remove_leash(&mut self, id: EntityId) -> Option<EntityId> {
        self.leashes.remove(&id)
    }

    /// Whether any entity is leashed.
    #[inline]
    pub fn any_leashes(&self) -> bool {
        !self.leashes.is_empty()
    }

    /// The leashed entities and their holders, sorted by the leashed entity (never in the
    /// map's order, which depends on its history).
    pub fn all_leashes(&self) -> impl Iterator<Item = (EntityId, EntityId)> + '_ {
        let mut leashes: Vec<(EntityId, EntityId)> =
            self.leashes.iter().map(|(&l, &h)| (l, h)).collect();
        leashes.sort_unstable();
        leashes.into_iter()
    }
}
