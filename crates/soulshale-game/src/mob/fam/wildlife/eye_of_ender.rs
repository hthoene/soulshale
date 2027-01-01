//! Eyes of ender (`EnderEyeItem.use`, `EyeOfEnder`): thrown toward the nearest stronghold
//! (`#eye_of_ender_located`), they fly 12 blocks toward it and 8 up at most, and after 80 ticks
//! drop as an item (four in five) or shatter.
//!
//! Kind specific data: `vec` is the target, `ints[0]` is 1 while it has one, `ints[1]` is 1 when
//! it survives (`surviveAfterDeath`).

use crate::actions::{Game, PlayerActions, PlayerUse};
use soulshale_data::names;

use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_base::{BlockPos, Vec3};
use soulshale_block::StateExt;
use soulshale_config::GameMode;
use soulshale_protocol::packets::play::clientbound::SoundSource;
use soulshale_protocol::packets::play::serverbound::Hand;
use soulshale_world::entity::{EntityId, NetworkIds, Rotation};

use crate::item::ItemStack;
use crate::mob::WorldAction;
use crate::mob::missile::{self, MissileData, MissileKind, MissileTick};
use crate::mob::physics::{self, Blocks};
use crate::output::play_sound;
use crate::state::Entities;
use crate::state::Level;
use crate::state::context::Env;
use crate::state::using::Used;

/// `EnderEyeItem.use`: nothing when the player looks at an end portal frame (the frame is
/// filled by `useOn`), else the eye flies toward the nearest stronghold, if there is one.
/// `dropped`: the player died before and dropped its stack without this eye ([`flying`]).
#[allow(clippy::too_many_arguments, reason = "split borrows of world state")]
pub fn use_item(
    level: &Level,
    ents: &mut Entities,
    env: &mut Env<'_>,
    network_ids: &NetworkIds,
    player: EntityId,
    hand: Hand,
    stack: &mut ItemStack,
    dropped: bool,
) -> Used {
    let Some(e) = ents.store.get(player) else {
        return Used::Pass;
    };
    let (pos, rot, height) = (e.pos(), e.rot(), e.dims().height);
    // `getPlayerPOVHitResult(level, player, Fluid.NONE)`.
    let eye = Vec3::new(
        pos.x,
        pos.y + crate::player_size::player_eye_height(ents, player),
        pos.z,
    );
    // `blockInteractionRange()` with the creative mode modifier.
    let range = ents.player(player).map_or(4.5, |p| {
        Game::interaction_ranges(
            env.data,
            &p.survival.effects.modifiers,
            &p.inventory,
            p.game_mode,
        )
        .0
    });
    let view = missile::direction_from_rotation(rot.x_rot, rot.y_rot, 0.0);
    if let Some((b, _)) = physics::clip(level as &dyn Blocks, eye, eye + view * range)
        && level
            .block(b)
            .is(soulshale_data::block::ids::END_PORTAL_FRAME)
    {
        return Used::Pass;
    }
    // `player.startUsingItem(hand)`: the eye's use duration is 0, so it stays in use until the
    // client releases it or the hand changes.
    Game::start_using(ents, env, player, hand, stack, 0);
    let Some(target) = nearest_stronghold(level, ents, pos) else {
        return Used::Started;
    };
    let mut own = LegacyRandom::new(crate::seeds::new_entity_seed(env.seeds));
    let uuid = crate::seeds::new_uuid(env.seeds);
    let start = Vec3::new(pos.x, pos.y + f64::from(height) * 0.5, pos.z);
    let mut data = MissileData::new(MissileKind::EyeOfEnder);
    *data.item = stack.with_count(1);
    // `signalTo(Vec3.atLowerCornerOf(target))`.
    let to = Vec3::new(
        f64::from(target.x),
        f64::from(target.y),
        f64::from(target.z),
    );
    signal(&mut data, start, to, &mut own);
    data.random_state = own.state();
    // `gameEvent(PROJECTILE_SHOOT, eye.position(), Context.of(player))` before it is added.
    missile::shoot_event(env.out, start, Some(player));
    let spawn = |ents: &mut Entities| {
        missile::spawn(
            level,
            ents,
            network_ids,
            uuid,
            start,
            Vec3::ZERO,
            Rotation::default(),
            data,
        )
    };
    if dropped {
        spawn(ents);
    } else {
        let slot = match hand {
            Hand::MainHand => ents.player(player).map_or(0, |p| p.inventory.selected),
            Hand::OffHand => crate::inventory::OFFHAND,
        };
        let (eye, dropped) = flying(ents, player, slot, spawn);
        let elsewhere = |p: &crate::state::PlayerData| {
            p.game_mode != GameMode::Creative && p.inventory.is_another(slot)
        };
        // A handler took the stack out of the slot, and nothing is taken of it.
        if !dropped
            && ents.player(player).is_some_and(elsewhere)
            && let Some(d) = ents.missile_mut(eye)
        {
            d.ints[1] = 0;
        }
    }
    let pitch = 0.33 + env.random.next_float() * (0.5 - 0.33);
    play_sound(
        env.out,
        None,
        pos,
        names::sound_event::ENTITY_ENDER_EYE_LAUNCH,
        SoundSource::Neutral,
        1.0,
        pitch,
        crate::output::sound_seed(env.seeds),
    );
    let creative = ents.player_mut(player).is_some_and(|p| {
        let distance_sqr = {
            let d = Vec3::new(
                f64::from(target.x),
                f64::from(target.y),
                f64::from(target.z),
            ) - Vec3::new(pos.x.floor(), pos.y.floor(), pos.z.floor());
            d.x * d.x + d.z * d.z
        };
        p.advancements
            .trigger(crate::state::advancements::trigger::Event::UsedEnderEye(
                distance_sqr,
            ));
        p.game_mode == GameMode::Creative
    });
    if !creative {
        stack.shrink(1);
        if stack.is_empty() {
            Game::mark_emptied(ents, player);
        }
    }
    if let Some(p) = ents.player_mut(player) {
        p.stats.award(
            crate::stats::Stat::of(crate::stats::StatType::Used, stack.item),
            1,
        );
    }
    Used::SuccessServer
}

