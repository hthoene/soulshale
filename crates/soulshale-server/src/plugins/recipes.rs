//! `soulshale.recipes` for plugins (ABI 2): the loaded recipes, recipes plugins add (as
//! recipe files of the plugin's namespace, through the same recipe manager) and the recipes
//! players have discovered.

use serde_json::{Map, Value};
use soulshale_abi::v2::recipes::{
    PatternKey, Recipe, RecipeChoice, RecipeIngredient, choice_kind, recipe_category, recipe_type,
};
use soulshale_abi::v2::{Items, Str, Uuid as AbiUuid};
use soulshale_data::registry::ITEM;
use soulshale_game::item::ItemStack;
use soulshale_game::recipe::{CookingKind, Crafting, Ingredient, Recipes, Smithing};
use soulshale_nbt::Tag;
use soulshale_plugin_host::v2::{
    Caller, Error, RecipesGlobal, RecipesRead, RecipesWrite, Result, generate,
};

use super::{LevelView, PluginWorld, ReadWorld, Services};
use crate::global::Global;

/// A recipe id: `namespace:path`; without a namespace `default`'s.
fn qualified(key: &str, default: &str) -> Result<String> {
    let (namespace, path) = key.split_once(':').unwrap_or((default, key));
    let valid = |s: &str, slash: bool| {
        !s.is_empty()
            && s.bytes().all(|b| {
                b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || matches!(b, b'_' | b'-' | b'.')
                    || (slash && b == b'/')
            })
    };
    if valid(namespace, false) && valid(path, true) {
        Ok(format!("{namespace}:{path}"))
    } else {
        Err(Error::invalid("the key is no resource location"))
    }
}

// ----- Records to recipe files

/// The JSON of an NBT value, as Vanilla's codecs read both.
fn json_of(tag: &Tag) -> Value {
    match tag {
        Tag::Byte(v) => Value::from(*v),
        Tag::Short(v) => Value::from(*v),
        Tag::Int(v) => Value::from(*v),
        Tag::Long(v) => Value::from(*v),
        Tag::Float(v) => Value::from(*v),
        Tag::Double(v) => Value::from(*v),
        Tag::String(v) => Value::from(v.as_str()),
        Tag::ByteArray(v) => Value::from(v.clone()),
        Tag::IntArray(v) => Value::from(v.clone()),
        Tag::LongArray(v) => Value::from(v.clone()),
        Tag::List(l) => Value::Array(l.0.iter().map(json_of).collect()),
        Tag::Compound(c) => Value::Object(
            c.iter()
                .map(|(k, v)| (k.to_owned(), json_of(v)))
                .collect::<Map<String, Value>>(),
        ),
    }
}

/// An `ItemStackTemplate` of a stack: `{"id", "count", "components"}`.
fn template(stack: &ItemStack) -> Result<Value> {
    if stack.is_empty() {
        return Err(Error::invalid("the result is empty"));
    }
    Ok(json_of(&Tag::Compound(super::items::compound_of(stack))))
}

/// An ingredient: `"item"`, `["item", ...]` or `"#tag"`.
fn ingredient_json(ingredient: &RecipeIngredient) -> Result<Value> {
    // SAFETY: the plugin's choices and their strings are valid for the call.
    let choices = unsafe { generate::items_arg(ingredient.choices) };
    let mut items = Vec::new();
    for choice in choices {
        // SAFETY: as above.
        let key = qualified(unsafe { generate::str_arg(choice.key) }?, "minecraft")?;
        match choice.kind {
            choice_kind::TAG if choices.len() == 1 => return Ok(Value::from(format!("#{key}"))),
            choice_kind::TAG => {
                return Err(Error::invalid("a tag is an ingredient's only choice"));
            }
            choice_kind::ITEM => items.push(Value::from(key)),
            _ => return Err(Error::invalid("unknown choice kind")),
        }
    }
    match items.len() {
        0 => Err(Error::invalid("an ingredient without choices")),
        1 => Ok(items.remove(0)),
        _ => Ok(Value::Array(items)),
    }
}

