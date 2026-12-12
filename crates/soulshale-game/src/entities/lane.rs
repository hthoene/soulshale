//! Lane rounds of [`Entities`]: [`Entities::begin_lanes`] gives each lane its cells'
//! partitions (core rows, kind data and side state) as entities of its own, so that lanes tick
//! them with the same code as the world's entities, which tick at the same time as the main
//! lane; [`Entities::end_lanes`] puts them back (see
//! `soulshale_world::entity::EntityStore::begin_lanes`, which keeps ids, the tick order and
//! the core indexes exact).
//!
//! Every field of [`Entities`] has one rule for a round, spelled out by the exhaustive
//! destructuring in [`Entities::lend_lane`] and [`Entities::take_back`]:
//!
//! - *copied* (read-only in the lanes): the settings, the times, the players by UUID, the
//!   plugin hooks, the players of other worlds, and what every runner may read of the players
//!   ([`PlayerFact`]); a lane holds no player data (a lookup of it is an escape);
//! - *split*: the store and the kind partitions of the lane's cells, and the POI of their
//!   chunks (`crate::poi::PoiManager::begin_lanes`);
//! - *logged in walk order*: the kind row orders, and the output lists (destroyed entities,
//!   effect flags, equipment updates, spawned projectiles, gone NPCs), each with the unit that
//!   made each entry ([`soulshale_base::order::Runs`]);
//! - *united at the end*: the network id index (unique keys, never iterated) and the
//!   waypoint sets (read sorted);
//! - *the main lane's only*: riding, leashes, NPCs, plugin goals, raids and the departed
//!   players. A lane holds none of them; the planner keeps every entity linked through them
//!   ([`Entities::linked_entities`]) and every cell near a raid in the main lane. A lane's
//!   raids know where the world's are, so that a lookup that should find one escapes.

use std::sync::Arc;

use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_base::order::{Runs, merge_runs};
use soulshale_config::GameMode;
use soulshale_data::entity::{EntityTypeId, ids};
use soulshale_world::entity::{EntityId, Removed};

use super::part::KindStore;
use super::{Entities, KindPart};

/// A change of a kind row order in a round: an entity of a kind appended (`true`) or removed.
type KindOp = (EntityId, EntityTypeId, bool);

/// What every runner of a round may read of a player: Vanilla's player queries filter by it
/// (`getNearestPlayer` skips spectators; Paper's `affectsSpawning`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerFact {
    /// The game mode.
    pub game_mode: GameMode,
    /// Whether the player counts for mob spawning and despawning.
    pub affects_spawning: bool,
}

/// What one runner of a round keeps aside until the end of the round.
#[derive(Debug, Default)]
pub(crate) struct KindRound {
    /// A lane's world partition of each of its partitions (its cells'; the players' copy has
    /// none); empty for the main lane.
    world_parts: Vec<u32>,
    kind_ops: Vec<KindOp>,
    kind_runs: Runs,
    /// Network ids a lane gave up that the world's index has (its entities from before the
    /// round).
    network_gone: Vec<Removed>,
    /// The output lists the main lane had at the start (the round's entries follow them).
    before: Outputs,
    runs: OutputRuns,
    /// What the runners may read of the players.
    players: Arc<FxHashMap<EntityId, PlayerFact>>,
    lane: bool,
}

/// The output lists of [`Entities`] that the runners of a round fill.
#[derive(Debug, Default)]
struct Outputs {
    effect_flags: Vec<EntityId>,
    npcs_gone: Vec<u128>,
    destroyed: Vec<u128>,
    equipment_updates: Vec<EntityId>,
    projectile_spawned: Vec<(EntityId, crate::item::ItemStack)>,
}

#[derive(Debug, Default)]
struct OutputRuns {
    effect_flags: Runs,
    npcs_gone: Runs,
    destroyed: Runs,
    equipment_updates: Runs,
    projectile_spawned: Runs,
}

