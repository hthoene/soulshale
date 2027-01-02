//! The parts of `Entity.load` / `saveWithoutId` that every kind has (flags, portal cooldown,
//! custom data), a mob's `DeathLootTable` and `attributes`, and how Vanilla reads numbers.
//!
//! Vanilla's `ValueInput` getters and the `Codec` number codecs take every numeric tag type
//! (`NumericTag`); a floating point value read as an integer is floored.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use crate::actions::{
    BlockActions, BlockNbt, DecorationActions, Game, MobMissile, MobNbt, MobProjectile,
    PluginStateActions,
};
use soulshale_data::names;
use soulshale_item::effect::attribute::Attribute;

use soulshale_base::Vec3;
use soulshale_config::GameMode;
use soulshale_data::entity::{EntityTypeId, ids};
use soulshale_data::registry::qualify;
use soulshale_nbt::{Compound, List, Tag};
use soulshale_world::entity::{EntityFlags, EntityId, Rotation};

use crate::state::Entities;
use crate::state::entities::PERSISTENT_DATA;
use soulshale_item::effect::MobEffect;

/// `NumericTag.doubleValue()`; `None` for other tags.
pub fn number(tag: &Tag) -> Option<f64> {
    // FloatTag.valueOf and DoubleTag.valueOf reuse positive zero for either sign.
    tag.as_f64().map(|v| if v == 0.0 { 0.0 } else { v })
}

/// `NumericTag.longValue()`: floating point values are floored.
pub fn long_value(tag: &Tag) -> Option<i64> {
    match tag {
        Tag::Float(_) | Tag::Double(_) => number(tag).map(|v| v.floor() as i64),
        _ => tag.as_i64(),
    }
}

/// `NumericTag.intValue()`: floating point values are floored (and saturate), a long keeps its
/// low bits.
pub fn int_value(tag: &Tag) -> Option<i32> {
    match tag {
        Tag::Float(_) | Tag::Double(_) => number(tag).map(|v| v.floor() as i32),
        _ => tag.as_i64().map(|v| v as i32),
    }
}

/// The integer under `key`.
pub fn get_int(tag: &Compound, key: &str) -> Option<i32> {
    tag.get(key).and_then(int_value)
}

/// The finite double under `key`.
pub fn get_double(tag: &Compound, key: &str) -> Option<f64> {
    tag.get(key).and_then(number).filter(|v| v.is_finite())
}

/// The finite float under `key`.
pub fn get_float(tag: &Compound, key: &str) -> Option<f32> {
    get_double(tag, key)
        .map(|v| v as f32)
        .filter(|v| v.is_finite())
}

/// `N` finite numbers: a list or array of any numeric type (`Codec.DOUBLE.listOf()`).
pub fn numbers<const N: usize>(tag: Option<&Tag>) -> Option<[f64; N]> {
    let values: Vec<f64> = match tag? {
        Tag::List(List(l)) => l.iter().map(number).collect::<Option<_>>()?,
        Tag::ByteArray(v) => v.iter().map(|&v| f64::from(v)).collect(),
        Tag::IntArray(v) => v.iter().map(|&v| f64::from(v)).collect(),
        Tag::LongArray(v) => v.iter().map(|&v| v as f64).collect(),
        _ => return None,
    };
    let values: [f64; N] = values.try_into().ok()?;
    values.iter().all(|v| v.is_finite()).then_some(values)
}

/// A position or motion (`Vec3.CODEC`).
pub fn vec3(tag: Option<&Tag>) -> Option<Vec3> {
    numbers::<3>(tag).map(|[x, y, z]| Vec3::new(x, y, z))
}

/// `Pos` of an entity, kept within the limits of `Entity.load`.
pub fn position(tag: &Compound) -> Option<Vec3> {
    vec3(tag.get("Pos")).map(clamp_position)
}

/// The limits `Entity.load` keeps a position within.
pub(crate) fn clamp_position(pos: Vec3) -> Vec3 {
    Vec3::new(
        pos.x.clamp(-3.000_051_2e7, 3.000_051_2e7),
        pos.y.clamp(-2.0e7, 2.0e7),
        pos.z.clamp(-3.000_051_2e7, 3.000_051_2e7),
    )
}

/// `Rotation` as yaw and pitch (`Vec2.CODEC`).
pub fn rotation(tag: Option<&Tag>) -> Option<(f32, f32)> {
    numbers::<2>(tag).map(|[y, x]| (y as f32, x as f32))
}

/// `Entity.load`: the head takes the stored yaw, then `setRot` keeps yaw and pitch `% 360`.
pub fn loaded_rotation(tag: &Compound) -> Rotation {
    let (y_rot, x_rot) = rotation(tag.get("Rotation")).unwrap_or_default();
    Rotation {
        y_rot: y_rot % 360.0,
        x_rot: x_rot % 360.0,
        y_head_rot: y_rot,
    }
}

/// `Entity.load`'s motion: a component beyond 10 becomes 0.
pub fn motion(tag: Option<&Tag>) -> Option<Vec3> {
    let clamp = |v: f64| if v.abs() > 10.0 { 0.0 } else { v };
    vec3(tag).map(|v| Vec3::new(clamp(v.x), clamp(v.y), clamp(v.z)))
}

