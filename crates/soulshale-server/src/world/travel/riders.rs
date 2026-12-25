//! What rides a vehicle that goes to another world (`teleportCrossDimension`): it gets off, the
//! players are asked by their own teleport event, then all of it is taken at once.

use std::sync::Arc;

use soulshale_abi::events::teleport_cause;
use soulshale_base::Vec3;
use soulshale_game::entities::Entities;
use soulshale_world::entity::EntityId;

use super::departure::passenger_landing;
use super::landing::{Landing, usable};
use super::placement::{containing, size};
use super::{EntityTraveller, Route};
use crate::global::Global;
use crate::player_list::Uuid;
use crate::world::{ServerWorld, WorldId};

/// One that travels with a vehicle.
pub(super) struct Rider {
    id: EntityId,
    pub(super) uuid: u128,
    /// What it rides (by UUID), again after the arrival.
    mount: u128,
    /// Where a handler sent it.
    landing: Option<Landing>,
}

/// What travels with `vehicle`, each with what it rides, the innermost first. What rides a
/// player does not: it gets off (`removePlayerImmediately`).
pub(super) fn travelling_with(entities: &Entities, vehicle: EntityId) -> Vec<(EntityId, EntityId)> {
    fn add(entities: &Entities, vehicle: EntityId, all: &mut Vec<(EntityId, EntityId)>) {
        for &p in entities.passengers_of(vehicle) {
            if entities.player(p).is_none() {
                add(entities, p, all);
            }
            all.push((p, vehicle));
        }
    }
    let mut all = Vec::new();
    add(entities, vehicle, &mut all);
    all
}

impl ServerWorld {
    /// Whether an entity of this world has the UUID.
    pub(super) fn uuid_taken(&self, uuid: u128) -> bool {
        crate::commands::find_uuid(&self.level.entities, uuid).is_some()
    }

    /// Whether the entity `id` (not a player) can leave this world: alive (`canTeleport`) and
    /// not on its way out already.
    pub(super) fn may_move(&self, id: EntityId) -> bool {
        let entities = &self.level.entities;
        entities.player(id).is_none() && self.is_alive(id)
    }

    /// Whether `id` is in this world, alive and not on its way out already.
    fn is_alive(&self, id: EntityId) -> bool {
        let entities = &self.level.entities;
        entities.store.contains(id)
            && !entities.store.detached(id)
            && entities
                .player(id)
                .is_none_or(|p| !p.survival.is_dead_or_dying())
            && entities
                .mob(id)
                .is_none_or(soulshale_game::mob::MobData::is_alive)
    }

    /// Whether everything that travels with `vehicle` is alive.
    pub(super) fn riders_alive(&self, vehicle: EntityId) -> bool {
        travelling_with(&self.level.entities, vehicle)
            .into_iter()
            .all(|(rider, _)| self.is_alive(rider))
    }

    /// Whether `id` is still the entity `uuid` and can leave.
    pub(super) fn is_here(&self, id: EntityId, uuid: u128) -> bool {
        self.may_move(id)
            && self
                .level
                .entities
                .store
                .get(id)
                .is_some_and(|e| e.uuid() == uuid)
    }

    /// `stopRiding` of an entity a plugin teleports.
    pub(super) fn get_off(&mut self, id: EntityId) {
        if self.level.entities.vehicle_of(id).is_some() {
            soulshale_game::riding::stop_riding_in_level(&mut self.level, id);
        }
    }

    /// Where `rider` lands when `vehicle` lands at `landing` (`calculatePassengerTransition`).
    fn rider_landing(
        &self,
        vehicle: EntityId,
        rider: EntityId,
        landing: &Landing,
    ) -> Option<Landing> {
        let store = &self.level.entities.store;
        let (vehicle, rider) = (store.get(vehicle)?, store.get(rider)?);
        let rot = |e: soulshale_world::entity::Rotation| (e.y_rot, e.x_rot);
        Some(passenger_landing(
            landing,
            vehicle.pos(),
            rot(vehicle.rot()),
            rider.pos(),
            rot(rider.rot()),
        ))
    }

