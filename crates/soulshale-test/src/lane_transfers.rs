//! Links and transfers of the entity walk across runners on purpose: every case puts the two
//! ends of one link or transfer on both sides of the border between cell (0, 0) and cell
//! (1, 0) at x = 64, and the rounds give cell (0, 0) to a lane and everything else to the main
//! lane ([`soulshale_server::force_lanes`]) instead of joining both ends as the planner does.
//! The tick that reaches from one end to the other must escape: it finds the other end "not
//! there" and moves nothing, so that no item is lost or duplicated, no entity appears or
//! vanishes and the player is neither moved nor hurt. (A mob whose leash holder is not there
//! drops its lead as Vanilla does when the holder is gone; the knot goes with its last lead.)
//!
//! The cases are the links and transfers the walk follows to players and across entities: a
//! mob picking up an item, items merging, a pearl teleporting its owner, a leash to a knot, a
//! mob attacking its target, a vehicle placing its passengers, a merchant asking about its
//! trading player and a mob's lodestone compass reading its lodestone.

use serde_json::{Value, json};
use soulshale_game::level::Level;
use soulshale_world::entity::EntityId;

use crate::lane_identity::GangThreads;
use crate::scenario::Scenario;
use crate::server_world::ServerWorld;
use crate::world::ScenarioWorld as _;

/// Ticks before the forced rounds: passengers take their seats, the merchant gets its offers.
const SETUP_TICKS: u32 = 3;
/// Forced rounds at most (the first escape stops rounds for a while).
const FORCED_TICKS: u32 = 40;
/// The lane's cell; the main lane holds the rest.
const LANE_CELL: (i32, i32) = (0, 0);

/// One link or transfer across the border.
#[derive(Clone, Copy, Debug)]
pub struct Case {
    pub name: &'static str,
    /// Where the scenario player `p` stands (survival mode).
    player: [f64; 3],
    /// Commands of the setup; `{owner}` stands for the player's UUID as an int array.
    setup: &'static [&'static str],
    /// Scenario actions during the setup ticks (JSON objects without their tick).
    actions: &'static [&'static str],
    /// Commands right before the forced rounds.
    then: &'static [&'static str],
    /// Items whose total must stay (item entities, inventories, equipment; a leash counts as
    /// a lead).
    items: &'static [&'static str],
    /// Entity types whose number must stay.
    kinds: &'static [&'static str],
}