/// The boolean `Entity` keys kept as entity flags.
const FLAG_KEYS: [(&str, EntityFlags); 5] = [
    ("Invulnerable", EntityFlags::INVULNERABLE),
    ("NoGravity", EntityFlags::NO_GRAVITY),
    ("Glowing", EntityFlags::GLOWING_TAG),
    ("CustomNameVisible", EntityFlags::NAME_VISIBLE),
    ("HasVisualFire", EntityFlags::VISUAL_FIRE),
];

/// The flag keys of `saveWithoutId` for an entity with `flags`: `Invulnerable` always, the
/// others when set.
pub fn save_flags(flags: EntityFlags, out: &mut Compound) {
    out.insert("Invulnerable", flags.contains(EntityFlags::INVULNERABLE));
    for (key, flag) in &FLAG_KEYS[1..] {
        if flags.contains(*flag) {
            out.insert(*key, true);
        }
    }
}

/// The keys [`load_base`] reads, copied out of an entity compound (loading consumes the
/// compound before the common keys are applied; the rest is not cloned).
pub fn base_keys(tag: &Compound) -> Compound {
    let mut out = Compound::new();
    let keys = FLAG_KEYS.iter().map(|(k, _)| *k).chain([
        "PortalCooldown",
        "Fire",
        "CustomName",
        "Silent",
        "TicksFrozen",
        "data",
        "attributes",
        "DeathLootTable",
        "DeathLootTableSeed",
    ]);
    for key in keys {
        if let Some(v) = tag.get(key) {
            out.insert(key, v.clone());
        }
    }
    out
}

/// Whether the entity keeps its `Entity` state somewhere else: players (in their data) and
/// decorations (in their [`crate::decoration::Decor`]).
fn keeps_own_base(ents: &Entities, id: EntityId) -> bool {
    ents.decor(id).is_some() || ents.store.get(id).is_none_or(|e| e.kind() == ids::PLAYER)
}

/// The common `Entity` keys (and a mob's `DeathLootTable`) of `tag` on a live entity.
/// `complete`: `tag` is the entity's whole data (`/data merge`, `/summon`), so a missing key
/// resets its value like `Entity.load`; otherwise (loading a new entity) what the kind set up
/// when it was created stays.
pub fn load_base(ents: &mut Entities, id: EntityId, tag: &Compound, complete: bool) {
    if keeps_own_base(ents, id) {
        return;
    }
    let glowing_effect = ents
        .mob(id)
        .is_some_and(|m| m.effects.has(MobEffect::GLOWING));
    if let Some(mut e) = ents.store.get_mut(id) {
        // End crystals keep `Invulnerable` in their own data (the dragon fight changes it).
        let kind = e.as_ref().kind();
        let before = e.as_ref().flags();
        for (key, flag) in FLAG_KEYS {
            if flag == EntityFlags::INVULNERABLE && kind == ids::END_CRYSTAL {
                continue;
            }
            let value = tag.get_bool(key);
            if complete || value.is_some() {
                e.set_flags(flag, value.unwrap_or(false));
            }
        }
        let tagged = e.as_ref().flags().contains(EntityFlags::GLOWING_TAG);
        if complete || tag.get_bool("Glowing").is_some() {
            e.set_flags(EntityFlags::GLOWING, tagged || glowing_effect);
        }
        if e.as_ref().flags() != before {
            e.mark_data_dirty();
        }
    }
    let cooldown = get_int(tag, "PortalCooldown");
    if complete || cooldown.is_some() {
        let cooldown = cooldown.unwrap_or(0);
        if cooldown > 0 {
            if let Some(kinds) = ents.kinds_of_mut(id) {
                kinds.portals.entry(id).or_default().cooldown = cooldown;
            }
        } else if let Some(p) = ents.kinds_of_mut(id).and_then(|p| p.portals.get_mut(&id)) {
            p.cooldown = 0;
        }
    }
    let fire = get_int(tag, "Fire");
    if complete || fire.is_some() {
        // `getShortOr("Fire", 0)`.
        crate::entity_fire::set_ticks(ents, id, i32::from(fire.unwrap_or(0) as i16));
    }
    let mut extra = ents.extra(id).cloned().unwrap_or_default();
    match tag.get("data") {
        Some(Tag::Compound(c)) => extra.data = (!c.is_empty()).then(|| c.clone()),
        _ if complete => extra.data = None,
        _ => {}
    }
    if crate::entity_fields::extra_name(ents, id) {
        match tag.get("CustomName") {
            Some(name) => extra.custom_name = tag_component(name),
            None if complete => extra.custom_name = None,
            None => {}
        }
    }
    if crate::entity_fields::extra_state(ents, id) {
        let (silent, frozen) = (tag.get_bool("Silent"), get_int(tag, "TicksFrozen"));
        if complete || silent.is_some() {
            extra.silent = silent.unwrap_or(false);
        }
        if complete || frozen.is_some() {
            extra.ticks_frozen = frozen.unwrap_or(0);
        }
    }
    if let Some(kind) = ents.mob(id).map(|m| m.kind) {
        extra.attributes.read(kind, tag.get("attributes"));
        match tag.get("DeathLootTable").and_then(Tag::as_str) {
            Some(table) => {
                extra.death_loot_table = Some(qualify(table).into_owned());
            }
            None if complete => extra.death_loot_table = None,
            None => {}
        }
        let seed = tag.get("DeathLootTableSeed").and_then(long_value);
        if complete || seed.is_some() {
            extra.death_loot_seed = seed.unwrap_or(0);
        }
    }
    ents.set_extra(id, extra);
}