impl Entities {
    /// Starts a lane round (see `EntityStore::begin_lanes`): one [`Entities`] per lane with
    /// its cells' partitions, this one as the main lane with everything else. Each lane needs
    /// [`Self::fill_lane_rows`] on its own thread first; mark every unit's end with
    /// [`Self::mark_unit`]. `None` (nothing changes) unless partitioned with valid lanes.
    pub fn begin_lanes(&mut self, lanes: &[Vec<(i32, i32)>]) -> Option<Vec<Entities>> {
        self.kind_orders.as_ref()?;
        let stores = self.store.begin_lanes(lanes)?;
        let pois = self.poi.begin_lanes(lanes);
        self.sync_parts();
        let players: Arc<FxHashMap<EntityId, PlayerFact>> = Arc::new(
            self.all_players()
                .map(|(id, p)| (id, self.fact_of(id, p)))
                .collect(),
        );
        let before = Outputs {
            effect_flags: std::mem::take(&mut self.effect_flags),
            npcs_gone: std::mem::take(&mut self.npcs_gone),
            destroyed: std::mem::take(&mut self.destroyed),
            equipment_updates: std::mem::take(&mut self.equipment_updates),
            projectile_spawned: std::mem::take(&mut self.projectile_spawned),
        };
        let lanes = stores
            .into_iter()
            .zip(pois)
            .map(|(store, poi)| self.lend_lane(store, poi, &players))
            .collect();
        self.round = Some(Box::new(KindRound {
            before,
            players,
            ..KindRound::default()
        }));
        Some(lanes)
    }

    /// The entities of one lane around its store.
    fn lend_lane(
        &mut self,
        store: soulshale_world::entity::EntityStore,
        poi: crate::poi::PoiManager,
        players: &Arc<FxHashMap<EntityId, PlayerFact>>,
    ) -> Entities {
        let world_parts = store.lane_world_parts().to_vec();
        let mut parts: Vec<KindPart> = world_parts
            .iter()
            .map(|&p| std::mem::take(&mut self.parts[p as usize]))
            .collect();
        // The players' copy holds no player data.
        parts.resize_with(store.parts().len(), KindPart::default);
        let Entities {
            minecart_improvements,
            item_obfuscation,
            game_time,
            day_time,
            store: _,
            parts: _,
            by_network_id: _,
            npcs: _,
            waypoint_mobs: _,
            waypoint_retrack: _,
            effect_flags: _,
            npcs_gone: _,
            orb_cause: _,
            destroyed: _,
            players_by_uuid,
            departed: _,
            poi: _,
            raids,
            equipment_updates: _,
            projectile_spawned: _,
            hooks,
            elsewhere,
            riding: _,
            leashes: _,
            plugin_goals: _,
            kind_orders: _,
            rehome_scratch: _,
            round: _,
        } = self;
        Entities {
            minecart_improvements: *minecart_improvements,
            item_obfuscation: *item_obfuscation,
            game_time: *game_time,
            day_time: *day_time,
            store,
            parts,
            players_by_uuid: players_by_uuid.clone(),
            poi,
            raids: raids.lend(),
            hooks: hooks.clone(),
            elsewhere: elsewhere.clone(),
            round: Some(Box::new(KindRound {
                world_parts,
                players: Arc::clone(players),
                lane: true,
                ..KindRound::default()
            })),
            ..Entities::default()
        }
    }

    /// Makes a lane's slot table (on the lane's thread, before its first use).
    pub fn fill_lane_rows(&mut self) {
        self.store.fill_lane_rows();
    }

    /// The unit at `position` of the round ended: the logs note what it added.
    pub fn mark_unit(&mut self, position: u64) {
        self.store.mark_unit(position);
        let Some(round) = &mut self.round else {
            return;
        };
        round.kind_runs.mark(position, round.kind_ops.len());
        let runs = &mut round.runs;
        runs.effect_flags.mark(position, self.effect_flags.len());
        runs.npcs_gone.mark(position, self.npcs_gone.len());
        runs.destroyed.mark(position, self.destroyed.len());
        runs.equipment_updates
            .mark(position, self.equipment_updates.len());
        runs.projectile_spawned
            .mark(position, self.projectile_spawned.len());
    }

