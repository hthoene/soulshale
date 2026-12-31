//! What a block entity's saved NBT looks like after a template loaded data into it
//! (`BlockEntity.loadWithComponents` then `saveWithoutMetadata`): Soulshale keeps block
//! entities as NBT, so the fields Vanilla fills with defaults on load and writes back on save,
//! and the forms its codecs write (plain text components as strings), are applied here.
//!
//! A data pack may give only part of the data (a processor's `append_static` with nothing but
//! the `SpawnData` of a spawner). Structure, jigsaw and test blocks keep the data as it is, and
//! so do keys Vanilla does not know.

use soulshale_data::ident::qualify;
use soulshale_data::names;
use soulshale_nbt::{Compound, List, Tag};

/// Normalises `nbt` (a block entity of type `kind` after the template's data was loaded into
/// it) to what `saveWithoutMetadata` would write.
pub fn normalize_loaded(kind: &str, nbt: &mut Compound) {
    match kind {
        names::block_entity_type::SIGN | names::block_entity_type::HANGING_SIGN => sign(nbt),
        names::block_entity_type::BREWING_STAND => brewing_stand(nbt),
        names::block_entity_type::FURNACE
        | names::block_entity_type::SMOKER
        | names::block_entity_type::BLAST_FURNACE => furnace(nbt),
        names::block_entity_type::SCULK_SENSOR
        | names::block_entity_type::CALIBRATED_SCULK_SENSOR => {
            default(nbt, "last_vibration_frequency", 0_i32);
            vibration_listener(nbt);
        }
        names::block_entity_type::SCULK_SHRIEKER => {
            default(nbt, "warning_level", 0_i32);
            vibration_listener(nbt);
        }
        names::block_entity_type::VAULT => vault(nbt),
        names::block_entity_type::MOB_SPAWNER => spawner(nbt),
        names::block_entity_type::TRIAL_SPAWNER => trial_spawner(nbt),
        names::block_entity_type::CHEST
        | names::block_entity_type::TRAPPED_CHEST
        | names::block_entity_type::BARREL
        | names::block_entity_type::DISPENSER
        | names::block_entity_type::DROPPER => container(nbt),
        names::block_entity_type::SHULKER_BOX => {
            container(nbt);
            // `saveAllItems(output, items, false)`.
            if matches!(nbt.get("Items"), Some(Tag::List(items)) if items.0.is_empty()) {
                nbt.remove("Items");
            }
        }
        names::block_entity_type::HOPPER => {
            container(nbt);
            default(nbt, "TransferCooldown", -1_i32);
        }
        names::block_entity_type::CRAFTER => {
            container(nbt);
            default(nbt, "crafting_ticks_remaining", 0_i32);
            default(nbt, "disabled_slots", Tag::IntArray(Vec::new()));
            default(nbt, "triggered", 0_i32);
        }
        names::block_entity_type::DECORATED_POT => {
            single_item(nbt);
            if matches!(nbt.get("sherds"), Some(Tag::Compound(sherds)) if sherds.is_empty()) {
                nbt.remove("sherds");
            }
        }
        names::block_entity_type::BRUSHABLE_BLOCK => {
            single_item(nbt);
            // Loaded, but only written for clients.
            nbt.remove("hit_direction");
        }
        names::block_entity_type::BEEHIVE => default(nbt, "bees", List::default()),
        names::block_entity_type::CAMPFIRE => {
            items(nbt);
            cooking_times(nbt, "CookingTimes");
            cooking_times(nbt, "CookingTotalTimes");
        }
        names::block_entity_type::CHISELED_BOOKSHELF => {
            items(nbt);
            default(nbt, "last_interacted_slot", -1_i32);
        }
        names::block_entity_type::SHELF => {
            items(nbt);
            default(nbt, "align_items_to_bottom", false);
        }
        names::block_entity_type::LECTERN => {
            if nbt.get("Book").is_some() {
                default(nbt, "Page", 0_i32);
            } else {
                nbt.remove("Page");
            }
        }
        names::block_entity_type::COMPARATOR => default(nbt, "OutputSignal", 0_i32),
        names::block_entity_type::COMMAND_BLOCK => command_block(nbt),
        names::block_entity_type::SCULK_CATALYST => default(nbt, "cursors", List::default()),
        names::block_entity_type::POTENT_SULFUR => default(nbt, "countdown", -1_i32),
        names::block_entity_type::END_GATEWAY => default(nbt, "Age", 0_i64),
        // The levels are counted anew, never loaded.
        names::block_entity_type::BEACON => nbt.insert("Levels", 0_i32),
        _ => {}
    }
    // `saveWithoutMetadata` always writes the components.
    default(nbt, "components", Compound::new());
}

