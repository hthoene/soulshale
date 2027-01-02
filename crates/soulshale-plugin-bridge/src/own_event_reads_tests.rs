//! What a plugin reads of a player inside that player's own events, where its data is out of its
//! world, is what it reads of it otherwise: every property, and the reads beside them.

use std::sync::Arc;

use soulshale_abi::{Uuid, Value, entities::prop, value_tag};
use soulshale_base::Vec3;
use soulshale_config::GameMode;
use soulshale_game::hooks::{GameHooks, HookWorld};
use soulshale_game::level::Level;
use soulshale_game::player::PlayerData;
use soulshale_plugin_host::api::{EntitiesRead, PlayersRead};
use soulshale_world::entity::{EntityFlags, EntityId, Rotation};

use crate::LevelView;
use crate::items::Stacks;

const PLAYER: Uuid = Uuid::from_u128(1);
const KILLER: u128 = 2;
/// Past the highest property there is.
const PROPERTIES: std::ops::Range<u32> = 0..1000;

/// A plugin that listens.
struct Listening;

impl GameHooks for Listening {
    fn listens(&self) -> bool {
        true
    }
}

fn level_with_player() -> (Level, EntityId) {
    let mut level = crate::test_level::flat_level();
    level.set_hooks(Arc::new(Listening));
    let ids = Arc::clone(level.network_ids_arc());
    let [id, killer] = [PLAYER.to_u128(), KILLER].map(|uuid| {
        let at = Vec3::new(1.5, -60.0, 2.5);
        let data = PlayerData::placeholder();
        (level.entities).spawn_player(&ids, uuid, at, Rotation::default(), data)
    });
    if let Some(mut e) = level.entities.store.get_mut(id) {
        e.set_flags(EntityFlags::CROUCHING, true);
    }
    let p = level.entities.player_mut(id).expect("player");
    p.previous_game_mode = Some(GameMode::Creative);
    p.inventory.selected = 5;
    p.connection.camera = Some(killer);
    let paper = &mut p.connection.paper;
    (paper.transferred, paper.jumping) = (true, true);
    paper.flying_fall_damage = Some(true);
    (paper.view_distance, paper.simulation_distance) = (Some(7), Some(6));
    let s = &mut p.survival;
    (s.health, s.absorption, s.air) = (7.5, 2.0, 120);
    (s.take_xp_delay, s.score, s.y_body_rot) = (9, 12, 33.0);
    s.origin = Some(Vec3::new(4.0, 5.0, 6.0));
    s.fishing = Some(killer);
    s.last_hurt_by_player = Some((Some(killer), 50));
    (s.xp.level, s.xp.seed, s.food.food_level) = (4, 99, 11);
    (s.arrows.count, s.arrows.stingers) = (3, 2);
    (level, id)
}

/// Everything a plugin reads of [`PLAYER`], by name.
fn read(level: &Level) -> Vec<(String, String)> {
    let stacks = Stacks::default();
    let view = LevelView::new(HookWorld::of(level), 0, 0, &stacks);
    // The time since the last action goes on between two reads.
    let shown = |p: u32, v: Value| match p {
        prop::PLAYER_IDLE_MILLIS => format!("{}", v.tag == value_tag::INT),
        _ => format!("{} {} {} {:?} {:?}", v.tag, v.i, v.f, v.v, v.uuid),
    };
    let mut out: Vec<(String, String)> = PROPERTIES
        .map(|p| {
            let value = view.get(PLAYER, p).map(|v| shown(p, v));
            (format!("property {p}"), format!("{value:?}"))
        })
        .collect();
    let mut chunks = Vec::new();
    let sent = view.sent_chunks(PLAYER, &mut |&c| chunks.push(c));
    let nbt = super::entity_ops::entity_nbt(&view, PLAYER.to_u128());
    let nbt = nbt.expect("saved data");
    for key in [
        "previousPlayerGameType",
        "SelectedItemSlot",
        "recipeBook",
        "abilities",
    ] {
        assert!(nbt.get(key).is_some(), "{key}");
    }
    let mut saved: Vec<String> = nbt.iter().map(|(k, v)| format!("{k} {v:?}")).collect();
    saved.sort_unstable();
    for (name, value) in [
        ("sent chunks", format!("{sent:?} {chunks:?}")),
        ("camera", format!("{:?}", view.spectator_target(PLAYER))),
        (
            "cooldown",
            format!("{:?}", view.cooldown(PLAYER, "minecraft:ender_pearl")),
        ),
        (
            "state",
            format!("{:?}", view.state(PLAYER).map(|s| s.flags)),
        ),
        ("saved data", saved.join("\n")),
    ] {
        out.push((name.to_owned(), value));
    }
    out
}

#[test]
fn a_players_own_event_reads_what_its_world_reads() {
    let (mut level, id) = level_with_player();
    let world = read(&level);
    for p in [
        prop::RIPTIDING,
        prop::KILLER,
        prop::PLAYER_FISHING,
        prop::MOVE_FORWARDS,
    ] {
        let (name, value) = &world[usize::try_from(p).expect("small")];
        assert!(value.starts_with("Ok"), "{name}: {value}");
    }
    let mut taken = level.entities.take_player(id).expect("the player");
    let own = taken.data.lend_to(&mut level, id, |level| read(level));
    level.entities.return_player(taken);
    let differ: Vec<_> = world.iter().zip(&own).filter(|(a, b)| a != b).collect();
    assert!(
        differ.is_empty(),
        "in its world, in its own event: {differ:#?}"
    );
    assert_eq!(read(&level), world);
}