/// Adds what [`load_base`] keeps to the saved data of a live entity.
pub fn save_base(ents: &Entities, id: EntityId, out: &mut Compound) {
    if keeps_own_base(ents, id) {
        return;
    }
    let Some(e) = ents.store.get(id) else {
        return;
    };
    let flags = e.flags();
    for (key, flag) in FLAG_KEYS {
        if flags.contains(flag) {
            out.insert(key, true);
        } else if matches!(e.kind(), ids::ITEM | ids::FALLING_BLOCK | ids::TNT) {
            // Their saved data starts from the loaded one: a cleared flag goes.
            if flag == EntityFlags::INVULNERABLE {
                out.insert(key, false);
            } else {
                out.remove(key);
            }
        }
    }
    let cooldown = ents
        .kinds_of(id)
        .and_then(|p| p.portals.get(&id))
        .map_or(0, |p| p.cooldown);
    out.insert("PortalCooldown", cooldown);
    if let Some(fire) = crate::entity_fire::ticks(ents, id) {
        out.insert("Fire", fire as i16);
    }
    let extra = ents.extra(id);
    match extra.and_then(|x| x.data.clone()) {
        Some(data) => out.insert("data", data),
        None => {
            out.remove("data");
        }
    }
    if crate::entity_fields::extra_name(ents, id) {
        match extra
            .and_then(|x| x.custom_name.as_deref())
            .and_then(component_tag)
        {
            Some(name) => out.insert("CustomName", name),
            None => {
                out.remove("CustomName");
            }
        }
    }
    if crate::entity_fields::extra_state(ents, id) {
        if extra.is_some_and(|x| x.silent) {
            out.insert("Silent", true);
        } else {
            out.remove("Silent");
        }
        match extra.map_or(0, |x| x.ticks_frozen) {
            0 => {
                out.remove("TicksFrozen");
            }
            ticks => out.insert("TicksFrozen", ticks),
        }
    }
    if ents.mob(id).is_some()
        && let Some(x) = extra
    {
        x.attributes.save(out);
        if let Some(table) = &x.death_loot_table {
            out.insert("DeathLootTable", table.clone());
        }
        if x.death_loot_seed != 0 {
            out.insert("DeathLootTableSeed", x.death_loot_seed);
        }
    }
}

/// `isInvulnerableToBase`'s `Invulnerable` part: damage that neither bypasses it nor comes
/// from a player in creative mode.
pub fn invulnerable_to(
    ents: &Entities,
    types: &crate::state::damage::DamageTypes,
    id: EntityId,
    source: &crate::state::damage::DamageSource,
) -> bool {
    is_invulnerable(ents, id)
        && !types.is(
            source.kind,
            crate::state::damage::tag::BYPASSES_INVULNERABILITY,
        )
        && !source
            .cause
            .and_then(|c| ents.player(c))
            .is_some_and(|p| p.game_mode == soulshale_config::GameMode::Creative)
}

/// `Entity.isInvulnerable`: the `Invulnerable` tag or a mob's `invulnerable_time`.
pub fn is_invulnerable(ents: &Entities, id: EntityId) -> bool {
    ents.store
        .get(id)
        .is_some_and(|e| e.flags().contains(EntityFlags::INVULNERABLE))
        || ents.mob(id).is_some_and(|m| m.invulnerable_time > 0)
        || ents.player(id).is_some_and(|p| p.survival.invulnerable)
}

fn vec3_list(v: Vec3) -> Tag {
    Tag::List(List(vec![
        Tag::Double(v.x),
        Tag::Double(v.y),
        Tag::Double(v.z),
    ]))
}

/// `CraftEntity.storeBukkitValues`: the plugins' persistent data of a live entity as it is now.
pub(crate) fn save_persistent(ents: &Entities, id: EntityId, out: &mut Compound) {
    if let Some(data) = ents.persistent_data(id) {
        out.insert(PERSISTENT_DATA, data.clone());
    }
}

/// `CraftEntity.readBukkitValues` of a load onto a live entity (`/data`, `/summon`, an item's
/// `entity_data`): the given values are put over the plugins' own; a key that is not given
/// stays, as on Paper.
pub fn load_persistent(ents: &mut Entities, id: EntityId, tag: &Compound) {
    let Some(Tag::Compound(given)) = tag.get(PERSISTENT_DATA) else {
        return;
    };
    let now = ents.persistent_data(id);
    let changed = given.filtered(|key, value| now.and_then(|d| d.get(key)) != Some(value));
    if !changed.is_empty()
        && let Some(data) = ents.persistent_data_mut(id)
    {
        data.insert_all(&changed);
    }
}