/// `BaseSpawner.load`/`save`: all numbers as shorts; without potentials the spawn data is the
/// only one.
fn spawner(nbt: &mut Compound) {
    for (name, default) in [
        ("Delay", 20),
        ("MinSpawnDelay", 200),
        ("MaxSpawnDelay", 800),
        ("SpawnCount", 4),
        ("MaxNearbyEntities", 6),
        ("RequiredPlayerRange", 16),
        ("SpawnRange", 4),
    ] {
        #[allow(clippy::cast_possible_truncation, reason = "Java's cast to short")]
        let value = nbt
            .get(name)
            .and_then(Tag::as_i64)
            .map_or(default, |v| v as i16);
        nbt.insert(name, value);
    }
    let data = match nbt.remove("SpawnData") {
        // `entity` is a required field of `SpawnData.CODEC`.
        Some(Tag::Compound(mut data)) => {
            if let Some(Tag::Compound(entity)) = data.get_mut("entity") {
                qualify_key(entity, "id");
                nbt.insert("SpawnData", data.clone());
                Some(data)
            } else {
                None
            }
        }
        _ => None,
    };
    if !matches!(nbt.get("SpawnPotentials"), Some(Tag::List(_))) {
        let data = data.unwrap_or_else(|| Compound::new().with("entity", Compound::new()));
        let only = Compound::new().with("data", data).with("weight", 1_i32);
        nbt.insert("SpawnPotentials", List(vec![Tag::Compound(only)]));
    }
}

/// `TrialSpawner.FullConfig.MAP_CODEC` leaves out the numbers that hold their default.
fn trial_spawner(nbt: &mut Compound) {
    for (name, default) in [
        ("target_cooldown_length", 36000),
        ("required_player_range", 14),
    ] {
        if nbt.get(name).and_then(Tag::as_i64) == Some(default) {
            nbt.remove(name);
        }
    }
}

/// `RandomizableContainer.tryLoadLootTable`/`trySaveLootTable`: whether there is a loot table.
/// Its seed is written unless 0, and never without a table.
fn loot_table(nbt: &mut Compound) -> bool {
    let table = matches!(nbt.get("LootTable"), Some(Tag::String(_)));
    if table {
        qualify_key(nbt, "LootTable");
    } else {
        nbt.remove("LootTable");
    }
    if !table || nbt.get("LootTableSeed").and_then(Tag::as_i64) == Some(0) {
        nbt.remove("LootTableSeed");
    }
    table
}

/// A container with a loot table loads no items; one without always writes its list.
fn container(nbt: &mut Compound) {
    if loot_table(nbt) {
        nbt.remove("Items");
    } else {
        items(nbt);
    }
}

/// Decorated pots and brushable blocks: a loot table or one `item`.
fn single_item(nbt: &mut Compound) {
    if loot_table(nbt) {
        nbt.remove("item");
    }
}

/// `CampfireBlockEntity`: always four times.
fn cooking_times(nbt: &mut Compound, name: &str) {
    let mut times = match nbt.remove(name) {
        Some(Tag::IntArray(times)) => times,
        _ => Vec::new(),
    };
    times.resize(4, 0);
    nbt.insert(name, Tag::IntArray(times));
}

/// `CommandBlockEntity` and `BaseCommandBlock`.
fn command_block(nbt: &mut Compound) {
    default(nbt, "Command", "");
    default(nbt, "SuccessCount", 0_i32);
    default(nbt, "TrackOutput", true);
    default(nbt, "UpdateLastExecution", true);
    default(nbt, "powered", false);
    default(nbt, "conditionMet", false);
    default(nbt, "auto", false);
}

/// `Identifier.CODEC` writes the namespace.
fn qualify_key(nbt: &mut Compound, name: &str) {
    if let Some(Tag::String(id)) = nbt.get_mut(name) {
        *id = qualify(id).into_owned();
    }
}

/// `VaultConfig.CODEC` leaves out the fields that hold their default (`lenientOptionalFieldOf`).
fn vault(nbt: &mut Compound) {
    default(nbt, "shared_data", Compound::new());
    default(nbt, "server_data", Compound::new());
    let Some(Tag::Compound(mut config)) = nbt.remove("config") else {
        // `VaultConfig.DEFAULT`: only its key is not a default of the codec.
        let key = Compound::new()
            .with("id", names::item::TRIAL_KEY)
            .with("count", 1_i32);
        nbt.insert("config", Compound::new().with("key_item", key));
        return;
    };
    if config.get("loot_table").and_then(Tag::as_str)
        == Some(names::loot_table::CHESTS_TRIAL_CHAMBERS_REWARD)
    {
        config.remove("loot_table");
    }
    for (name, default) in [("activation_range", 4.0), ("deactivation_range", 4.5)] {
        if matches!(config.get(name), Some(Tag::Double(v)) if *v == default) {
            config.remove(name);
        }
    }
    nbt.insert("config", config);
}

