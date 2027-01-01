//! Armor stands at rest ([`crate::resting`]): one that hangs without gravity or stands on flat
//! ground does the same nothing in every tick until a block around it or the stand changes. Then a
//! tick only counts.
//!
//! Nothing tells that a stand changed (commands, plugins, damage and pistons write where they
//! like), so every tick at rest asks for all of it ([`is_calm`]): with these values a whole tick
//! ends with the same ones.

use soulshale_base::{Vec3, jcast};
use soulshale_data::block::ids as blocks;
use soulshale_data::entity::ids;
use soulshale_world::entity::{EntityFlags, EntityId, KindSet};

use super::{Kind, MobData, Tick};
use crate::actions::{ArmorStand as _, Game};
use crate::gameplay_actions::{action, kind_of};
use crate::hooks::EventKind;
use crate::item::EquipmentSlot;
use crate::resting::{self, same};
use crate::state::motion::FluidContact;
use crate::state::{Entities, Level};

/// What [`super::living`] pushes off an armor stand.
const MINECARTS: KindSet = KindSet::of(&[ids::MINECART]);

/// The downward speed of a stand on the ground after each tick: the fall the ground stopped starts
/// again (`LivingEntity.travelInAir`).
fn falling(m: &MobData) -> f64 {
    let drag = super::living::modified_friction(0.98, jcast::d2f(m.attrs.air_drag_modifier));
    (0.0 - m.attrs.gravity) * f64::from(drag)
}

/// What `aiStep` makes of a speed nothing else changes: tiny ones end.
fn without_tiny(v: Vec3) -> Vec3 {
    let cut = |v: f64| if v.abs() < 0.003 { 0.0 } else { v };
    Vec3::new(cut(v.x), cut(v.y), cut(v.z))
}

/// Whether nothing the stand wears acts in its tick.
fn wears_nothing_special(m: &MobData) -> bool {
    m.location.is_none()
        && EquipmentSlot::ALL.iter().all(|&slot| {
            let stack = m.equipment.get(slot);
            stack.is_empty()
                || stack.item != soulshale_data::item::ids::COMPASS.0
                    && crate::item::enchantments(stack).is_empty()
        })
}

/// Whether all timers of the stand ran out and nothing acts on it.
fn is_idle(m: &MobData) -> bool {
    m.health > 0.0
        && m.health <= jcast::d2f(m.attrs.max_health)
        && !(m.dead || m.removed || m.jumping)
        && !(m.in_powder_snow || m.was_in_powder_snow)
        && m.air == crate::mob_kind::default_max_air(ids::ARMOR_STAND)
        && m.fire_ticks <= 0
        && m.fluids == FluidContact::default()
        && m.fall_distance.to_bits() == 0
        && same(m.stuck_speed, Vec3::ZERO)
        && [m.xxa, m.yya, m.zza].iter().all(|v| v.to_bits() == 0)
        && [
            m.invulnerable_time,
            m.hurt_time,
            m.damage_cooldown,
            m.ticks_frozen,
            m.boarding_cooldown,
            m.no_jump_delay,
            m.last_hurt_by_player_time,
            i32::from(m.extinguish_sound_cooldown),
        ] == [0; 8]
        && m.last_hurt_by_player.is_none()
        && m.last_hurt_mob.is_none()
        && m.last_hurt_by_mob.is_none()
        && m.plugin_use.is_none()
        && m.pending_leash.is_none()
        && m.effects.is_settled()
}

