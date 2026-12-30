//! Finalizing spawned mobs and adding them to the level.

use super::super::fam::{ExtraMob, GroupData, Relation, SpawnContext, SpawnReason};
use super::super::kinds::{self, FarmClimate, Kind};
use super::super::nearby::NearbyPlayers;
use super::super::{Environment, MobData};
use super::SpawnTable;
use crate::rules::Difficulty;
use crate::spawn_data::INSTALLED;
use crate::state::{Entities, Level};
use soulshale_base::random::LegacyRandom;
use soulshale_base::{BlockPos, ChunkPos, Vec3};
use soulshale_world::entity::{EntityId, Rotation};

/// Runs `f` with the level and its random taken out of it (`finalizeSpawn` reads the level
/// and draws from its random).
pub fn with_level_random<R>(
    level: &mut Level,
    f: impl FnOnce(&Level, &mut LegacyRandom) -> R,
) -> R {
    let mut random = std::mem::replace(level.random(), LegacyRandom::new(0));
    let out = f(level, &mut random);
    *level.random() = random;
    out
}

/// Builds the spawn context at `pos` and runs `finalizeSpawn`; returns the mobs that spawn
/// with it (jockeys).
#[allow(clippy::too_many_arguments, reason = "split borrows of world state")]
pub fn finalize(
    level: &Level,
    table: Option<&SpawnTable>,
    env: &Environment,
    mob: &mut MobData,
    pos: BlockPos,
    difficulty: Difficulty,
    group_index: u32,
    reason: SpawnReason,
    random: &mut LegacyRandom,
) -> Vec<ExtraMob> {
    let mut group = GroupData::None;
    finalize_in_group(
        level,
        table,
        env,
        mob,
        pos,
        difficulty,
        group_index,
        &mut group,
        reason,
        random,
    )
}

/// [`finalize`] of a member of a spawn group: `group` is the `SpawnGroupData` the earlier
/// members left and is updated for the next one.
#[allow(clippy::too_many_arguments, reason = "split borrows of world state")]
pub fn finalize_in_group(
    level: &Level,
    table: Option<&SpawnTable>,
    env: &Environment,
    mob: &mut MobData,
    pos: BlockPos,
    difficulty: Difficulty,
    group_index: u32,
    group: &mut GroupData,
    reason: SpawnReason,
    random: &mut LegacyRandom,
) -> Vec<ExtraMob> {
    // Spawner blocks and placed structures have no table at hand.
    // `&***t` fits both kinds of snapshot: a shared reference and an `Arc`.
    let installed = table.is_none().then(|| INSTALLED.get()).flatten();
    let biome = table
        .or(installed.as_ref().map(|t| &***t))
        .and_then(|t| t.biome(level.biome(pos)));
    // `level.getCurrentDifficultyAt(mob.blockPosition())`.
    let instance = crate::level::difficulty::DifficultyInstance {
        base: difficulty,
        ..crate::level::difficulty::at(level, pos)
    };
    let mut ctx = SpawnContext {
        seeds: level.seeds.clone(),
        difficulty,
        special_multiplier: instance.special_multiplier(),
        effective_difficulty: instance.effective,
        climate: biome.map_or(FarmClimate::Temperate, |b| b.climate),
        group_index,
        group: *group,
        reason,
        biome,
        pos,
        level: Some(level),
        site: None,
        site_dimension: None,
        site_game_time: 0,
        env: *env,
        extra: Vec::new(),
        ride: None,
        near: None,
    };
    kinds::finalize_spawn(level.game_data(), mob, &mut ctx, random);
    *group = ctx.group;
    ctx.take_extra()
}

/// `finalizeSpawn` of a single mob standing `at`, with the entities `ents` around it (they may
/// be taken out of `level`); returns the mobs that spawn with it.
pub fn finalize_at(
    level: &Level,
    ents: &Entities,
    mob: &mut MobData,
    at: Vec3,
    reason: SpawnReason,
    random: &mut LegacyRandom,
) -> Vec<ExtraMob> {
    let pos = BlockPos::containing(at.x, at.y, at.z);
    let installed = INSTALLED.get();
    let biome = installed.as_ref().and_then(|t| t.biome(level.biome(pos)));
    let mut ctx = SpawnContext {
        climate: biome.map_or(FarmClimate::Temperate, |b| b.climate),
        biome,
        near: Some((ents, at)),
        ..SpawnContext::at(level, pos, reason)
    };
    kinds::finalize_spawn(level.game_data(), mob, &mut ctx, random);
    ctx.take_extra()
}