    /// Fires the teleport event of every player on `vehicle` while all still ride, also of who
    /// gets on meanwhile, and notes them in `asked`: whether all go where the vehicle takes them.
    pub(super) fn riders_agree(
        &self,
        vehicle: EntityId,
        target: WorldId,
        landing: &Landing,
        asked: &mut Vec<EntityId>,
    ) -> bool {
        loop {
            let entities = &self.level.entities;
            let next = travelling_with(entities, vehicle)
                .into_iter()
                .map(|(rider, _)| rider)
                .find(|r| entities.player(*r).is_some() && !asked.contains(r));
            let Some(rider) = next else {
                return true;
            };
            asked.push(rider);
            let (Some(at), Some(leaver)) = (
                self.rider_landing(vehicle, rider, landing),
                self.leaver(rider),
            ) else {
                return false;
            };
            if let Some((to, answer)) =
                self.ask_teleport(teleport_cause::PLUGIN, &leaver, target, &at)
                && answer != Some(to)
            {
                return false;
            }
        }
    }

    /// The first half of `teleportCrossDimension` of the entity `id` to `landing` in `target`:
    /// it and its passengers eject what rides them and it drops its lead. In the portal they
    /// stay where they are (`dismountVehicle`), a player by a teleport its client still sees in
    /// this world; their offset to the vehicle from there carries over. Every player among them
    /// but those in `asked` gets its teleport event, as on Paper: who may not go stays, who is
    /// sent to a third world goes there alone, who died in the events stays too. Returns who
    /// comes along.
    pub(super) fn unseat(
        &mut self,
        global: &Global,
        id: EntityId,
        target: WorldId,
        route: &Route,
        landing: &Landing,
        asked: &[EntityId],
    ) -> Vec<Rider> {
        let entities = &self.level.entities;
        let uuid = |e| entities.store.get(e).map(|e| e.uuid());
        let mut riders: Vec<Rider> = travelling_with(entities, id)
            .into_iter()
            .filter_map(|(rider, mount)| {
                Some(Rider {
                    id: rider,
                    uuid: uuid(rider)?,
                    mount: uuid(mount)?,
                    landing: None,
                })
            })
            .collect();
        if !riders.is_empty() || entities.is_leashed(id) {
            let mounts: Vec<EntityId> = std::iter::once(id)
                .chain(riders.iter().rev().map(|r| r.id))
                .filter(|&e| entities.player(e).is_none())
                .collect();
            let dimension = self.dimension.clone();
            let frame = Arc::clone(&self.frame);
            crate::survival::WorldSurvival::with_entities(
                &mut self.level,
                global,
                &frame,
                &dimension,
                |_, ents, env, _| {
                    for &mount in &mounts {
                        soulshale_game::riding::eject_travellers(ents, env, mount);
                    }
                    // `Leashable.dropLeash`: the lead stays in this world.
                    soulshale_game::mob::drop_leash(ents, env, id, true);
                },
            );
        }
        let cause = match route {
            Route::Passenger(_) => teleport_cause::PLUGIN,
            Route::NetherPortal { .. } => teleport_cause::NETHER_PORTAL,
            // A handler moved an End portal's exit: [`Route::Command`].
            _ => teleport_cause::END_PORTAL,
        };
        self.close_menus(&riders);
        riders.retain_mut(|rider| {
            self.level.entities.player(rider.id).is_none()
                || asked.contains(&rider.id)
                || self.rider_goes(global, id, rider, cause, target, landing)
        });
        // What plugins opened and changed in the events so far closes and applies before anything
        // of the stack is copied: nothing moves out of a copy later.
        self.close_menus(&riders);
        self.apply_waiting_writes(global);
        riders.retain(|rider| self.is_alive(rider.id));
        riders
    }

    /// Tells the plugins that the players among `riders` leave this world. What they change then
    /// applies here before anything of the stack is copied; who died of it stays.
    pub(super) fn riders_leave(&mut self, global: &Global, riders: &mut Vec<Rider>) {
        for rider in riders.iter() {
            if self.level.entities.player(rider.id).is_some() {
                soulshale_game::gameplay_actions::player_leaves_world(&mut self.level, rider.id);
            }
        }
        self.close_menus(riders);
        self.apply_waiting_writes(global);
        riders.retain(|rider| self.is_alive(rider.id));
    }