/// Whether a whole tick of the armor stand `id` changes nothing but its tick count, apart from
/// what the blocks do ([`super::around::Around::still`]). `ents` are the level's, lent out of it.
fn is_calm(level: &Level, ents: &Entities, id: EntityId) -> bool {
    let (Some(e), Some(m)) = (ents.store.get(id), ents.mob(id)) else {
        return false;
    };
    let (pos, v, flags, yaw) = (e.pos(), e.velocity(), e.flags(), e.rot().y_rot);
    let no_gravity = flags.contains(EntityFlags::NO_GRAVITY);
    let steady = if Game::stand_moves(m, no_gravity) {
        flags.contains(EntityFlags::ON_GROUND)
            && m.around.flat
            && same(v, Vec3::new(0.0, falling(m), 0.0))
            && !resting::near_border(level, pos)
    } else {
        same(v, without_tiny(v))
    };
    let body = e.aabb();
    steady
        && m.last_known_pos.is_some_and(|p| same(p, pos))
        && same(m.known_speed, Vec3::ZERO)
        && m.last_pos == soulshale_base::BlockPos::containing(pos.x, pos.y, pos.z)
        && m.y_body_rot.to_bits() == yaw.to_bits()
        && flags.contains(EntityFlags::SPEED_INSTANCE)
        && ![
            EntityFlags::ON_FIRE,
            EntityFlags::SPRINTING,
            EntityFlags::FREEZE_LOCKED,
        ]
        .iter()
        .any(|&f| flags.contains(f))
        && is_idle(m)
        && wears_nothing_special(m)
        && super::around::still_quiet(level, m, &body)
        && !level.settings.void_damage.reaches(pos.y, level.min_y())
        && ents.vehicle_of(id).is_none()
        && ents.passengers_of(id).is_empty()
        && !ents.is_leashed(id)
        && ents.paper(id).is_none()
        && ents.npc(id).is_none()
        && !ents.kinds.stuck_arrows.contains_key(&id)
        && ents.hooks_for(EventKind::EquipmentChange).is_none()
        && ents.hooks_for(kind_of(action::INSIDE_BLOCK)).is_none()
}

/// The tick of an armor stand at rest if nothing changed since; false when it must run whole
/// ([`super::tick`], then the portals on its way). `ents` are the level's, lent out of it.
#[inline]
pub fn tick_resting_stand(level: &Level, ents: &mut Entities, id: EntityId) -> bool {
    if !ents
        .mob(id)
        .is_some_and(|m| m.around.still && m.kind == Kind::ArmorStand)
        || !is_calm(level, ents, id)
    {
        return false;
    }
    let Some((pos, body, v)) = ents
        .store
        .get(id)
        .map(|e| (e.pos(), e.aabb(), e.velocity()))
    else {
        return false;
    };
    // A boat, shulker or happy ghast in the way of its fall.
    let mut solid = Vec::new();
    let area = body.expand_towards(v.x, v.y, v.z);
    crate::block::piston::solid_entity_boxes(ents, id, area, &mut solid);
    if !solid.is_empty() {
        return false;
    }
    resting::note_reads(level, pos);
    if let Some(m) = ents.mob_mut(id) {
        m.tick_count += 1;
    }
    if ents.store.has_any_of(&MINECARTS) {
        Game::push_minecarts(level, ents, id);
    }
    true
}

/// What a whole tick of a stand starts from ([`Before::after`]).
pub(super) struct Before(Option<(EntityFlags, usize, usize)>);

impl Before {
    /// Before the tick of a mob.
    #[inline]
    pub(super) fn of(t: &Tick<'_, '_>) -> Before {
        if t.mob_ref().kind != Kind::ArmorStand || !is_calm(t.level, t.ents, t.id) {
            return Before(None);
        }
        Before(Some((
            t.core().flags(),
            t.env.out.len(),
            t.cx.actions.len(),
        )))
    }

    /// After it: when the tick did nothing, the next ones are [`tick_resting_stand`].
    #[inline]
    pub(super) fn after(self, t: &mut Tick<'_, '_>) {
        let Some((flags, effects, actions)) = self.0 else {
            return;
        };
        if !t.exists()
            || t.core().flags() != flags
            || t.env.out.len() != effects
            || t.cx.actions.len() != actions
            // `updateControlFlags` runs every 5th tick.
            || t.mob_ref().tick_count % 5 != 0
            || !is_calm(t.level, t.ents, t.id)
        {
            return;
        }
        let (pos, body) = (t.pos(), t.aabb());
        // Blocks that act on who stands on them, moving pistons and portals, and a stand that
        // keeps the tickets of several chunks.
        let on = soulshale_base::BlockPos::containing(pos.x, pos.y - 0.2, pos.z);
        let block = t.level.block(on).block();
        let acts = block == blocks::MAGMA_BLOCK
            || block == blocks::SLIME_BLOCK
            || crate::block::contact::has_step_on(block);
        if !acts && resting::mark(t.level, pos, body) != 0 {
            t.mob().around.still = true;
        }
    }
}

/// Whether the next tick of an armor stand may be one at rest.
pub fn is_still(m: &MobData) -> bool {
    m.around.still
}

/// Lets a mob ask for the blocks around it again: its next tick runs whole.
pub fn forget_blocks_around(m: &mut MobData) {
    m.around = crate::state::around::Around::default();
}