/// `Entity.saveWithoutId` (`NbtPredicate.getEntityTagToCompare`, `/data get entity`) for the data the server keeps for every entity, with the kind's own
/// data for players and items.
pub fn save_full(
    data: Option<&soulshale_gamedata::GameData>,
    entities: &Entities,
    id: EntityId,
) -> Option<Compound> {
    let mut nbt = save_own(data, entities, id)?;
    // Paper's `Entity.saveWithoutId`.
    entities.save_spawn_info(id, &mut nbt);
    save_persistent(entities, id, &mut nbt);
    Game::save_live_keys(entities, id, &mut nbt);
    // `Leashable.writeLeashData`: the holder, a knot by its block.
    if let Some(h) = entities.leash_holder(id)
        && let Some(holder) = entities.store.get(h)
    {
        let leash = if let Some(k) = entities.knot(h) {
            Tag::IntArray(vec![k.pos.x, k.pos.y, k.pos.z])
        } else {
            let mut c = Compound::new();
            c.insert("UUID", Tag::uuid(holder.uuid()));
            Tag::Compound(c)
        };
        nbt.insert("leash", leash);
    }
    // `saveWithoutId`: the passengers as `saveAsPassenger` writes them (players are left out).
    let passengers: Vec<Tag> = entities
        .passengers_of(id)
        .iter()
        .filter(|&&p| entities.player(p).is_none())
        .filter_map(|&p| {
            let kind = entities.store.get(p)?.kind();
            let mut c = Compound::new();
            c.insert("id", Tag::String(kind.name().to_owned()));
            c.insert_all(&save_full(data, entities, p)?);
            Some(Tag::Compound(c))
        })
        .collect();
    if !passengers.is_empty() {
        nbt.insert("Passengers", Tag::List(List(passengers)));
    }
    Some(nbt)
}

/// The values [`save_full`] has under `keys` (one it does not have is left out), without writing
/// the rest. `None` when the entity or one of the keys is not among those read alone here
/// ([`saved_key`]): only the full record answers then.
pub fn save_keys<'k>(
    data: Option<&soulshale_gamedata::GameData>,
    entities: &Entities,
    id: EntityId,
    keys: impl Iterator<Item = &'k str>,
) -> Option<Compound> {
    let mut out = Compound::new();
    let mut absent = Vec::new();
    for key in keys {
        match saved_key(entities, id, key)? {
            Some(value) => out.insert(key, value),
            None => absent.push(key),
        }
    }
    if cfg!(debug_assertions) {
        // Tests and scenarios compare each shortcut with the full record (as text: a NaN is the
        // same here).
        let full = save_full(data, entities, id);
        let of_full = |key: &str| format!("{:?}", full.as_ref().and_then(|f| f.get(key)));
        for (key, value) in out.iter() {
            assert_eq!(
                format!("{:?}", Some(value)),
                of_full(key),
                "{key} read alone"
            );
        }
        for key in absent {
            assert_eq!("None", of_full(key), "{key} read alone");
        }
    }
    Some(out)
}

/// What [`save_full`] has under `key` for a player, a mob or an item entity, for the keys
/// commands ask for most; outside `None`: not known here. Plugins' data (`BukkitValues`) is
/// under keys of its own, which are not among these.
fn saved_key(entities: &Entities, id: EntityId, key: &str) -> Option<Option<Tag>> {
    let e = entities.store.get(id)?;
    if entities.decor(id).is_some() {
        return None;
    }
    let (player, mob, item) = (entities.player(id), entities.mob(id), entities.item(id));
    if player.is_none() && mob.is_none() && item.is_none() {
        return None;
    }
    let flag = |flag| e.flags().contains(flag);
    Some(match key {
        "Pos" => Some(vec3_list(e.pos())),
        "Motion" => Some(vec3_list(e.velocity())),
        "Rotation" => {
            let rot = e.rot();
            let list = vec![Tag::Float(rot.y_rot), Tag::Float(rot.x_rot)];
            Some(Tag::List(List(list)))
        }
        "OnGround" => Some(Tag::from(flag(EntityFlags::ON_GROUND))),
        "UUID" => Some(Tag::uuid(e.uuid())),
        "Tags" => entities.tags_nbt(id),
        "Invulnerable" => Some(Tag::from(flag(EntityFlags::INVULNERABLE))),
        "NoGravity" => flag(EntityFlags::NO_GRAVITY).then(|| Tag::from(true)),
        "Health" => Some(match (player, mob, item) {
            (Some(p), ..) => Tag::Float(p.survival.health),
            (_, Some(m), _) => Tag::Float(m.health),
            (.., Some(i)) => Tag::Short(i.health),
            _ => return None,
        }),
        "data" if player.is_none() => {
            let extra = entities.extra(id);
            extra.and_then(|x| x.data.clone()).map(Tag::Compound)
        }
        "SelectedItem" => {
            let selected = player?.inventory.selected_item();
            let stack = (!selected.is_empty()).then(|| crate::inventory::stack_to_nbt(selected));
            stack.map(Tag::Compound)
        }
        "Inventory" | "SelectedItemSlot" | "equipment" | "EnderItems" => {
            player?.inventory.saved(key)
        }
        "Item" => {
            let stack = crate::inventory::stack_to_nbt(&item?.stack);
            Some(Tag::Compound(stack))
        }
        "Age" => Some(Tag::Short(item?.age)),
        "PickupDelay" => Some(Tag::Short(item?.pickup_delay)),
        _ => return None,
    })
}