/// Every case.
pub const CASES: [Case; 8] = [
    Case {
        name: "a mob picks up an item",
        player: [100.5, -60.0, 40.5],
        setup: &["summon minecraft:item 64.4 -60 8.5 \
                  {Item:{id:\"minecraft:iron_sword\",count:1},PickupDelay:0s}"],
        actions: &[],
        then: &["summon minecraft:zombie 63.7 -60 8.5 {CanPickUpLoot:1b,PersistenceRequired:1b}"],
        items: &["minecraft:iron_sword"],
        kinds: &["minecraft:zombie", "minecraft:item"],
    },
    Case {
        name: "items merge",
        player: [100.5, -60.0, 40.5],
        setup: &[
            "summon minecraft:item 63.8 -60 8.5 {Item:{id:\"minecraft:apple\",count:3}}",
            "summon minecraft:item 64.3 -60 8.5 {Item:{id:\"minecraft:apple\",count:4}}",
        ],
        actions: &[],
        then: &[],
        items: &["minecraft:apple"],
        kinds: &["minecraft:item"],
    },
    Case {
        name: "a pearl teleports its owner",
        player: [66.5, -60.0, 8.5],
        setup: &[],
        actions: &[],
        then: &["summon minecraft:ender_pearl 61.5 -59.5 8.5 \
                 {Motion:[0.0,-0.6,0.0],Owner:{owner}}"],
        items: &["minecraft:ender_pearl"],
        kinds: &[],
    },
    Case {
        name: "a leash holds its mob",
        player: [100.5, -60.0, 40.5],
        setup: &[
            "setblock 65 -60 8 minecraft:oak_fence",
            "summon minecraft:cow 63.5 -60 8.5 {leash:[I;65,-60,8],PersistenceRequired:1b}",
        ],
        actions: &[],
        then: &[],
        items: &["minecraft:lead"],
        kinds: &["minecraft:cow"],
    },
    Case {
        name: "a mob attacks its target",
        player: [64.6, -60.0, 8.5],
        setup: &[],
        actions: &[],
        then: &["summon minecraft:zombie 63.4 -60 8.5 {PersistenceRequired:1b}"],
        items: &[],
        kinds: &["minecraft:zombie"],
    },
    Case {
        name: "a vehicle seats its passengers",
        player: [100.5, -60.0, 40.5],
        setup: &["summon minecraft:oak_boat 63.9 -60 8.5 \
                  {Rotation:[-90f,0f],Passengers:[{id:\"minecraft:pig\"},{id:\"minecraft:pig\"}]}"],
        actions: &[],
        then: &[],
        items: &[],
        kinds: &["minecraft:oak_boat", "minecraft:pig"],
    },
    Case {
        name: "a merchant asks about its trading player",
        player: [64.8, -60.0, 8.5],
        setup: &[
            "summon minecraft:villager 63.5 -60 8.5 {UUID:[I;0,0,9,1],NoAI:1b,\
                  VillagerData:{profession:\"minecraft:farmer\",level:1,type:\"minecraft:plains\"}}",
        ],
        actions: &[r#"{"op": "interact", "entity": "p", "target": "uuid:900000001"}"#],
        then: &[],
        items: &["minecraft:emerald"],
        kinds: &["minecraft:villager"],
    },
    Case {
        name: "a mob's compass reads its lodestone",
        player: [100.5, -60.0, 40.5],
        setup: &[
            "setblock 66 -60 8 minecraft:lodestone",
            "summon minecraft:zombie 62.5 -60 8.5 {NoAI:1b,PersistenceRequired:1b,\
                  equipment:{mainhand:{id:\"minecraft:compass\",count:1,components:{\
                  \"minecraft:lodestone_tracker\":{target:{dimension:\"minecraft:overworld\",\
                  pos:[I;66,-60,8]},tracked:1b}}}}}",
        ],
        actions: &[],
        then: &[],
        items: &["minecraft:compass"],
        kinds: &["minecraft:zombie"],
    },
];

/// Runs `case`: the forced rounds must escape and keep every total of the case and the
/// player. Returns a summary line.
pub fn check(case: &Case) -> Result<String, String> {
    let actions: Vec<Value> = case
        .actions
        .iter()
        .map(|a| {
            let mut op: Value = serde_json::from_str(a).map_err(|e| e.to_string())?;
            op["tick"] = json!(1);
            Ok(op)
        })
        .collect::<Result<_, String>>()?;
    let scenario = json!({
        "description": case.name,
        "time": 18000,
        "difficulty": "normal",
        "profile": "vanilla",
        "config": "\n[performance.region-threading]\nentity-lanes = true\n",
        "region": [[0, -64, 0], [127, -50, 63]],
        "rules": {"respawn_radius": "0"},
        "ticks": SETUP_TICKS + FORCED_TICKS,
        "entities": [{
            "name": "p",
            "type": "minecraft:player",
            "pos": case.player,
            "game_mode": "survival",
            "inventory": [[0, "minecraft:emerald", 32], [1, "minecraft:lead", 2]],
        }],
        "actions": actions,
    });
    let scenario = Scenario::parse(case.name, &scenario.to_string())?;
    let scheduler = Box::new(GangThreads {
        helpers: 1,
        shake: false,
    });
    let mut world = ServerWorld::with_scheduler(&scenario.world, scheduler)?;
    world.settle_light();
    world.add_entities(&scenario.entities, 0)?;
    world.settle_light();
    let player = world.player_id("p")?;
    let owner = uuid_array(&world, player);
    for command in case.setup {
        world.command(&command.replace("{owner}", &owner))?;
    }
    for tick in 1..=SETUP_TICKS {
        for op in scenario.actions.iter().filter(|a| a.tick == tick) {
            crate::runner::apply_action(&mut world, &scenario, op, &mut Vec::new())?;
        }
        world.step();
    }
    for command in case.then {
        world.command(&command.replace("{owner}", &owner))?;
    }
    let before = State::of(world.level(), case, player);
    let stats = world.lane_rounds();
    let (rounds_before, escapes_before) = (stats.walk_rounds + stats.player_rounds, stats.escapes);
    if escapes_before > 0 {
        return Err(format!("{}: the planner's rounds escaped", case.name));
    }
    soulshale_server::force_lanes(Some(vec![vec![LANE_CELL]]));
    let (mut rounds, mut escapes) = (0, 0);
    for _ in 0..FORCED_TICKS {
        world.step();
        let stats = world.lane_rounds();
        rounds = stats.walk_rounds + stats.player_rounds - rounds_before;
        escapes = stats.escapes;
        if escapes > 0 {
            break;
        }
    }
    soulshale_server::force_lanes(None);
    if rounds == 0 {
        return Err(format!("{}: no round ran", case.name));
    }
    if escapes == 0 {
        return Err(format!(
            "{}: {rounds} rounds reached across the border without an escape",
            case.name
        ));
    }
    let after = State::of(world.level(), case, player);
    if after != before {
        return Err(format!(
            "{}: the escaped round changed what it must not:\n{before:?}\n{after:?}",
            case.name
        ));
    }
    Ok(format!(
        "{}: {escapes} escapes in {rounds} rounds",
        case.name
    ))
}

/// The UUID of entity `id` as an NBT int array.
fn uuid_array(world: &ServerWorld, id: EntityId) -> String {
    let uuid = world.level().entities.store.get(id).map_or(0, |e| e.uuid());
    let bytes = uuid.to_be_bytes();
    let words: Vec<String> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| i32::from_be_bytes(*w).to_string())
        .collect();
    format!("[I;{}]", words.join(","))
}