    /// Ends the round: the lanes' partitions come back, then the logs of all runners are
    /// applied in walk order. Returns the escapes of all runners.
    pub fn end_lanes(&mut self, lanes: Vec<Entities>) -> u32 {
        let Some(round) = self.round.take() else {
            return 0;
        };
        let mut stores = Vec::with_capacity(lanes.len());
        let mut rounds = Vec::with_capacity(lanes.len() + 1);
        let mut outputs = Vec::with_capacity(lanes.len() + 1);
        let own = self.take_outputs();
        let mut escapes = 0;
        let mut pois = Vec::with_capacity(lanes.len());
        for lane in lanes {
            let (store, poi, round, out, lane_escapes) = self.take_back(lane);
            escapes += lane_escapes;
            pois.push(poi);
            stores.push(store);
            rounds.push(round);
            outputs.push(out);
        }
        escapes += self.store.end_lanes(stores);
        escapes += self.poi.end_lanes(pois);
        let KindRound {
            world_parts: _,
            kind_ops,
            kind_runs,
            network_gone: _,
            before,
            runs,
            players: _,
            lane: _,
        } = *round;
        let mut all = vec![(own, runs)];
        let mut ops = vec![(kind_ops, kind_runs)];
        for (round, out) in rounds.into_iter().zip(outputs) {
            for removed in &round.network_gone {
                self.forget_network_id(removed);
            }
            all.push((out, round.runs));
            ops.push((round.kind_ops, round.kind_runs));
        }
        self.replay_kind_ops(ops);
        self.merge_outputs(before, all);
        escapes
    }

    /// Puts one lane's partitions back and unites its indexes; returns its store and POI, its
    /// round and its outputs for the ordered merge, and its escapes.
    fn take_back(
        &mut self,
        lane: Entities,
    ) -> (
        soulshale_world::entity::EntityStore,
        crate::poi::PoiManager,
        KindRound,
        Outputs,
        u32,
    ) {
        let Entities {
            minecart_improvements: _,
            item_obfuscation: _,
            game_time: _,
            day_time: _,
            store,
            parts,
            by_network_id,
            npcs,
            waypoint_mobs,
            waypoint_retrack,
            effect_flags,
            npcs_gone,
            orb_cause: _,
            destroyed,
            players_by_uuid: _,
            departed,
            poi,
            raids,
            equipment_updates,
            projectile_spawned,
            hooks: _,
            elsewhere: _,
            riding,
            leashes,
            plugin_goals,
            kind_orders: _,
            rehome_scratch: _,
            round,
        } = lane;
        let round = round.map(|r| *r).unwrap_or_default();
        for (part, &p) in parts.into_iter().zip(&round.world_parts) {
            self.parts[p as usize] = part;
        }
        self.by_network_id.extend(by_network_id);
        self.waypoint_mobs.extend(waypoint_mobs);
        self.waypoint_retrack.extend(waypoint_retrack);
        // What only the main lane holds must stay empty in a lane: anything there is an
        // entity the planner should have kept in the main lane.
        let strays = u32::from(!npcs.is_empty())
            + u32::from(!departed.is_empty())
            + u32::from(!riding.is_empty())
            + u32::from(!leashes.is_empty())
            + u32::from(!plugin_goals.is_empty())
            + raids.lent_escapes();
        let out = Outputs {
            effect_flags,
            npcs_gone,
            destroyed,
            equipment_updates,
            projectile_spawned,
        };
        (store, poi, round, out, strays)
    }

    /// The output lists of the round so far, taken.
    fn take_outputs(&mut self) -> Outputs {
        Outputs {
            effect_flags: std::mem::take(&mut self.effect_flags),
            npcs_gone: std::mem::take(&mut self.npcs_gone),
            destroyed: std::mem::take(&mut self.destroyed),
            equipment_updates: std::mem::take(&mut self.equipment_updates),
            projectile_spawned: std::mem::take(&mut self.projectile_spawned),
        }
    }

    /// The output lists: what they held at the start, then every runner's entries in walk
    /// order.
    fn merge_outputs(&mut self, before: Outputs, all: Vec<(Outputs, OutputRuns)>) {
        let Outputs {
            effect_flags,
            npcs_gone,
            destroyed,
            equipment_updates,
            projectile_spawned,
        } = before;
        self.effect_flags = effect_flags;
        self.npcs_gone = npcs_gone;
        self.destroyed = destroyed;
        self.equipment_updates = equipment_updates;
        self.projectile_spawned = projectile_spawned;
        let mut lists = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut runs = Vec::with_capacity(all.len());
        for (out, r) in all {
            lists.0.push(out.effect_flags);
            lists.1.push(out.npcs_gone);
            lists.2.push(out.destroyed);
            lists.3.push(out.equipment_updates);
            lists.4.push(out.projectile_spawned);
            runs.push(r);
        }
        merge_runs(
            &mut self.effect_flags,
            lists
                .0
                .into_iter()
                .zip(runs.iter().map(|r| &r.effect_flags))
                .collect(),
        );
        merge_runs(
            &mut self.npcs_gone,
            lists
                .1
                .into_iter()
                .zip(runs.iter().map(|r| &r.npcs_gone))
                .collect(),
        );
        merge_runs(
            &mut self.destroyed,
            lists
                .2
                .into_iter()
                .zip(runs.iter().map(|r| &r.destroyed))
                .collect(),
        );
        merge_runs(
            &mut self.equipment_updates,
            lists
                .3
                .into_iter()
                .zip(runs.iter().map(|r| &r.equipment_updates))
                .collect(),
        );
        merge_runs(
            &mut self.projectile_spawned,
            lists
                .4
                .into_iter()
                .zip(runs.iter().map(|r| &r.projectile_spawned))
                .collect(),
        );
    }