fn category_name(category: u32, cooking: bool) -> Option<&'static str> {
    Some(match category {
        recipe_category::BUILDING if !cooking => "building",
        recipe_category::REDSTONE if !cooking => "redstone",
        recipe_category::EQUIPMENT if !cooking => "equipment",
        recipe_category::FOOD if cooking => "food",
        recipe_category::BLOCKS if cooking => "blocks",
        recipe_category::MISC => "misc",
        _ => return None,
    })
}

fn category_code(name: &str) -> u32 {
    match name {
        "building" => recipe_category::BUILDING,
        "redstone" => recipe_category::REDSTONE,
        "equipment" => recipe_category::EQUIPMENT,
        "misc" => recipe_category::MISC,
        "food" => recipe_category::FOOD,
        "blocks" => recipe_category::BLOCKS,
        _ => recipe_category::UNKNOWN,
    }
}

/// The recipe file of a plugin's record.
fn recipe_json(r: &Recipe, result: &ItemStack) -> Result<Value> {
    // SAFETY: the plugin's record is valid for the call.
    let (group, ingredients, pattern, keys, trim) = unsafe {
        (
            generate::str_arg(r.group)?,
            generate::items_arg(r.ingredients),
            generate::items_arg(r.pattern),
            generate::items_arg(r.keys),
            generate::str_arg(r.trim_pattern)?,
        )
    };
    let ing = |i: usize| -> Result<Value> {
        ingredients
            .get(i)
            .ok_or_else(|| Error::invalid("too few ingredients"))
            .and_then(ingredient_json)
    };
    let cooking = matches!(
        r.recipe_type,
        recipe_type::SMELTING
            | recipe_type::BLASTING
            | recipe_type::SMOKING
            | recipe_type::CAMPFIRE_COOKING
    );
    let mut m = Map::new();
    let kind = match r.recipe_type {
        recipe_type::SHAPED => {
            let mut rows = Vec::new();
            for row in pattern {
                // SAFETY: as above.
                rows.push(Value::from(unsafe { generate::str_arg(*row) }?));
            }
            let mut symbols = Map::new();
            for k in keys {
                let symbol = char::from_u32(k.symbol)
                    .filter(|c| *c != ' ')
                    .ok_or_else(|| Error::invalid("a pattern symbol is no character"))?;
                symbols.insert(symbol.to_string(), ingredient_json(&k.ingredient)?);
            }
            m.insert("pattern".to_owned(), Value::Array(rows));
            m.insert("key".to_owned(), Value::Object(symbols));
            "crafting_shaped"
        }
        recipe_type::SHAPELESS => {
            let list = ingredients
                .iter()
                .map(ingredient_json)
                .collect::<Result<Vec<_>>>()?;
            m.insert("ingredients".to_owned(), Value::Array(list));
            "crafting_shapeless"
        }
        recipe_type::TRANSMUTE => {
            m.insert("input".to_owned(), ing(0)?);
            m.insert("material".to_owned(), ing(1)?);
            "crafting_transmute"
        }
        recipe_type::SMELTING => "smelting",
        recipe_type::BLASTING => "blasting",
        recipe_type::SMOKING => "smoking",
        recipe_type::CAMPFIRE_COOKING => "campfire_cooking",
        recipe_type::STONECUTTING => {
            m.insert("ingredient".to_owned(), ing(0)?);
            "stonecutting"
        }
        recipe_type::SMITHING_TRANSFORM | recipe_type::SMITHING_TRIM => {
            m.insert("template".to_owned(), ing(0)?);
            m.insert("base".to_owned(), ing(1)?);
            m.insert("addition".to_owned(), ing(2)?);
            if r.recipe_type == recipe_type::SMITHING_TRIM {
                m.insert(
                    "pattern".to_owned(),
                    Value::from(qualified(trim, "minecraft")?),
                );
                "smithing_trim"
            } else {
                "smithing_transform"
            }
        }
        _ => return Err(Error::invalid("unknown recipe type")),
    };
    if cooking {
        m.insert("ingredient".to_owned(), ing(0)?);
        m.insert("experience".to_owned(), Value::from(r.experience));
        m.insert("cookingtime".to_owned(), Value::from(r.cooking_time));
    }
    if r.recipe_type != recipe_type::SMITHING_TRIM {
        m.insert("result".to_owned(), template(result)?);
    }
    m.insert("type".to_owned(), Value::from(format!("minecraft:{kind}")));
    if let Some(category) = category_name(r.category, cooking) {
        m.insert("category".to_owned(), Value::from(category));
    }
    if !group.is_empty() {
        m.insert("group".to_owned(), Value::from(group));
    }
    if r.show_notification == 0 {
        m.insert("show_notification".to_owned(), Value::Bool(false));
    }
    Ok(Value::Object(m))
}

