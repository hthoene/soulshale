//! Synched data and NBT of the zombie family.

use super::{Affliction, set_can_break_doors, zs, zs_mut};
use crate::entity_data::DataWriter;
use crate::entity_data::serializer;
use crate::mob::common;
use crate::mob::{Kind, MobData};
use soulshale_data::names;
use soulshale_nbt::{Compound, Tag};

pub fn encode_data(w: &mut DataWriter<'_>, m: &MobData) {
    if m.kind == Kind::Giant {
        return;
    }
    let z = zs(m);
    w.boolean(16, m.baby, false);
    w.int(17, 0, 0);
    w.boolean(18, z.is_some_and(|z| z.drowning.converting), false);
    w.boolean(19, z.is_some_and(|z| z.freezing.converting), false);
    if m.kind == Kind::ZombieVillager {
        let z = z.cloned().unwrap_or_default();
        w.boolean(20, z.curing, false);
        w.raw(21, serializer::VILLAGER_DATA, false, |o| {
            soulshale_protocol::codec::write_varint(o, i32::from(z.villager_type));
            soulshale_protocol::codec::write_varint(o, i32::from(z.profession));
            soulshale_protocol::codec::write_varint(o, z.villager_level.max(1));
        });
        w.boolean(22, z.data_finalized, false);
    }
}

/// The conversion data of a zombie: each tracker of its kind
/// (`ConversionTracker.addAdditionalSaveData`).
pub fn save_conversion(
    data: Option<&soulshale_gamedata::GameData>,
    m: &MobData,
    out: &mut Compound,
) {
    let z = zs(m).cloned().unwrap_or_default();
    for which in [Affliction::Drowning, Affliction::Freezing] {
        if !which.applies(m.kind) {
            continue;
        }
        let c = which.state(&z);
        let (affliction, conversion) = which.tags();
        out.insert(conversion, if c.converting { c.time } else { -1 });
        out.insert(
            affliction,
            if which.afflicted(data, m) {
                c.affliction
            } else {
                -1
            },
        );
    }
}

/// Reads the conversion data of a zombie (`ConversionTracker.readAdditionalSaveData`).
pub fn load_conversion(m: &mut MobData, tag: &Compound) {
    let int = |k: &str| crate::mob::entity_nbt::get_int(tag, k);
    let kind = m.kind;
    let z = zs_mut(m);
    for which in [Affliction::Drowning, Affliction::Freezing] {
        if !which.applies(kind) {
            continue;
        }
        let (affliction, conversion) = which.tags();
        let c = match which {
            Affliction::Drowning => &mut z.drowning,
            Affliction::Freezing => &mut z.freezing,
        };
        c.affliction = int(affliction).unwrap_or(0);
        match int(conversion) {
            Some(t) if t != -1 => {
                c.time = t;
                c.converting = true;
            }
            _ => c.converting = false,
        }
    }
}

pub fn save(game_data: Option<&soulshale_gamedata::GameData>, m: &MobData, out: &mut Compound) {
    if m.kind == Kind::Giant {
        return;
    }
    out.insert("IsBaby", m.baby);
    out.insert("CanBreakDoors", m.can_break_doors);
    save_conversion(game_data, m, out);
    save_attributes(m, out);
    let z = zs(m).cloned().unwrap_or_default();
    match m.kind {
        Kind::ZombieVillager => {
            out.insert(
                "VillagerData",
                crate::mob::fam::village::villager::villager_data(
                    z.villager_type,
                    z.profession,
                    z.villager_level.max(1),
                ),
            );
            out.insert("VillagerDataFinalized", z.data_finalized);
            out.insert("ConversionTime", if z.curing { z.cure_time } else { -1 });
            if let Some(u) = z.cure_starter {
                out.insert("ConversionPlayer", Tag::uuid(u));
            }
            out.insert("Xp", z.villager_xp);
            if let Some(g) = &z.gossips {
                out.insert("Gossips", g.save());
            }
            if let Some(o) = &*z.offers {
                crate::mob::fam::village::merchant::save_offers(o, out);
            }
        }
        Kind::ZombifiedPiglin => common::save_anger(m, out),
        _ => {}
    }
}