/// What an escaped round must leave as it was.
#[derive(Debug, PartialEq)]
struct State {
    /// Per item of the case: its total.
    items: Vec<i64>,
    /// Per entity type of the case: how many there are.
    kinds: Vec<usize>,
    /// The player's position and health.
    player: Option<([u64; 3], u32)>,
}

impl State {
    fn of(level: &Level, case: &Case, player: EntityId) -> State {
        let ents = &level.entities;
        let items = case
            .items
            .iter()
            .map(|name| item_total(level, name))
            .collect();
        let kinds = case
            .kinds
            .iter()
            .map(|name| {
                ents.store
                    .ids()
                    .filter_map(|id| ents.store.get(id))
                    .filter(|e| e.kind().name() == *name)
                    .count()
            })
            .collect();
        let player = ents.store.get(player).and_then(|e| {
            let health = ents.player(player)?.survival.health;
            let pos = e.pos();
            Some(([pos.x, pos.y, pos.z].map(f64::to_bits), health.to_bits()))
        });
        State {
            items,
            kinds,
            player,
        }
    }
}

/// How many of item `name` the world holds: in item entities, players' inventories and mobs'
/// equipment; a leashed entity holds a lead.
fn item_total(level: &Level, name: &str) -> i64 {
    let Some(item) = soulshale_data::item::ItemId::by_name(name) else {
        return -1;
    };
    let ents = &level.entities;
    let count = |stack: &soulshale_game::item::ItemStack| {
        if stack.item == item.0 && !stack.is_empty() {
            i64::from(stack.count)
        } else {
            0
        }
    };
    let mut total: i64 = ents.all_items().map(|(_, d)| count(&d.stack)).sum();
    for (_, p) in ents.all_players() {
        let inv = &p.inventory;
        total += inv.items.iter().chain(&inv.armor).map(count).sum::<i64>();
        total += count(&inv.offhand) + count(&inv.menu.carried);
    }
    for (_, m) in ents.all_mobs() {
        total += m.equipment.items.iter().map(count).sum::<i64>();
    }
    if name == "minecraft:lead" {
        total += i64::try_from(ents.all_leashes().count()).unwrap_or(0);
    }
    total
}