/// `Bukkit.addRecipe`: checks the recipe with the recipe manager and adds it; the recipes are
/// rebuilt at the next tick.
pub(super) fn add(global: &Global, id: String, json: Value) -> Result<bool> {
    let game = global.game();
    if game.recipes.contains(&id) || global.packs.plugin_recipes.contains(&id) {
        return Ok(false);
    }
    let tags = std::sync::Arc::clone(&game.item_tags);
    Recipes::check(&id, &json, &|tag| {
        tags.get(tag).cloned().unwrap_or_default()
    })
    .map_err(|e| Error::invalid(format!("the recipe manager rejects the recipe: {e}")))?;
    if !global.packs.plugin_recipes.insert(id, json) {
        return Ok(false);
    }
    crate::plugin_recipes::changed(global);
    Ok(true)
}

// ----- Loaded recipes to records

/// A loaded recipe in the record's terms, with owned strings.
#[derive(Default)]
struct Described {
    kind: u32,
    result: ItemStack,
    pattern: Vec<String>,
    keys: Vec<(u32, Vec<String>)>,
    ingredients: Vec<Vec<String>>,
    experience: f32,
    cooking_time: i32,
    trim_pattern: String,
}

fn names(i: &Ingredient) -> Vec<String> {
    i.items()
        .iter()
        .filter_map(|&id| ITEM.name(id).map(str::to_owned))
        .collect()
}

fn describe_crafting(kind: &Crafting) -> Described {
    match kind {
        Crafting::Shaped {
            width,
            height,
            cells,
            ingredients,
            result,
            ..
        } => {
            let symbol = |i: usize| {
                char::from_u32(u32::from(b'A') + u32::try_from(i).unwrap_or(0)).unwrap_or('?')
            };
            let pattern = (0..*height)
                .map(|y| {
                    (0..*width)
                        .map(|x| {
                            cells
                                .get(y * width + x)
                                .copied()
                                .flatten()
                                .map_or(' ', symbol)
                        })
                        .collect()
                })
                .collect();
            let keys = ingredients
                .iter()
                .enumerate()
                .map(|(i, ing)| (u32::from(symbol(i)), names(ing)))
                .collect();
            Described {
                kind: recipe_type::SHAPED,
                result: result.clone(),
                pattern,
                keys,
                ..Described::default()
            }
        }
        Crafting::Shapeless {
            ingredients,
            result,
        } => Described {
            kind: recipe_type::SHAPELESS,
            result: result.clone(),
            ingredients: ingredients.iter().map(names).collect(),
            ..Described::default()
        },
        Crafting::Transmute {
            input,
            material,
            result,
            ..
        } => {
            let item = result
                .item()
                .or_else(|| input.items().first().copied())
                .unwrap_or(0);
            Described {
                kind: recipe_type::TRANSMUTE,
                result: ItemStack::new(item, result.count()),
                ingredients: vec![names(input), names(material)],
                ..Described::default()
            }
        }
        _ => Described::default(),
    }
}