    /// Applies every runner's changes of the kind row orders in walk order.
    fn replay_kind_ops(&mut self, ops: Vec<(Vec<KindOp>, Runs)>) {
        let (lists, runs): (Vec<_>, Vec<_>) = ops.into_iter().unzip();
        let mut merged = Vec::new();
        merge_runs(&mut merged, lists.into_iter().zip(&runs).collect());
        let Some(orders) = &mut self.kind_orders else {
            return;
        };
        for (id, kind, add) in merged {
            if let Some(order) = KindStore::of(kind).and_then(|s| orders.get_mut(s as usize)) {
                if add {
                    order.push(id);
                } else {
                    order.remove(id);
                }
            }
        }
    }

    /// Notes a change of a kind row order in a round; `false` outside rounds.
    pub(super) fn round_kind_op(&mut self, id: EntityId, kind: EntityTypeId, add: bool) -> bool {
        match &mut self.round {
            Some(round) => {
                round.kind_ops.push((id, kind, add));
                true
            }
            None => false,
        }
    }

    /// Takes `removed` out of the network id index; a lane notes the entries of the world's
    /// index for the end of the round.
    pub(super) fn forget_network_id(&mut self, removed: &Removed) {
        let net = removed.network_id.0;
        if self.by_network_id.get(&net) == Some(&removed.id) {
            self.by_network_id.remove(&net);
            if removed.kind == ids::ENDER_DRAGON {
                for i in 1..=8 {
                    self.by_network_id.remove(&net.wrapping_add(i));
                }
            }
        } else if let Some(round) = &mut self.round
            && round.lane
        {
            round.network_gone.push(*removed);
        }
    }

    /// What every runner may read of player `id`; `None` for other entities.
    pub fn player_fact(&self, id: EntityId) -> Option<PlayerFact> {
        match &self.round {
            Some(round) if round.lane => round.players.get(&id).copied(),
            _ => self.player(id).map(|p| self.fact_of(id, p)),
        }
    }

    /// [`Self::player_fact`] of every player of the world.
    pub fn player_facts(&self) -> Box<dyn Iterator<Item = (EntityId, PlayerFact)> + '_> {
        match &self.round {
            Some(round) if round.lane => Box::new(round.players.iter().map(|(&id, &f)| (id, f))),
            _ => Box::new(self.all_players().map(|(id, p)| (id, self.fact_of(id, p)))),
        }
    }

    fn fact_of(&self, id: EntityId, player: &crate::player::PlayerData) -> PlayerFact {
        PlayerFact {
            game_mode: player.game_mode,
            affects_spawning: self.affects_spawning(id),
        }
    }

    /// Whether these are a lane's entities in a round.
    #[inline]
    pub fn is_lane(&self) -> bool {
        self.round.as_ref().is_some_and(|r| r.lane)
    }

    /// Adds to `out` the entities linked beyond themselves through what only the main lane
    /// holds: riders and their vehicles, leashed entities and their holders, NPCs and mobs
    /// with plugin goals. The planner keeps them in the main lane.
    pub fn linked_entities(&self, out: &mut FxHashSet<EntityId>) {
        out.extend(self.riding.vehicle.iter().flat_map(|(&a, &b)| [a, b]));
        out.extend(self.leashes.iter().flat_map(|(&a, &b)| [a, b]));
        out.extend(self.npcs.keys().copied());
        out.extend(self.plugin_goals.mobs());
    }
}