/// Inserts `value` under `name` unless the key is present (`input.getXOr(name, default)` then
/// `output.putX(name, value)`).
fn default(nbt: &mut Compound, name: &str, value: impl Into<Tag>) {
    if nbt.get(name).is_none() {
        nbt.insert(name, value);
    }
}

/// `ContainerHelper.saveAllItems(output, items)`: the list is always written.
fn items(nbt: &mut Compound) {
    default(nbt, "Items", List::default());
}

/// `BrewingStandBlockEntity.loadAdditional`/`saveAdditional`.
fn brewing_stand(nbt: &mut Compound) {
    default(nbt, "BrewTime", 0_i32);
    default(nbt, "total_brew_time", 400_i32);
    items(nbt);
    default(nbt, "Fuel", 0_i32);
    default(nbt, "total_fuel", 20_i32);
    default(nbt, "speed_multiplier", 1.0_f32);
}

/// `AbstractFurnaceBlockEntity.loadAdditional`/`saveAdditional`.
fn furnace(nbt: &mut Compound) {
    default(nbt, "cooking_time_spent", 0_i32);
    default(nbt, "cooking_total_time", 0_i32);
    default(nbt, "lit_time_remaining", 0_i32);
    default(nbt, "lit_total_time", 0_i32);
    default(nbt, "speed_multiplier", 1.0_f32);
    items(nbt);
    default(nbt, "RecipesUsed", Compound::new());
}

/// The `listener` of `SculkSensorBlockEntity` and `SculkShriekerBlockEntity`
/// (`VibrationSystem.Data.CODEC`): a fresh `VibrationSystem.Data` when the template has none
/// (no event, a selector without candidate, no delay). A template's own listener is kept.
fn vibration_listener(nbt: &mut Compound) {
    default(
        nbt,
        "listener",
        Compound::new()
            .with("selector", Compound::new().with("tick", -1_i64))
            .with("event_delay", 0_i32),
    );
}

/// `SignBlockEntity.loadAdditional`/`saveAdditional`: both texts through `SignText.CODEC`,
/// `is_waxed` always, `allow_op_features` only when set.
fn sign(nbt: &mut Compound) {
    if matches!(nbt.get("allow_op_features"), Some(Tag::Byte(0))) {
        nbt.remove("allow_op_features");
    }
    for side in ["front_text", "back_text"] {
        let text = match nbt.remove(side) {
            Some(Tag::Compound(text)) => sign_text(text),
            _ => sign_text(Compound::new()),
        };
        nbt.insert(side, text);
    }
    default(nbt, "is_waxed", false);
}

/// `SignText.CODEC` round trip: four messages, `filtered_messages` only when they differ,
/// `color` and `has_glowing_text` always.
fn sign_text(mut text: Compound) -> Compound {
    let empty = || List(vec![Tag::String(String::new()); 4]);
    let messages = match text.remove("messages") {
        Some(Tag::List(list)) if list.0.len() == 4 => collapse_components(list),
        _ => empty(),
    };
    let filtered = match text.remove("filtered_messages") {
        Some(Tag::List(list)) if list.0.len() == 4 => Some(collapse_components(list)),
        _ => None,
    };
    let mut out = Compound::new().with("messages", messages.clone());
    if let Some(filtered) = filtered
        && filtered != messages
    {
        out.insert("filtered_messages", filtered);
    }
    out.insert(
        "color",
        text.remove("color")
            .unwrap_or_else(|| Tag::String("black".into())),
    );
    out.insert(
        "has_glowing_text",
        text.remove("has_glowing_text").unwrap_or(Tag::Byte(0)),
    );
    out
}

fn collapse_components(list: List) -> List {
    List(list.0.into_iter().map(collapse_component).collect())
}

/// `ComponentSerialization.CODEC` encoding: a literal text without style or siblings is written
/// as a plain string (`Component.tryCollapseToString`).
fn collapse_component(tag: Tag) -> Tag {
    if let Tag::Compound(compound) = &tag {
        let plain = compound
            .iter()
            .all(|(key, value)| key == "text" || (key == "type" && value.as_str() == Some("text")));
        if plain && let Some(Tag::String(text)) = compound.get("text") {
            return Tag::String(text.clone());
        }
    }
    tag
}

#[cfg(test)]
mod tests {
    use super::*;
    use names::block_entity_type as kinds;
    use soulshale_nbt::snbt::parse_compound;