/// A loaded recipe by id; `None` for an unknown one.
fn describe(recipes: &Recipes, id: &str) -> Option<Described> {
    if let Some(r) = recipes.crafting.iter().find(|r| r.id == id) {
        return Some(describe_crafting(&r.kind));
    }
    if let Some(c) = recipes.cooking.iter().find(|c| c.id == id) {
        return Some(Described {
            kind: match c.kind {
                CookingKind::Smelting => recipe_type::SMELTING,
                CookingKind::Blasting => recipe_type::BLASTING,
                CookingKind::Smoking => recipe_type::SMOKING,
                CookingKind::Campfire => recipe_type::CAMPFIRE_COOKING,
            },
            result: c.result.clone(),
            ingredients: vec![names(&c.ingredient)],
            experience: c.experience,
            cooking_time: c.cooking_time,
            ..Described::default()
        });
    }
    if let Some(s) = recipes.stonecutting.iter().find(|s| s.id == id) {
        return Some(Described {
            kind: recipe_type::STONECUTTING,
            result: s.result.clone(),
            ingredients: vec![names(&s.ingredient)],
            ..Described::default()
        });
    }
    let (_, smithing) = recipes.smithing.iter().find(|(i, _)| i == id)?;
    Some(match smithing {
        Smithing::Transform {
            template,
            base,
            addition,
            result,
        } => Described {
            kind: recipe_type::SMITHING_TRANSFORM,
            result: result.clone(),
            ingredients: [template, base, addition]
                .into_iter()
                .map(|i| i.as_ref().map(names).unwrap_or_default())
                .collect(),
            ..Described::default()
        },
        Smithing::Trim {
            template,
            base,
            addition,
            pattern,
        } => Described {
            kind: recipe_type::SMITHING_TRIM,
            ingredients: vec![names(template), names(base), names(addition)],
            trim_pattern: pattern.clone(),
            ..Described::default()
        },
    })
}

fn choices(items: &[String]) -> Vec<RecipeChoice> {
    items
        .iter()
        .map(|key| RecipeChoice {
            kind: choice_kind::ITEM,
            key: Str::new(key),
        })
        .collect()
}

/// Writes a loaded recipe as a record (its result as a new handle).
fn info(
    services: &Services,
    global: &Global,
    id: &str,
    out: &mut dyn FnMut(&Recipe),
) -> Result<()> {
    let game = global.game();
    let d = describe(&game.recipes, id).ok_or_else(|| Error::not_found("no such recipe"))?;
    let info = game.recipes.info.get(id);
    let group = info.and_then(|i| i.group.as_deref()).unwrap_or("");
    let category = info
        .and_then(|i| i.category.as_deref())
        .map_or(recipe_category::UNKNOWN, category_code);
    let ingredient_choices: Vec<Vec<RecipeChoice>> =
        d.ingredients.iter().map(|i| choices(i)).collect();
    let ingredients: Vec<RecipeIngredient> = ingredient_choices
        .iter()
        .map(|c| RecipeIngredient {
            choices: Items::new(c),
        })
        .collect();
    let key_choices: Vec<Vec<RecipeChoice>> = d.keys.iter().map(|(_, i)| choices(i)).collect();
    let keys: Vec<PatternKey> = d
        .keys
        .iter()
        .zip(&key_choices)
        .map(|((symbol, _), c)| PatternKey {
            symbol: *symbol,
            ingredient: RecipeIngredient {
                choices: Items::new(c),
            },
        })
        .collect();
    let pattern: Vec<Str> = d.pattern.iter().map(|r| Str::new(r)).collect();
    let result = if d.result.is_empty() {
        soulshale_abi::v2::item_stack::EMPTY
    } else {
        services.stacks.insert(d.result.clone())?
    };
    out(&Recipe {
        size: soulshale_abi::size_of::<Recipe>(),
        key: Str::new(id),
        recipe_type: d.kind,
        category,
        group: Str::new(group),
        result,
        pattern: Items::new(&pattern),
        keys: Items::new(&keys),
        ingredients: Items::new(&ingredients),
        experience: d.experience,
        cooking_time: d.cooking_time,
        show_notification: u32::from(info.is_none_or(|i| i.notify)),
        trim_pattern: Str::new(&d.trim_pattern),
    });
    Ok(())
}