    /// Closes the menus of the players among `riders`.
    fn close_menus(&mut self, riders: &[Rider]) {
        for rider in riders {
            if self.level.entities.player(rider.id).is_some() {
                let why = soulshale_game::hooks::codes::menu_flag::WORLD_LEFT;
                soulshale_game::menu::close_for_as(&mut self.level, rider.id, why);
            }
        }
    }

    /// The teleport event of the player `rider`, which just got off `vehicle`: whether it comes
    /// along, at the place a handler chose in the same world.
    fn rider_goes(
        &mut self,
        global: &Global,
        vehicle: EntityId,
        rider: &mut Rider,
        cause: u32,
        target: WorldId,
        landing: &Landing,
    ) -> bool {
        let (Some(at), Some(leaver)) = (
            self.rider_landing(vehicle, rider.id, landing),
            self.leaver(rider.id),
        ) else {
            return false;
        };
        let Some((to, answer)) = self.ask_teleport(cause, &leaver, target, &at) else {
            return true;
        };
        let Some(answer) = answer else {
            return false;
        };
        if answer == to || !usable(&answer) {
            return true;
        }
        let world = self.answered_world(&answer);
        if world == target {
            rider.landing = Some(Landing {
                pos: answer.vec(),
                y_rot: answer.yaw,
                x_rot: answer.pitch,
                relatives: 0,
                ticket: at.ticket.map(|_| containing(answer.vec())),
                ..at
            });
            return true;
        }
        if !global.world.dimensions.is_loaded(world) {
            return true;
        }
        let route = Route::Command {
            pos: answer.vec(),
            y_rot: answer.yaw,
            x_rot: answer.pitch,
            relatives: 0,
        };
        let departure = self.departure(rider.id, world, route).drop_motion();
        self.depart(global, departure);
        false
    }

    /// The second half: the entity `id` leaves this world with its stored data, and `riders`
    /// ([`Self::unseat`]) with it (players taken out like by their own teleport), to ride again
    /// in `target`.
    pub(super) fn copy_stack(
        &mut self,
        global: &Global,
        id: EntityId,
        target: WorldId,
        route: Route,
        riders: Vec<Rider>,
    ) -> Option<EntityTraveller> {
        let entity = self.level.entities.store.get(id)?;
        let (width, height) = size(&entity.aabb());
        let mut nbt = self.level.save_entity(id)?;
        nbt.remove("Passengers");
        let cooldown = self
            .level
            .entities
            .kinds_of(id)
            .and_then(|p| p.portals.get(&id))
            .map_or(0, |p| p.cooldown);
        let mut passengers = Vec::new();
        let mut players = Vec::new();
        for rider in riders {
            if self.level.entities.player(rider.id).is_some() {
                players.extend(self.take_rider(global, &rider, target));
            } else if let Some(mut tag) = self.level.save_entity(rider.id) {
                tag.remove("Passengers");
                self.level
                    .with_lent_entities(|level, ents| ents.despawn_moved(Some(level), rider.id));
                passengers.push((tag, Some(rider.mount)));
            }
        }
        self.level
            .with_lent_entities(|level, ents| ents.despawn_moved(Some(level), id));
        Some(EntityTraveller {
            _transit: global
                .world
                .level
                .writer()
                .journal()
                .map(|j| j.travelling(self.id.0, target.0)),
            home: None,
            nbt,
            width,
            height,
            cooldown,
            route,
            passengers,
            riders: players,
        })
    }

    /// Takes a player riding along with a vehicle to `target`.
    fn take_rider(
        &mut self,
        global: &Global,
        rider: &Rider,
        target: WorldId,
    ) -> Option<super::Traveller> {
        // Its own landing is set once the vehicle's is known (`calculatePassengerTransition`).
        let route = Route::Command {
            pos: Vec3::ZERO,
            y_rot: 0.0,
            x_rot: 0.0,
            relatives: 0,
        };
        let mut player = self.take_player(None, rider.id, route)?;
        player.mount = Some(rider.mount);
        player.landing = rider.landing;
        if rider.landing.is_some() {
            // `withVelocity(ZERO)`.
            player.velocity = Vec3::ZERO;
        }
        global.roster.players.set_world(Uuid(player.uuid), target);
        Some(player)
    }
}