/// `LivingEntity.addAdditionalSaveData`'s `attributes` of the zombies: the instances
/// `finalizeSpawn` and `handleAttributes` create, with their base values; the spawn modifiers are
/// added after them ([`crate::mob::spawn_modifiers::save`]), then those of the effects.
pub fn save_attributes(m: &MobData, out: &mut Compound) {
    use crate::effect::attribute::Attribute;
    let health = Attribute::MAX_HEALTH;
    let own_health = crate::mob::spawn_modifiers::current_base(m, health).to_bits()
        != health.base_of(m.kind.type_id()).to_bits();
    // `LivingEntity.aiStep`'s `removeFrost` from the first tick on, `setBaby` at once.
    let speed = m.tick_count > 0 || m.baby || zs(m).is_some_and(|z| z.speed_instance);
    let list = [
        (Attribute::FOLLOW_RANGE, true),
        (Attribute::KNOCKBACK_RESISTANCE, true),
        (health, own_health),
        (Attribute::MOVEMENT_SPEED, speed),
        (Attribute::SPAWN_REINFORCEMENTS, true),
    ]
    .into_iter()
    .filter(|&(_, there)| there)
    .map(|(a, _)| {
        attribute_tag(
            a.name(),
            crate::mob::spawn_modifiers::current_base(m, a),
            &[],
        )
    })
    .collect();
    out.insert("attributes", soulshale_nbt::List(list));
    crate::mob::spawn_modifiers::save(m, out);
}

/// One saved attribute instance: its id, base and permanent modifiers.
pub(super) fn attribute_tag(id: &str, base: f64, mods: &[(&str, f64, &str)]) -> Tag {
    let mut c = Compound::new();
    c.insert("id", id);
    c.insert("base", base);
    if !mods.is_empty() {
        let list = mods
            .iter()
            .map(|&(id, amount, operation)| {
                let mut x = Compound::new();
                x.insert("id", id);
                x.insert("amount", amount);
                x.insert("operation", operation);
                Tag::Compound(x)
            })
            .collect();
        c.insert("modifiers", soulshale_nbt::List(list));
    }
    Tag::Compound(c)
}

pub fn load(m: &mut MobData, tag: &Compound) {
    if m.kind == Kind::Giant {
        return;
    }
    super::super::set_baby(m, tag.get_bool_or("IsBaby", false));
    set_can_break_doors(m, tag.get_bool_or("CanBreakDoors", false));
    load_conversion(m, tag);
    match m.kind {
        Kind::ZombieVillager => {
            let int = |k: &str| crate::mob::entity_nbt::get_int(tag, k);
            let finalized = tag.get_bool_or("VillagerDataFinalized", false);
            let data = match tag.get("VillagerData") {
                Some(Tag::Compound(c)) => Some(c.clone()),
                _ => None,
            };
            let z = zs_mut(m);
            if finalized || data.is_some() {
                z.data_finalized = true;
                if let Some(d) = data {
                    let id = |r: &soulshale_data::registry::Registry, k: &str, def: &str| {
                        let name = d.get(k).and_then(Tag::as_str).unwrap_or(def);
                        r.id(name).unwrap_or(0)
                    };
                    z.villager_type = id(
                        &soulshale_data::registry::VILLAGER_TYPE,
                        "type",
                        names::villager_type::PLAINS,
                    );
                    z.profession = id(
                        &soulshale_data::registry::VILLAGER_PROFESSION,
                        "profession",
                        names::villager_profession::NONE,
                    );
                    z.villager_level =
                        crate::mob::entity_nbt::get_int(&d, "level").map_or(1, |v| v.max(1));
                }
            }
            z.villager_xp = int("Xp").unwrap_or(0);
            if tag.get("Gossips").is_some() {
                z.gossips = Some(crate::mob::fam::village::gossip::Gossips::load(
                    tag.get("Gossips"),
                ));
            }
            *z.offers = crate::mob::fam::village::merchant::load_offers(tag);
            match int("ConversionTime") {
                Some(t) if t != -1 => {
                    z.curing = true;
                    z.cure_time = t;
                    z.cure_starter = tag.get_uuid("ConversionPlayer");
                }
                _ => {
                    z.curing = false;
                    z.cure_time = -1;
                }
            }
        }
        Kind::ZombifiedPiglin => common::load_anger(m, tag, 0),
        _ => {}
    }
}

// --- Goals --------------------------------------------------------------------------------