/// Adds a finished mob and the mobs spawned with it (`addFreshEntityWithPassengers`) for
/// `reason`. A plugin may cancel the spawn ([`Entities::spawned`](crate::state::Entities::spawned)):
/// the returned mob is then gone and nothing spawns with it.
pub fn add_mob_with(
    level: &mut Level,
    mob: MobData,
    pos: Vec3,
    y_rot: f32,
    extra: Vec<ExtraMob>,
    reason: SpawnReason,
) -> EntityId {
    add_mob_with_code(level, mob, pos, y_rot, extra, reason.code(), |_, _| {})
}

/// The head and body yaw of a mob the natural spawner places (`snapTo` turns only the body's
/// yaw): the head keeps the constructor's yaw, the body none.
pub(super) fn natural_look(seed: i64) -> (f32, f32) {
    (super::super::constructor_y_rot(seed), 0.0)
}

/// [`add_mob_with`] for a mob whose head and body yaw (`look`) are not its yaw.
pub(crate) fn add_mob_looking(
    level: &mut Level,
    mob: MobData,
    pos: Vec3,
    (y_rot, look): (f32, (f32, f32)),
    extra: Vec<ExtraMob>,
    reason: SpawnReason,
) -> EntityId {
    add_mob_with_look(
        level,
        mob,
        pos,
        (y_rot, look),
        extra,
        reason.code(),
        |_, _| {},
    )
}

/// [`add_mob_with`] with the plugins' `crate::hooks::codes::spawn_reason` (riders: `JOCKEY`).
pub(super) fn add_mob_with_code(
    level: &mut Level,
    mob: MobData,
    pos: Vec3,
    y_rot: f32,
    extra: Vec<ExtraMob>,
    reason: u32,
    loaded: impl FnOnce(&mut Level, EntityId),
) -> EntityId {
    add_mob_with_look(
        level,
        mob,
        pos,
        (y_rot, (y_rot, y_rot)),
        extra,
        reason,
        loaded,
    )
}

/// Adds the mob, runs `loaded` on it before it is added fresh (`addFreshEntity`: its spawn
/// event and pairing see what `loaded` set), then the mobs spawned with it.
fn add_mob_with_look(
    level: &mut Level,
    mob: MobData,
    pos: Vec3,
    (y_rot, (head, body)): (f32, (f32, f32)),
    extra: Vec<ExtraMob>,
    reason: u32,
    loaded: impl FnOnce(&mut Level, EntityId),
) -> EntityId {
    let id = add_mob_raw_looking(level, mob, pos, y_rot, head, body);
    loaded(level, id);
    level.spawned(id, reason, 0);
    if !extra.is_empty() && level.entities.store.contains(id) {
        add_extra(level, id, pos, y_rot, extra, reason);
    }
    id
}

/// The rotation and body yaw of a mob spawned with another one of yaw `y_rot`: `snapTo` turns
/// only its yaw, head and body keep the constructor's. A camel husk is only moved (`setPos`)
/// and keeps the constructor's yaw too. A mob of chunk generation is saved with its chunk, and
/// `Entity.load` turns head and body to the yaw.
pub(crate) fn extra_rotation(mob: &MobData, y_rot: f32, generated: bool) -> (Rotation, f32) {
    let own = mob.constructor_y_rot;
    let (y_rot, y_head_rot, body) = if generated {
        (y_rot, y_rot, y_rot)
    } else if mob.kind == Kind::CamelHusk {
        (own, own, 0.0)
    } else {
        (y_rot, own, 0.0)
    };
    let rot = Rotation {
        y_rot,
        x_rot: 0.0,
        y_head_rot,
    };
    (rot, body)
}

/// `startRiding` of mobs that spawn together, if no plugin removed one of them.
pub(crate) fn mount_spawned(ents: &mut Entities, passenger: EntityId, vehicle: EntityId) {
    if !ents.store.contains(passenger) || !ents.store.contains(vehicle) {
        return;
    }
    ents.add_passenger(passenger, vehicle, false);
    super::super::fam::mount::look_along_horse(ents, passenger, vehicle);
}

/// `Zombie.finalizeSpawn` on a free chicken: `chicken.setChickenJockey(true)`, then riding it.
pub(crate) fn mount_existing(ents: &mut Entities, id: EntityId, vehicle: EntityId) {
    if let Some(c) = ents.mob_mut(vehicle)
        && c.kind == Kind::Chicken
    {
        super::super::fam::classic::chicken_mut(c).jockey = true;
    }
    mount_spawned(ents, id, vehicle);
}