    fn check(kind: &str, given: &str, saved: &str) {
        let mut nbt = parse_compound(given).unwrap();
        normalize_loaded(kind, &mut nbt);
        let mut saved = parse_compound(saved).unwrap();
        saved.insert("components", Compound::new());
        let sorted = |c: &Compound| {
            let mut keys: Vec<_> = c.iter().map(|(k, v)| (k.to_owned(), v.clone())).collect();
            keys.sort_by(|a, b| a.0.cmp(&b.0));
            keys
        };
        assert_eq!(sorted(&nbt), sorted(&saved), "{kind} {given}");
        let once = nbt.clone();
        normalize_loaded(kind, &mut nbt);
        assert_eq!(sorted(&nbt), sorted(&once), "{kind}: twice changes nothing");
    }

    /// A processor that gives a spawner only its `SpawnData`.
    #[test]
    fn spawner_gets_the_values_vanilla_saves() {
        check(
            kinds::MOB_SPAWNER,
            r#"{SpawnData:{entity:{id:"husk"}}}"#,
            r#"{Delay:20s,MinSpawnDelay:200s,MaxSpawnDelay:800s,SpawnCount:4s,
                MaxNearbyEntities:6s,RequiredPlayerRange:16s,SpawnRange:4s,
                SpawnData:{entity:{id:"minecraft:husk"}},
                SpawnPotentials:[{data:{entity:{id:"minecraft:husk"}},weight:1}]}"#,
        );
        check(
            kinds::MOB_SPAWNER,
            "{Delay:0s,MinSpawnDelay:100,SpawnPotentials:[]}",
            "{Delay:0s,MinSpawnDelay:100s,MaxSpawnDelay:800s,SpawnCount:4s,
                MaxNearbyEntities:6s,RequiredPlayerRange:16s,SpawnRange:4s,SpawnPotentials:[]}",
        );
    }

    #[test]
    fn containers_keep_a_loot_table_or_their_items() {
        for kind in [kinds::CHEST, kinds::BARREL, kinds::DISPENSER] {
            check(kind, "{}", "{Items:[]}");
            check(kind, "{LootTableSeed:5L}", "{Items:[]}");
            let items = r#"{Items:[{Slot:0b,id:"minecraft:stone",count:1}]}"#;
            check(kind, items, items);
            check(
                kind,
                r#"{Items:[],LootTable:"a:b",LootTableSeed:5L}"#,
                r#"{LootTable:"a:b",LootTableSeed:5L}"#,
            );
        }
        check(kinds::SHULKER_BOX, "{Items:[]}", "{}");
        check(kinds::HOPPER, "{}", "{Items:[],TransferCooldown:-1}");
        check(
            kinds::CRAFTER,
            "{}",
            "{Items:[],crafting_ticks_remaining:0,disabled_slots:[I;],triggered:0}",
        );
        let item = r#"{item:{id:"minecraft:stone",count:1}}"#;
        for kind in [kinds::DECORATED_POT, kinds::BRUSHABLE_BLOCK] {
            check(kind, item, item);
            let table = r#"{LootTable:"a:b",LootTableSeed:5L}"#;
            check(kind, table, table);
        }
    }

    #[test]
    fn other_kinds_get_their_defaults() {
        for (kind, given, saved) in [
            (kinds::TRIAL_SPAWNER, "{required_player_range:14}", "{}"),
            (
                kinds::VAULT,
                "{}",
                r#"{config:{key_item:{id:"minecraft:trial_key",count:1}},shared_data:{},server_data:{}}"#,
            ),
            (kinds::BEEHIVE, "{}", "{bees:[]}"),
            (
                kinds::CAMPFIRE,
                "{CookingTimes:[I;7]}",
                "{Items:[],CookingTimes:[I;7,0,0,0],CookingTotalTimes:[I;0,0,0,0]}",
            ),
            (
                kinds::CHISELED_BOOKSHELF,
                "{}",
                "{Items:[],last_interacted_slot:-1}",
            ),
            (kinds::SHELF, "{}", "{Items:[],align_items_to_bottom:0b}"),
            (kinds::LECTERN, "{Page:3}", "{}"),
            (kinds::COMPARATOR, "{}", "{OutputSignal:0}"),
            (
                kinds::COMMAND_BLOCK,
                r#"{Command:"say a"}"#,
                r#"{Command:"say a",SuccessCount:0,TrackOutput:1b,UpdateLastExecution:1b,
                    powered:0b,conditionMet:0b,auto:0b}"#,
            ),
            (kinds::SCULK_CATALYST, "{}", "{cursors:[]}"),
            (kinds::POTENT_SULFUR, "{}", "{countdown:-1}"),
            (kinds::END_GATEWAY, "{}", "{Age:0L}"),
            (kinds::BEACON, "{Levels:3}", "{Levels:0}"),
        ] {
            check(kind, given, saved);
        }
    }
}