/// Runs `f`, which fires events of the eye that flies off from `slot`: also whether `player` died in
/// one and dropped its stack without the eye. On Paper the use takes the eye out of the dropped stack.
pub fn flying<R>(
    ents: &mut Entities,
    player: EntityId,
    slot: usize,
    f: impl FnOnce(&mut Entities) -> R,
) -> (R, bool) {
    let pays = |p: &crate::state::PlayerData| p.game_mode != GameMode::Creative;
    let marked = match ents.player_mut(player).filter(|p| pays(p)) {
        Some(p) => {
            p.inventory.flying = Some(slot);
            true
        }
        None => false,
    };
    let result = f(ents);
    let left = (ents.player_mut(player)).is_some_and(|p| p.inventory.flying.take().is_some());
    (result, marked && !left)
}

/// `signalTo(target)` of an eye at `start`: at most 12 blocks on and 8 up, its life starts
/// over and it rolls whether it drops.
fn signal(d: &mut MissileData, start: Vec3, to: Vec3, own: &mut LegacyRandom) {
    let delta = to - start;
    let horizontal = (delta.x * delta.x + delta.z * delta.z).sqrt();
    d.vec = if horizontal > 12.0 {
        start
            + Vec3::new(
                delta.x / horizontal * 12.0,
                8.0,
                delta.z / horizontal * 12.0,
            )
    } else {
        to
    };
    d.ints[0] = 1;
    d.life = 0;
    d.ints[1] = i32::from(own.next_int_bounded(5) > 0);
}

/// A plugin's `signalTo(target)` on the eye `eye` with its own random; `false` for no eye.
pub fn signal_to(ents: &mut Entities, eye: EntityId, to: Vec3) -> bool {
    let Some(start) = ents.store.get(eye).map(|e| e.pos()) else {
        return false;
    };
    let Some(d) = ents
        .missile_mut(eye)
        .filter(|d| d.kind == MissileKind::EyeOfEnder)
    else {
        return false;
    };
    let mut own = LegacyRandom::from_state(d.random_state);
    signal(d, start, to, &mut own);
    d.random_state = own.state();
    true
}

/// `findNearestMapStructure(#eye_of_ender_located, pos, 100, false)`.
fn nearest_stronghold(level: &Level, ents: &Entities, pos: Vec3) -> Option<BlockPos> {
    crate::level::locate::nearest_named(
        level,
        crate::hooks::HookWorld::split(level, ents),
        &[names::worldgen::structure::STRONGHOLD],
        BlockPos::containing(pos.x, pos.y, pos.z),
        crate::level::locate::MAX_STRUCTURE_SEARCH_RADIUS,
    )
}

/// `EyeOfEnder.tick`.
pub(super) fn tick(t: &mut MissileTick<'_, '_>) {
    let Some(d) = t.ents.missile(t.id).cloned() else {
        return;
    };
    let Some(e) = t.core() else {
        return;
    };
    let (pos, mut v) = (e.pos(), e.velocity());
    let new_pos = pos + v;
    if d.ints[0] != 0 {
        v = update_delta_movement(v, new_pos, d.vec);
    }
    if let Some(mut e) = t.ents.store.get_mut(t.id) {
        e.set_velocity(v);
        e.set_pos(new_pos);
    }
    if d.life <= 80 {
        return;
    }
    play_sound(
        t.env.out,
        None,
        new_pos,
        names::sound_event::ENTITY_ENDER_EYE_DEATH,
        SoundSource::Neutral,
        1.0,
        1.0,
        crate::output::sound_seed(&t.level.seeds),
    );
    if let Some(d) = t.data() {
        d.removed = true;
    }
    if d.ints[1] != 0 {
        // `new ItemEntity(level, x, y, z, item)`: its own random motion, no pickup delay.
        let (uuid, y_rot, velocity, item_random) = crate::seeds::new_item_entity(&t.level.seeds);
        t.env.out.push(crate::output::Effect::DropItem(Box::new(
            crate::output::ItemDrop {
                dropper: None,
                random: item_random,
                uuid,
                pos: new_pos,
                velocity,
                y_rot,
                pickup_delay: 0,
                stack: d.item.clone(),
            },
        )));
    } else {
        t.cx.actions.push(WorldAction::LevelEvent(
            2003,
            BlockPos::containing(new_pos.x, new_pos.y, new_pos.z),
            0,
        ));
    }
}

/// `EyeOfEnder.updateDeltaMovement`.
fn update_delta_movement(old: Vec3, position: Vec3, target: Vec3) -> Vec3 {
    let horizontal = Vec3::new(target.x - position.x, 0.0, target.z - position.z);
    let length = horizontal.length();
    let old_horizontal = (old.x * old.x + old.z * old.z).sqrt();
    let mut speed = old_horizontal + 0.0025 * (length - old_horizontal);
    let mut y = old.y;
    if length < 1.0 {
        speed *= 0.8;
        y *= 0.8;
    }
    let wanted_y = if position.y - old.y < target.y {
        1.0
    } else {
        -1.0
    };
    horizontal * (speed / length) + Vec3::new(0.0, y + (wanted_y - y) * 0.015, 0.0)
}