/// The attribute instances every joined player has in `AttributeMap.pack` (looked up from its
/// first tick and packets on: speed, reach, waypoint range), added with their base values when
/// the player's own list lacks them.
fn add_player_attributes(out: &mut Compound, kind: EntityTypeId) {
    const CREATED: [&str; 4] = [
        names::attribute::ENTITY_INTERACTION_RANGE,
        names::attribute::MOVEMENT_SPEED,
        names::attribute::WAYPOINT_TRANSMIT_RANGE,
        names::attribute::BLOCK_INTERACTION_RANGE,
    ];
    let mut list = match out.remove("attributes") {
        Some(Tag::List(List(l))) => l,
        _ => Vec::new(),
    };
    for name in CREATED {
        let has = list.iter().any(
            |t| matches!(t, Tag::Compound(c) if c.get("id").and_then(Tag::as_str) == Some(name)),
        );
        if let (false, Some(a)) = (has, Attribute::by_name(name)) {
            let mut c = Compound::new();
            c.insert("id", name);
            c.insert("base", a.base_of(kind));
            list.push(Tag::Compound(c));
        }
    }
    out.insert("attributes", List(list));
}

/// The whole stored data of the kinds the server keeps it for: decorations, mobs (armor
/// stands and mannequins too), minecarts, boats (the leash comes from `save_full`), arrows
/// and other missiles.
fn save_stored(
    data: Option<&soulshale_gamedata::GameData>,
    entities: &Entities,
    id: EntityId,
) -> Option<Compound> {
    let e = entities.store.get(id)?;
    Game::decoration_save(entities, id)
        .or_else(|| entities.mob(id).map(|m| Game::save_mob(data, &e, m)))
        .or_else(|| entities.minecart(id).map(|m| Game::save_minecart(&e, m)))
        .or_else(|| entities.boat(id).map(|b| Game::save_boat(&e, b, None)))
        .or_else(|| {
            let owner =
                |o: Option<EntityId>| o.and_then(|o| entities.store.get(o)).map(|o| o.uuid());
            if Game::is_arrow_kind(e.kind()) {
                let a = entities.arrow(id)?;
                Some(Game::save_arrow(&e, a, owner(a.owner)))
            } else {
                let d = entities.missile(id)?;
                Some(with_entity_keys(Game::missile_save(&e, d, owner(d.owner))))
            }
        })
        .or_else(|| entities.experience_orb(id).map(|o| Game::save_orb(&e, o)))
        .or_else(|| {
            entities
                .cloud(id)
                .map(|c| with_entity_keys(Game::save_cloud(&e, c)))
        })
        .or_else(|| {
            entities
                .special(id)
                .and_then(|s| Game::save_special(&e, s))
                .map(with_entity_keys)
        })
}

/// `Entity.saveWithoutId`'s keys a kind's own saver leaves out, as the live data of an entity
/// without them showed them before.
fn with_entity_keys(mut out: Compound) -> Compound {
    for (key, value) in [
        ("fall_distance", Tag::Double(0.0)),
        ("Fire", Tag::Short(0)),
        ("Air", Tag::Short(300)),
    ] {
        if out.get(key).is_none() {
            out.insert(key, value);
        }
    }
    out
}

/// The parts of a player [`save_player`] writes.
#[derive(Debug)]
pub struct SavedPlayer<'a> {
    /// Its living data.
    pub survival: &'a crate::state::survival::player::Survival,
    /// Its inventory.
    pub inventory: &'a crate::state::inventory::PlayerInventory,
    /// Its game mode.
    pub game_mode: GameMode,
    /// The one before.
    pub previous_game_mode: Option<GameMode>,
    /// Its recipe book, if it is known here.
    pub recipe_book: Option<&'a crate::recipe::book::PlayerRecipeBook>,
    /// Its post effects.
    pub post_effects: &'a [String],
}

impl<'a> SavedPlayer<'a> {
    fn of(p: &'a crate::state::PlayerData) -> Self {
        Self {
            survival: &p.survival,
            inventory: &p.inventory,
            game_mode: p.game_mode,
            previous_game_mode: p.previous_game_mode,
            recipe_book: Some(&p.recipe_book),
            post_effects: &p.post_effects,
        }
    }
}

/// A player's own keys of `ServerPlayer.saveWithoutId` into `out`; for the player `id` whose own
/// action runs, its parts are not in `entities`.
pub fn save_player(entities: &Entities, id: EntityId, p: &SavedPlayer<'_>, out: &mut Compound) {
    let Some(e) = entities.store.get(id) else {
        return;
    };
    p.survival.shoulders.save(out);
    p.survival.save(out);
    add_player_attributes(out, e.kind());
    p.inventory.save(out);
    out.insert("playerGameType", Tag::Int(game_type(p.game_mode)));
    if let Some(prev) = p.previous_game_mode {
        out.insert("previousPlayerGameType", Tag::Int(game_type(prev)));
    }
    // `ServerPlayer.addAdditionalSaveData`'s other live state.
    out.insert(
        "FallFlying",
        Tag::Byte(i8::from(e.flags().contains(EntityFlags::FALL_FLYING))),
    );
    let abilities = abilities_nbt(&p.survival.abilities, p.survival.flying, Compound::new());
    out.insert("abilities", Tag::Compound(abilities));
    if let Some(book) = p.recipe_book {
        out.insert("recipeBook", book.save());
    }
    if !entities.dimension.is_empty() {
        out.insert("Dimension", &*entities.dimension);
    }
    // `LivingEntity.addAdditionalSaveData`: an empty brain and the impulse grace time.
    let mut brain = Compound::new();
    brain.insert("memories", Compound::new());
    out.insert("Brain", brain);
    out.insert("current_impulse_context_reset_grace_time", Tag::Int(0));
    save_attackers(p.survival, entities, out);
    let effects = p.post_effects.iter().cloned().map(Tag::String).collect();
    out.insert("post_effects", Tag::List(List(effects)));
    // `NbtPredicate.getEntityTagToCompare`: the selected item of a player.
    let selected = p.inventory.selected_item();
    if !selected.is_empty() {
        let stack = crate::inventory::stack_to_nbt(selected);
        out.insert("SelectedItem", Tag::Compound(stack));
    }
}