impl RecipesGlobal for Services {
    fn list(&self, _caller: &Caller<'_>, out: &mut dyn FnMut(&Str)) -> Result<()> {
        let game = self.live()?.game();
        for id in game.recipes.info.keys() {
            out(&Str::new(id));
        }
        Ok(())
    }

    fn info(&self, _caller: &Caller<'_>, key: &str, out: &mut dyn FnMut(&Recipe)) -> Result<()> {
        info(self, &*self.live()?, &qualified(key, "minecraft")?, out)
    }

    fn add(&self, caller: &Caller<'_>, recipe: &Recipe) -> Result<bool> {
        if (recipe.size as usize) < size_of::<Recipe>() {
            return Err(Error::invalid("the recipe record is too small"));
        }
        // SAFETY: the plugin's key is valid for the call.
        let id = qualified(unsafe { generate::str_arg(recipe.key) }?, caller.id())?;
        let result = self.stacks.get(recipe.result)?;
        add(&*self.live()?, id, recipe_json(recipe, &result)?)
    }

    fn remove(&self, caller: &Caller<'_>, key: &str) -> Result<bool> {
        let global = self.live()?;
        if !global
            .packs
            .plugin_recipes
            .remove(&qualified(key, caller.id())?)
        {
            return Ok(false);
        }
        crate::plugin_recipes::changed(&global);
        Ok(true)
    }
}

// ----- Players' recipe books

fn discovered(w: &impl ReadWorld, player: u128, out: &mut dyn FnMut(&Str)) -> Result<()> {
    let entities = w.entities()?;
    let p = entities
        .player_by_uuid(player)
        .and_then(|id| entities.player(id))
        .ok_or_else(|| Error::not_found("no such player in this world"))?;
    for id in p.recipe_book.known() {
        out(&Str::new(id));
    }
    Ok(())
}

impl RecipesRead for PluginWorld<'_> {
    fn discovered(&self, player: AbiUuid, out: &mut dyn FnMut(&Str)) -> Result<()> {
        discovered(self, player.to_u128(), out)
    }
}

impl RecipesRead for LevelView<'_> {
    fn discovered(&self, player: AbiUuid, out: &mut dyn FnMut(&Str)) -> Result<()> {
        discovered(self, player.to_u128(), out)
    }
}

impl RecipesWrite for LevelView<'_> {}

impl RecipesWrite for PluginWorld<'_> {
    /// `/recipe give` and `/recipe take` of one recipe.
    fn discover(&mut self, player: AbiUuid, key: &str, discovered: bool) -> Result<bool> {
        let key = qualified(key, "minecraft")?;
        let id = self
            .0
            .entities()
            .player_by_uuid(player.to_u128())
            .ok_or_else(|| Error::not_found("no such player in this world"))?;
        // `awardRecipes` with Bukkit's `PlayerRecipeDiscoverEvent`, as Paper's `discoverRecipe`.
        let kinds = [soulshale_abi::v2::events::event::RECIPE_DISCOVER];
        let entities = self.0.entities_mut();
        let changed =
            soulshale_game::player::with_player_hooks(entities, id, &kinds, |p, events| {
                if discovered {
                    p.unlock_recipes(events, &[&key])
                } else {
                    p.lock_recipes(&[&key])
                }
            })
            .ok_or_else(|| Error::not_found("no such player"))?;
        Ok(changed > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nbt_becomes_json() {
        let c = soulshale_nbt::Compound::new()
            .with("id", Tag::String("minecraft:stone".to_owned()))
            .with("count", Tag::Int(3))
            .with("flag", Tag::Byte(1));
        assert_eq!(
            json_of(&Tag::Compound(c)),
            serde_json::json!({"id": "minecraft:stone", "count": 3, "flag": 1})
        );
    }

    #[test]
    fn keys_take_the_namespace() {
        assert_eq!(
            qualified("torch", "myplugin").ok().as_deref(),
            Some("myplugin:torch")
        );
        assert!(qualified("Bad Key", "myplugin").is_err());
    }
}
