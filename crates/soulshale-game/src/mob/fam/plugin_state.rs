//! Mob states plugins read and set (Bukkit's `Tameable.setTamed`, `Axolotl.setPlayingDead`,
//! `Strider.setShivering`, `Spellcaster.setSpell`, `Vex`/`Ghast.setCharging`). Each writes the
//! state as the Vanilla setter does; the mob's own next tick may change it again as in Vanilla.
//! The caller marks the entity data dirty.

use super::{brainy, companion, illager, wildlife};
use crate::mob::MobData;
use crate::mob::kinds::Kind;

/// A flag state of some mob kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    /// `TamableAnimal.isTame` / `AbstractHorse.isTamed`.
    Tamed,
    /// `Axolotl.isPlayingDead`.
    PlayingDead,
    /// `Strider.isSuffocating`.
    Shivering,
    /// `Vex.isCharging`, `Ghast.isCharging`.
    Charging,
}

/// `TamableAnimal` kinds (with `Sitting`) and the horses.
fn tamable(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Wolf | Kind::Cat | Kind::Parrot | Kind::Nautilus | Kind::ZombieNautilus
    ) || kind.is_abstract_horse()
}

/// The flag, `None` for a mob without it.
pub fn get(m: &MobData, flag: Flag) -> Option<bool> {
    Some(match (flag, m.kind) {
        (Flag::Tamed, k) if tamable(k) => m.tame,
        (Flag::PlayingDead, Kind::Axolotl) => brainy::state(m).playing_dead,
        (Flag::Shivering, Kind::Strider) => wildlife::st(m).suffocating,
        (Flag::Charging, Kind::Vex) => illager::st(m).vex_flags & 1 != 0,
        (Flag::Charging, Kind::Ghast) => illager::st(m).ghast_charging,
        _ => return None,
    })
}

/// Sets the flag; `false` for a mob without it. Taming as Bukkit's `setTamed`: a tamable
/// animal that is no longer tame loses its owner, a wolf gets its tame or wild health
/// (`applyTamingSideEffects`).
pub fn set(m: &mut MobData, flag: Flag, on: bool) -> bool {
    match (flag, m.kind) {
        (Flag::Tamed, k) if tamable(k) => {
            m.tame = on;
            if !on && !k.is_abstract_horse() {
                m.owner = None;
            }
            if k == Kind::Wolf {
                companion::wolf::apply_taming_side_effects(m);
            }
        }
        (Flag::PlayingDead, Kind::Axolotl) => brainy::state_mut(m).playing_dead = on,
        (Flag::Shivering, Kind::Strider) => wildlife::st_mut(m).suffocating = on,
        (Flag::Charging, Kind::Vex) => {
            let s = illager::st_mut(m);
            s.vex_flags = if on {
                s.vex_flags | 1
            } else {
                s.vex_flags & !1
            };
        }
        (Flag::Charging, Kind::Ghast) => illager::st_mut(m).ghast_charging = on,
        _ => return false,
    }
    true
}

/// The spell an evoker or illusioner casts (`SpellcasterIllager.IllagerSpell` id), `None` for
/// other mobs.
pub fn spell(m: &MobData) -> Option<u8> {
    matches!(m.kind, Kind::Evoker | Kind::Illusioner).then(|| illager::st(m).spell)
}

/// `setIsCastingSpell`: `false` for other mobs or an unknown spell.
pub fn set_spell(m: &mut MobData, spell: u8) -> bool {
    if !matches!(m.kind, Kind::Evoker | Kind::Illusioner)
        || spell > illager::spellcaster::spell::BLINDNESS
    {
        return false;
    }
    illager::st_mut(m).spell = spell;
    true
}

/// `NeutralMob` kinds (those that save `anger_end_time`).
fn neutral(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Wolf
            | Kind::Bee
            | Kind::ZombifiedPiglin
            | Kind::Enderman
            | Kind::PolarBear
            | Kind::IronGolem
    )
}

/// The game time a neutral mob's anger ends, `None` for other mobs.
pub fn anger_end(m: &MobData) -> Option<i64> {
    neutral(m.kind).then_some(m.anger_end)
}

/// Sets when a neutral mob's anger ends (an absolute game time; -1: not angry);
/// `false` for other mobs.
pub fn set_anger_end(m: &mut MobData, end: i64) -> bool {
    if !neutral(m.kind) {
        return false;
    }
    m.anger_end = end;
    true
}