/// [`save_full`] without the passengers.
fn save_own(
    data: Option<&soulshale_gamedata::GameData>,
    entities: &Entities,
    id: EntityId,
) -> Option<Compound> {
    if let Some(mut full) = save_stored(data, entities, id) {
        full.remove("id");
        save_base(entities, id, &mut full);
        if let Some(tags) = entities.tags_nbt(id) {
            full.insert("Tags", tags);
        }
        return Some(full);
    }
    let e = entities.store.get(id)?;
    let mut out = Compound::new();
    out.insert("Pos", vec3_list(e.pos()));
    out.insert("Motion", vec3_list(e.velocity()));
    let rot = e.rot();
    out.insert(
        "Rotation",
        Tag::List(List(vec![Tag::Float(rot.y_rot), Tag::Float(rot.x_rot)])),
    );
    out.insert("fall_distance", Tag::Double(0.0));
    out.insert("Fire", Tag::Short(0));
    out.insert("Air", Tag::Short(300));
    out.insert(
        "OnGround",
        Tag::Byte(i8::from(e.flags().contains(EntityFlags::ON_GROUND))),
    );
    save_flags(e.flags(), &mut out);
    out.insert("PortalCooldown", Tag::Int(0));
    out.insert("UUID", Tag::uuid(e.uuid()));
    save_base(entities, id, &mut out);
    if let Some(tags) = entities.tags_nbt(id) {
        out.insert("Tags", tags);
    }
    if e.kind() == ids::PLAYER
        && let Some(p) = entities.player(id)
    {
        save_player(entities, id, &SavedPlayer::of(p), &mut out);
    } else if e.kind() == ids::ITEM
        && let Some(item) = entities.item(id)
    {
        out.insert(
            "Item",
            Tag::Compound(crate::inventory::stack_to_nbt(&item.stack)),
        );
        out.insert("Health", Tag::Short(item.health));
        out.insert(
            "Fire",
            Tag::Short(item.fire_ticks.clamp(0, i32::from(i16::MAX)) as i16),
        );
        out.insert("Age", Tag::Short(item.age));
        out.insert("PickupDelay", Tag::Short(item.pickup_delay));
        if let Some(name) = item.custom_name.as_deref().and_then(component_tag) {
            out.insert("CustomName", name);
        }
        if let Some(owner) = item.target {
            out.insert("Owner", Tag::uuid(owner));
        }
        if let Some(thrower) = item.thrower {
            out.insert("Thrower", Tag::uuid(thrower));
        }
    } else if let Some(f) = entities.falling_block(id) {
        Game::save_data(f, &mut out);
    } else if let Some(tnt) = entities.primed_tnt(id) {
        // `PrimedTnt.addAdditionalSaveData`.
        out.insert("fuse", Tag::Short(tnt.fuse as i16));
        out.insert("fall_distance", Tag::Double(tnt.fall_distance));
        out.insert("block_state", Game::write_state_codec(tnt.state));
        if tnt.explosion_power.to_bits() != 4.0_f32.to_bits() {
            out.insert("explosion_power", Tag::Float(tnt.explosion_power));
        }
        if let Some(owner) = tnt.owner.and_then(|o| entities.store.get(o)) {
            out.insert("owner", Tag::uuid(owner.uuid()));
        }
    }
    Some(out)
}

fn game_type(mode: GameMode) -> i32 {
    match mode {
        GameMode::Survival => 0,
        GameMode::Creative => 1,
        GameMode::Adventure => 2,
        GameMode::Spectator => 3,
    }
}

/// `Abilities.Packed.CODEC` of a player's abilities with the flying state over `out` (the
/// saved compound keeps its unknown keys).
pub fn abilities_nbt(
    abilities: &crate::state::survival::player::Abilities,
    flying: bool,
    out: Compound,
) -> Compound {
    abilities.save(flying, out)
}
/// `LivingEntity.addAdditionalSaveData`: who hurt the player last (`lastHurtByPlayer`,
/// `lastHurtByMob`), by UUID. [`Survival::load`](crate::survival::Survival::load) reads it.
pub fn save_attackers(
    survival: &crate::state::survival::player::Survival,
    entities: &Entities,
    out: &mut Compound,
) {
    let uuid_of = |known: u128, attacker: Option<EntityId>| {
        if known != 0 {
            return Some(known);
        }
        entities.store.get(attacker?).map(|a| a.uuid())
    };
    if let Some((attacker, memory)) = survival.last_hurt_by_player
        && let Some(uuid) = uuid_of(survival.last_hurt_by_player_uuid, attacker)
    {
        out.insert("last_hurt_by_player", Tag::uuid(uuid));
        out.insert("last_hurt_by_player_memory_time", Tag::Int(memory));
    }
    if let Some((attacker, tick)) = survival.last_hurt_by_mob
        && let Some(uuid) = uuid_of(survival.last_hurt_by_mob_uuid, attacker)
    {
        out.insert("last_hurt_by_mob", Tag::uuid(uuid));
        out.insert(
            "ticks_since_last_hurt_by_mob",
            Tag::Int(survival.tick_count.wrapping_sub(tick)),
        );
    }
}