/// Adds the mobs spawned with the mob `id` (its riders, vehicles and companions).
pub(crate) fn add_extra(
    level: &mut Level,
    id: EntityId,
    pos: Vec3,
    y_rot: f32,
    extra: Vec<ExtraMob>,
    reason: u32,
) {
    let parent = level.entities.store.get(id).map_or(0, |e| e.uuid());
    let generated = reason == SpawnReason::ChunkGeneration.code();
    let mut spawned = Vec::with_capacity(extra.len());
    for e in extra {
        if let Relation::Existing(vehicle) = e.relation {
            mount_existing(&mut level.entities, id, vehicle);
            spawned.push(vehicle);
            continue;
        }
        let rides = !matches!(e.relation, Relation::Beside);
        let (rot, body) = extra_rotation(&e.mob, y_rot, generated);
        let other = add_mob_raw_looking(
            level,
            e.mob,
            pos + e.offset,
            rot.y_rot,
            rot.y_head_rot,
            body,
        );
        spawned.push(other);
        match e.relation {
            Relation::RidesExtra(i) => {
                if let Some(&vehicle) = spawned.get(i) {
                    mount_spawned(&mut level.entities, other, vehicle);
                }
            }
            Relation::RidesIt => mount_spawned(&mut level.entities, other, id),
            Relation::CarriesIt => mount_spawned(&mut level.entities, id, other),
            Relation::Beside | Relation::Existing(_) => {}
        }
        let reason = if rides {
            crate::hooks::codes::spawn_reason::JOCKEY
        } else {
            reason
        };
        level.spawned(other, reason, parent);
    }
}

/// Adds a finished mob to the level (`addFreshEntity`) for `reason`; a plugin may cancel it
/// (the returned mob is then gone).
pub fn add_mob(
    level: &mut Level,
    mob: MobData,
    pos: Vec3,
    y_rot: f32,
    reason: SpawnReason,
) -> EntityId {
    let id = add_mob_raw(level, mob, pos, y_rot);
    level.spawned(id, reason.code(), 0);
    id
}

fn add_mob_raw(level: &mut Level, mob: MobData, pos: Vec3, y_rot: f32) -> EntityId {
    add_mob_raw_looking(level, mob, pos, y_rot, y_rot, y_rot)
}

fn add_mob_raw_looking(
    level: &mut Level,
    mut mob: MobData,
    pos: Vec3,
    y_rot: f32,
    head: f32,
    body: f32,
) -> EntityId {
    let uuid = crate::seeds::new_uuid(&level.seeds);
    mob.y_body_rot = body;
    let rot = Rotation {
        y_rot,
        x_rot: 0.0,
        y_head_rot: head,
    };
    let network_ids = std::sync::Arc::clone(level.network_ids_arc());
    let id = super::super::make(&mut level.entities, &network_ids, uuid, pos, rot, mob);
    level.added(id);
    id
}

/// The players around the chunk of the last position of a spawn attempt
/// ([`NearbyPlayers::around`]): its positions mostly stay in one chunk.
#[derive(Default)]
pub(super) struct AroundMemo<'a> {
    last: Option<(ChunkPos, &'a [u32])>,
}

impl<'a> AroundMemo<'a> {
    #[inline]
    pub(super) fn get(&mut self, nearby: &'a NearbyPlayers, pos: BlockPos) -> &'a [u32] {
        let chunk = pos.chunk();
        match self.last {
            Some((c, around)) if c == chunk => around,
            _ => {
                let around = nearby.around(chunk);
                self.last = Some((chunk, around));
                around
            }
        }
    }
}

/// The last few answers of `canSpawnEntitiesInChunk` in one spawn attempt: its positions stay
/// within a few chunks, and nothing that decides it changes while the attempt reads.
#[derive(Default)]
pub(super) struct TickingMemo {
    entries: [Option<(ChunkPos, bool)>; 4],
    next: usize,
}

impl TickingMemo {
    pub(super) fn get(&mut self, chunk: ChunkPos, compute: impl FnOnce() -> bool) -> bool {
        if let Some((_, v)) = self.entries.iter().flatten().find(|e| e.0 == chunk) {
            return *v;
        }
        let v = compute();
        self.entries[self.next] = Some((chunk, v));
        self.next = (self.next + 1) % self.entries.len();
        v
    }
}