/// A text component of a `custom_name` component value (network NBT) as an NBT tag.
pub fn component_tag(encoded: &[u8]) -> Option<Tag> {
    let mut input = encoded;
    let mut budget = soulshale_nbt::read::Budget::new(1 << 16, 64);
    soulshale_nbt::read::read_network(&mut input, &mut budget)
        .ok()
        .flatten()
}
/// The `custom_name` component value (network NBT) of a text component NBT tag.
pub fn tag_component(tag: &Tag) -> Option<Box<[u8]>> {
    let mut out = Vec::new();
    soulshale_nbt::write::write_network(tag, &mut out).ok()?;
    Some(out.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_stays_within_the_limits_of_a_loaded_entity() {
        let tag = Compound::new().with("Pos", vec3_list(Vec3::new(1.0e300, -1.0e9, -4.0e7)));
        let limit = 3.000_051_2e7;
        assert_eq!(position(&tag), Some(Vec3::new(limit, -2.0e7, -limit)));
        let tag = Compound::new().with("Pos", vec3_list(Vec3::new(1.5, 64.0, -2.5)));
        assert_eq!(position(&tag), Some(Vec3::new(1.5, 64.0, -2.5)));
    }

    /// Every key [`save_keys`] reads alone has the value of the full record, for every kind of
    /// entity, with the values set and without them.
    #[test]
    fn keys_read_alone_are_those_of_the_full_record() {
        const KEYS: [&str; 18] = [
            "Pos",
            "Motion",
            "Rotation",
            "OnGround",
            "UUID",
            "Tags",
            "Invulnerable",
            "NoGravity",
            "Health",
            "data",
            "SelectedItem",
            "Inventory",
            "SelectedItemSlot",
            "equipment",
            "EnderItems",
            "Item",
            "Age",
            "PickupDelay",
        ];
        let mut level = crate::level::tests::flat_level();
        let bare = "";
        let full = r#"Motion:[-0.0d,0.25d,1.0d],Rotation:[-90.5f,12.25f],OnGround:1b,Tags:["b","a","c"],
            NoGravity:1b,Invulnerable:1b,Glowing:1b,Silent:1b,Health:3.5f,Age:-7,PickupDelay:9s,
            CustomName:"n",data:{x:1,list:[1L,2L]},BukkitValues:{"p:k":5},Owner:[I;1,2,3,4],
            equipment:{head:{id:"minecraft:stone",count:1}},"#;
        let mut uuid = 100;
        for keys in [bare, full] {
            for kind in &soulshale_data::entity::ENTITY_TYPES {
                uuid += 1;
                let snbt = format!(
                    r#"{{id:"{}",UUID:[I;0,0,0,{uuid}],Pos:[2.5d,1.0d,0.5d],{keys}
                    Item:{{id:"minecraft:diamond_sword",count:1,components:{{"minecraft:damage":4}}}}}}"#,
                    kind.name
                );
                let tag = soulshale_nbt::snbt::parse_compound(&snbt).unwrap();
                level.load_entity(tag);
            }
        }
        // Two players: with nothing and with items.
        for (uuid, filled) in [(0xABCD, false), (0xABCE, true)] {
            let at = Vec3::new(0.5, 1.0, 0.5);
            let player =
                crate::block::spawner_tests::add_player(&mut level, at, GameMode::Survival);
            level.entities.store.set_uuid(player, uuid);
            if filled {
                level.entities.set_tags(player, vec!["t".to_owned()]);
                let inventory = &mut level.entities.player_mut(player).unwrap().inventory;
                for (slot, item) in [(0, 5), (3, 6), (38, 7)] {
                    *inventory.get_mut(slot).unwrap() = crate::item::ItemStack::new(item, 1);
                }
                inventory.ender_chest[4] = crate::item::ItemStack::new(8, 2);
            }
        }
        let ids: Vec<EntityId> = level.entities.store.ids().collect();
        let mut alone = std::collections::BTreeSet::new();
        for id in ids {
            let kind = level.entities.store.get(id).unwrap().kind().name();
            let whole = save_full(None, &level.entities, id).unwrap();
            for key in KEYS {
                let Some(read) = save_keys(None, &level.entities, id, [key].into_iter()) else {
                    continue;
                };
                assert_eq!(read.get(key), whole.get(key), "{kind} {key}");
                if read.get(key).is_some() {
                    alone.insert(key);
                }
            }
            for (key, value) in whole.iter() {
                if let Some(read) = save_keys(None, &level.entities, id, [key].into_iter()) {
                    assert_eq!(read.get(key), Some(value), "{kind} {key}");
                }
            }
            // One key that is not read alone: the full record answers for all.
            let keys = ["Pos", "BukkitValues"].into_iter();
            assert!(save_keys(None, &level.entities, id, keys).is_none());
        }
        assert_eq!(alone.len(), KEYS.len(), "{alone:?}");
    }

    /// The modifiers of an effect are saved while it lasts (Vanilla does not add them again on
    /// load) and end with it, also when a Vanilla save brought them.
    #[test]
    fn the_modifiers_of_effects_are_saved_as_long_as_the_effect() {
        let slowed = r#"{id:"minecraft:cow",UUID:[I;0,0,0,7],Pos:[2.5d,1.0d,0.5d],
            active_effects:[{id:"minecraft:slowness",duration:100,amplifier:1b}],
            attributes:[{id:"minecraft:movement_speed",base:0.2d,modifiers:[
                {id:"minecraft:effect.slowness",amount:-0.3d,operation:"add_multiplied_total"},
                {id:"p:kept",amount:0.0d,operation:"add_value"}]}]}"#;
        let mut level = crate::level::tests::flat_level();
        assert!(level.load_entity(soulshale_nbt::snbt::parse_compound(slowed).unwrap()));
        let cow = level.entities.store.by_uuid(7).unwrap();
        let saved = |level: &crate::state::Level| {
            let saved = level.save_entity(cow).unwrap();
            soulshale_nbt::snbt::to_string(saved.get("attributes").unwrap())
        };
        let text = saved(&level);
        assert_eq!(text.matches("minecraft:effect.slowness").count(), 1);
        assert!(text.contains("p:kept"));
        level.entities.mob_mut(cow).unwrap().effects.take_all();
        let text = saved(&level);
        assert!(!text.contains("minecraft:effect.slowness") && text.contains("p:kept"));
    }

    /// Vanilla does not add the modifiers of the effects it loads: a mob whose effect came by NBT
    /// keeps its speed and is saved without a modifier until the effect is given again.
    #[test]
    fn an_effect_loaded_without_its_modifier_changes_no_attribute() {
        let given = r#"{id:"minecraft:zombie",UUID:[I;0,0,0,7],Pos:[2.5d,1.0d,0.5d],
            active_effects:[{id:"minecraft:speed",duration:999999,amplifier:0b}],
            attributes:[{id:"minecraft:movement_speed",base:0.23d}]}"#;
        let mut level = crate::level::tests::flat_level();
        assert!(level.load_entity(soulshale_nbt::snbt::parse_compound(given).unwrap()));
        let zombie = level.entities.store.by_uuid(7).unwrap();
        let saved = |level: &crate::state::Level| {
            let saved = level.save_entity(zombie).unwrap();
            assert!(saved.get("active_effects").is_some());
            soulshale_nbt::snbt::to_string(saved.get("attributes").unwrap())
        };
        let speed =
            |level: &crate::state::Level| level.entities.mob(zombie).unwrap().attrs.movement_speed;
        assert!((speed(&level) - 0.23).abs() < 1.0e-9);
        assert!(!saved(&level).contains("minecraft:effect.speed"));
        let effects = &mut level.entities.mob_mut(zombie).unwrap().effects;
        let effect = effects.iter().next().unwrap().clone();
        effects.force_add(effect);
        assert_eq!(saved(&level).matches("minecraft:effect.speed").count(), 1);
    }

    /// `/data` that takes the effects of a living mob away ends them, but Vanilla leaves what they
    /// changed: the modifier stays and is saved, until the effect is given again and ends.
    #[test]
    fn an_effect_removed_by_nbt_leaves_its_modifier() {
        use crate::effect::{EffectInstance, MobEffect};
        use crate::status::attribute::Attribute;
        let given = r#"{id:"minecraft:zombie",UUID:[I;0,0,0,7],Pos:[2.5d,1.0d,0.5d]}"#;
        let mut level = crate::level::tests::flat_level();
        assert!(level.load_entity(soulshale_nbt::snbt::parse_compound(given).unwrap()));
        let id = level.entities.store.by_uuid(7).unwrap();
        let speed = |level: &crate::state::Level| {
            let m = level.entities.mob(id).unwrap();
            m.effects.modifiers.value(Attribute::MOVEMENT_SPEED, 1.0)
        };
        let effect = EffectInstance::new(MobEffect::SPEED, 999, 0);
        let mob = level.entities.mob_mut(id).unwrap();
        mob.effects.force_add(effect.clone());
        let mut tag = level.save_entity(id).unwrap();
        tag.remove("active_effects");
        let fast = speed(&level);
        assert!(fast > 1.1);
        crate::mob::apply_mob(&mut level.entities, id, &tag);
        assert!(level.entities.mob(id).unwrap().effects.is_empty());
        assert!((speed(&level) - fast).abs() < 1.0e-9);

        // Saved and loaded it is still there.
        let saved = level.save_entity(id).unwrap();
        assert!(saved.get("active_effects").is_none());
        let mut level = crate::level::tests::flat_level();
        assert!(level.load_entity(saved));
        let id = level.entities.store.by_uuid(7).unwrap();
        let effects = &mut level.entities.mob_mut(id).unwrap().effects;
        assert!(effects.modifiers.value(Attribute::MOVEMENT_SPEED, 1.0) > 1.1);
        effects.force_add(effect);
        effects.remove(MobEffect::SPEED);
        assert!(effects.modifiers.value(Attribute::MOVEMENT_SPEED, 1.0) < 1.05);
    }
}
