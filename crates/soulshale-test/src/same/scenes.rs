//! The scenes `cargo xtask same` runs by default: large and long like on real servers, a few
//! thousand ticks each, written as scenarios ([`crate::scenario`]). Players that watch a scene
//! make the server send it, so the packets compare in every one.

use std::fmt::Write as _;

use serde_json::{Map, Value, json};
use soulshale_base::jcast;
use soulshale_protocol::packets::common::ClientInfo;
use soulshale_protocol::packets::play::serverbound::{
    ClientCommand, ClientCommandAction, ClientInformation, ContainerClick, ContainerClose,
    ContainerInput, DigAction, Hand, HashedStack, MoveFlags, MovePlayerPosRot, PlayerAction,
    PlayerActionPacket, PlayerCommand, Punch, SetCarriedItem, UseItem, UseItemOn,
};
use soulshale_protocol::types::BlockPos;
use soulshale_protocol::{Packet, codec::Encode};

use crate::scenario::to_hex;

/// Where one stands on the flat world.
const Y: i32 = -60;

/// Ticks and counts of a scene as the other kind of integer; all are small and positive.
fn unsigned(n: i32) -> u32 {
    n.unsigned_abs()
}

fn signed(n: u32) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

/// A scene being written.
#[derive(Debug)]
pub struct Scene {
    /// Its name.
    pub name: &'static str,
    keys: Map<String, Value>,
    rules: Map<String, Value>,
    entities: Vec<Value>,
    actions: Vec<Value>,
}

/// Every scene, in the order they are listed.
pub fn all() -> Vec<Scene> {
    vec![
        animal_pen(),
        monsters(),
        crowd(),
        village(),
        item_sorter(),
        redstone(),
        fluids(),
        tnt(),
        items_in_water(),
        crops(),
        vehicles(),
        projectiles(),
        players(),
        decorations(),
        displays(),
        commands(),
        arena(),
    ]
}

impl Scene {
    /// `ticks` of a flat world of `size` × `size` blocks at noon.
    fn new(name: &'static str, ticks: u32, size: i32) -> Self {
        let keys = json!({
            "dimensions": true,
            "view_distance": 4,
            "region": [[0, -64, 0], [size - 1, -40, size - 1]],
            "ticks": ticks,
            "time": 6000,
            "entity_seed": 3000,
            "feedback": true,
            "light": false,
        });
        let mut scene = Self {
            name,
            keys: keys.as_object().cloned().unwrap_or_default(),
            rules: Map::new(),
            entities: Vec::new(),
            actions: Vec::new(),
        };
        scene.rule("random_tick_speed", "3");
        scene.rule("advance_time", "true");
        for (i, (x, z)) in [(1, 1), (size - 2, size - 2)].into_iter().enumerate() {
            let at = [f64::from(x) + 0.5, f64::from(Y + 6), f64::from(z) + 0.5];
            scene.entity(
                json!({"name": format!("watcher{i}"), "type": "minecraft:player",
                "pos": at, "client": true, "game_mode": "spectator"}),
            );
        }
        scene
    }

    /// The scenario as JSON text.
    pub fn to_json(&self) -> String {
        let mut all = self.keys.clone();
        all.insert("rules".into(), Value::Object(self.rules.clone()));
        all.insert("entities".into(), json!(self.entities));
        all.insert("actions".into(), json!(self.actions));
        Value::Object(all).to_string()
    }

    fn set(&mut self, key: &str, value: impl Into<Value>) {
        self.keys.insert(key.to_owned(), value.into());
    }

    fn rule(&mut self, name: &str, value: &str) {
        self.rules.insert(name.to_owned(), value.into());
    }

    fn entity(&mut self, entity: Value) {
        self.entities.push(entity);
    }

    /// `line` as the server before tick `tick`.
    fn command(&mut self, tick: u32, line: impl Into<String>) {
        self.actions
            .push(json!({"tick": tick, "op": "command", "command": line.into()}));
    }

    /// `line` before the first tick.
    fn setup(&mut self, line: impl Into<String>) {
        self.command(1, line);
    }

    /// A box of `block` from the ground up, `height` blocks high.
    fn fill(&mut self, [x0, z0, x1, z1]: [i32; 4], height: i32, block: &str) {
        let top = Y + height - 1;
        self.setup(format!("fill {x0} {Y} {z0} {x1} {top} {z1} {block}"));
    }

    /// The four walls of a rectangle.
    fn walls(&mut self, [x0, z0, x1, z1]: [i32; 4], height: i32, block: &str) {
        self.fill([x0, z0, x1, z0], height, block);
        self.fill([x0, z1, x1, z1], height, block);
        self.fill([x0, z0, x0, z1], height, block);
        self.fill([x1, z0, x1, z1], height, block);
    }

    /// `count` entities of `kinds` in turn, spread over a rectangle.
    fn crowd(&mut self, kinds: &[&str], count: i32, [x0, z0, x1, z1]: [i32; 4]) {
        for (i, kind) in (0..count).zip(kinds.iter().cycle()) {
            let x = f64::from(x0) + 0.5 + f64::from(i * 7 % ((x1 - x0) * 2 + 1)) / 2.0;
            let z = f64::from(z0) + 0.5 + f64::from(i * 11 % ((z1 - z0) * 2 + 1)) / 2.0;
            self.setup(format!("summon {kind} {x} {Y} {z}"));
        }
    }

    /// A survival player a client moves by its packets.
    fn player(&mut self, name: &str, x: f64, z: f64, inventory: &Value) {
        self.entity(json!({"name": name, "type": "minecraft:player",
            "pos": [x, Y, z], "client": true, "inventory": inventory}));
    }

    fn packet<P: Packet + Encode>(&mut self, tick: u32, player: &str, packet: &P) {
        let mut body = Vec::new();
        packet.encode(&mut body);
        self.actions
            .push(json!({"tick": tick, "op": "packet", "entity": player,
            "packet": P::NAME, "data": to_hex(&body)}));
    }

    /// A plugin tells `viewer` to see `entity` or not, or nothing any more; without a viewer it
    /// sets the entity's default.
    fn sight(&mut self, tick: u32, viewer: Option<&str>, entity: &str, sees: Option<bool>) {
        self.actions.push(json!({"tick": tick, "op": "sight",
            "viewer": viewer, "entity": entity, "sees": sees}));
    }

    /// The client `player` leaves (`leave`) or joins again (`rejoin`).
    fn session(&mut self, tick: u32, op: &str, player: &str) {
        self.actions
            .push(json!({"tick": tick, "op": op, "entity": player}));
    }

    /// The player uses `item` in the air every `every` ticks, facing `yaw` and `pitch`, and
    /// lets go after `hold` ticks if that is not 0.
    fn shoot(&mut self, name: &str, item: &str, every: u32, hold: u32, (yaw, pitch): (f32, f32)) {
        for tick in (20..self.ticks() - hold).step_by(every as usize) {
            self.actions
                .push(json!({"tick": tick, "op": "use_item", "entity": name,
                "item": item, "count": 1}));
            self.packet(
                tick,
                name,
                &UseItem {
                    hand: Hand::MainHand,
                    sequence: 0,
                    y_rot: yaw,
                    x_rot: pitch,
                },
            );
            if hold > 0 {
                self.actions
                    .push(json!({"tick": tick + hold, "op": "release_item", "entity": name}));
            }
        }
    }

    fn ticks(&self) -> u32 {
        let ticks = self.keys.get("ticks").and_then(Value::as_u64);
        ticks.and_then(|t| u32::try_from(t).ok()).unwrap_or(0)
    }
}

/// 260 animals in a pen, wolves among them, and a player who breeds cows.
fn animal_pen() -> Scene {
    let mut s = Scene::new("animal-pen", 3000, 64);
    s.walls([2, 2, 61, 61], 2, "oak_fence");
    s.walls([28, 28, 34, 34], 2, "oak_fence");
    s.crowd(
        &[
            "cow", "sheep", "pig", "chicken", "rabbit", "horse", "goat", "llama",
        ],
        240,
        [4, 4, 26, 59],
    );
    s.crowd(&["wolf", "fox", "cat", "bee"], 20, [38, 4, 59, 59]);
    s.player("farmer", 31.5, 31.5, &json!([]));
    for i in 0..10 {
        let at = [
            29.5 + f64::from(i % 4),
            f64::from(Y),
            29.5 + f64::from(i / 4),
        ];
        s.entity(
            json!({"name": format!("cow{i}"), "type": "minecraft:cow", "pos": at,
            "seed": i, "finalize": false}),
        );
        for round in 0..7 {
            let tick = 40 + round * 400 + unsigned(i) * 5;
            s.actions
                .push(json!({"tick": tick, "op": "interact", "entity": "farmer",
                "target": format!("cow{i}"), "item": "minecraft:wheat", "count": 8}));
        }
    }
    s
}

/// A village at night: monsters hunt villagers, golems and a player.
fn monsters() -> Scene {
    let mut s = Scene::new("monsters", 3000, 48);
    s.set("time", 14000);
    s.set("difficulty", "hard");
    s.rule("spawn_mobs", "true");
    s.walls([1, 1, 46, 46], 3, "stone_bricks");
    for i in 0..4 {
        let (x, z) = (8 + i % 2 * 24, 8 + i / 2 * 24);
        s.walls([x, z, x + 7, z + 7], 3, "oak_planks");
        s.setup(format!(
            "setblock {x} {Y} {} oak_door[half=lower,facing=west]",
            z + 3
        ));
        s.setup(format!(
            "setblock {x} {} {} oak_door[half=upper,facing=west]",
            Y + 1,
            z + 3
        ));
        s.crowd(&["villager"], 8, [x + 1, z + 1, x + 6, z + 6]);
    }
    s.crowd(&["iron_golem"], 6, [18, 18, 28, 28]);
    s.crowd(
        &[
            "zombie",
            "husk",
            "skeleton",
            "zombie",
            "spider",
            "creeper",
            "witch",
            "vindicator",
            "pillager",
            "enderman",
        ],
        80,
        [18, 3, 30, 44],
    );
    s.player(
        "guard",
        24.5,
        24.5,
        &json!([
            [0, "minecraft:diamond_sword", 1],
            [38, "minecraft:diamond_chestplate", 1]
        ]),
    );
    s.setup("effect give guard minecraft:regeneration infinite 3");
    s
}

/// 400 mobs in a hole, first without the cramming limit, then with it.
fn crowd() -> Scene {
    let mut s = Scene::new("crowd-in-a-hole", 2400, 32);
    s.set("time", 18000);
    s.rule("max_entity_cramming", "0");
    for (z, kinds) in [
        (6, ["pig", "cow", "chicken", "sheep"]),
        (20, ["zombie", "pig", "husk", "villager"]),
    ] {
        s.walls([10, z, 14, z + 4], 4, "stone");
        s.crowd(&kinds, 200, [11, z + 1, 13, z + 3]);
    }
    s.command(1200, "gamerule max_entity_cramming 24");
    s
}

/// 20 villagers with work, beds, a bell and fields from the morning until they get up again.
fn village() -> Scene {
    const WORK: [&str; 10] = [
        "composter",
        "lectern",
        "smithing_table",
        "barrel",
        "blast_furnace",
        "smoker",
        "cartography_table",
        "fletching_table",
        "loom",
        "stonecutter",
    ];
    let mut s = Scene::new("village-day", 16_500, 48);
    s.set("time", 8000);
    s.walls([1, 1, 46, 46], 2, "cobblestone");
    for i in 0..20 {
        let (x, z) = (4 + i % 10 * 4, 5 + i / 10 * 30);
        s.setup(format!(
            "setblock {x} {Y} {z} red_bed[facing=north,part=head]"
        ));
        s.setup(format!(
            "setblock {x} {Y} {} red_bed[facing=north,part=foot]",
            z + 1
        ));
        s.setup(format!(
            "setblock {} {Y} {} {}",
            x + 1,
            14 + i / 10 * 12,
            WORK[jcast::index(i % 10)]
        ));
    }
    s.setup(format!("setblock 24 {Y} 20 bell"));
    s.setup("fill 6 -61 19 18 -61 24 farmland[moisture=7]");
    s.setup("fill 6 -61 21 18 -61 21 water");
    s.setup("fill 6 -60 19 18 -60 20 wheat[age=7]");
    s.setup("fill 6 -60 22 18 -60 24 carrots[age=5]");
    s.crowd(&["villager"], 20, [20, 8, 40, 30]);
    s.crowd(&["cat", "iron_golem", "chicken"], 6, [28, 22, 40, 30]);
    s
}

/// Chests that empty through 16 rows of filter hoppers into chests and furnaces.
fn item_sorter() -> Scene {
    const ITEMS: [&str; 6] = [
        "raw_iron",
        "cobblestone",
        "raw_gold",
        "potato",
        "oak_log",
        "beef",
    ];
    let mut s = Scene::new("item-sorter", 3000, 48);
    for row in 0..16 {
        let z = 1 + row * 3;
        let slots = slots(27, 32, |slot| ITEMS[jcast::index((slot + row) % 6)]);
        s.setup(format!("setblock 1 {} {z} chest{{Items:[{slots}]}}", Y + 3));
        s.setup(format!(
            "fill 1 {} {z} 24 {} {z} hopper[facing=east]",
            Y + 2,
            Y + 2
        ));
        s.setup(format!("setblock 25 {} {z} barrel", Y + 2));
        for i in 0..8 {
            let x = 3 + i * 3;
            let item = ITEMS[jcast::index(i % 6)];
            s.setup(format!(
                "setblock {x} {} {z} hopper[facing=down]{{Items:[{{Slot:0b,id:\"{item}\",count:2}},\
                 {{Slot:1b,id:\"stick\",count:1}},{{Slot:2b,id:\"stick\",count:1}},\
                 {{Slot:3b,id:\"stick\",count:1}},{{Slot:4b,id:\"stick\",count:1}}]}}",
                Y + 1
            ));
            if i % 2 == 0 {
                s.setup(format!(
                    "setblock {x} {Y} {z} furnace{{Items:[{{Slot:1b,id:\"coal\",count:16}}]}}"
                ));
            } else {
                s.setup(format!("setblock {x} {Y} {z} barrel"));
            }
            s.setup(format!(
                "setblock {} {Y} {z} comparator[facing=west]",
                x + 1
            ));
            s.setup(format!("setblock {} {Y} {z} redstone_wire", x + 2));
        }
    }
    s
}

/// Clocks, dust, repeaters, comparators, pistons with slime and observers.
fn redstone() -> Scene {
    let mut s = Scene::new("redstone", 3000, 64);
    for row in 0..20 {
        let z = 1 + row * 3;
        // Two observers that look at each other, or a switched source.
        if row % 2 == 0 {
            s.setup(format!("setblock 2 {Y} {z} observer[facing=east]"));
            s.setup(format!("setblock 3 {Y} {z} observer[facing=west]"));
        }
        s.fill([4, z, 14, z], 1, "redstone_wire");
        s.fill([15, z, 18, z], 1, "repeater[facing=west,delay=2]");
        s.fill([19, z, 24, z], 1, "redstone_wire");
        s.fill([4, z + 1, 14, z + 1], 1, "redstone_lamp");
        s.setup(format!("setblock 25 {Y} {z} comparator[facing=west]"));
        s.fill([26, z, 30, z], 1, "redstone_wire");
        s.setup(format!("setblock 31 {Y} {z} sticky_piston[facing=east]"));
        let load = ["slime_block", "honey_block", "stone", "note_block"];
        s.fill([32, z, 34, z], 1, load[jcast::index(row % 4)]);
        s.setup(format!("setblock 40 {Y} {z} observer[facing=west]"));
        s.fill([41, z, 50, z], 1, "powered_rail[shape=east_west]");
        s.setup(format!("setblock 51 {Y} {z} redstone_torch"));
        s.setup(format!("setblock 52 {Y} {z} piston[facing=up]"));
        for tick in (10 + unsigned(row)..3000).step_by(24) {
            let on = (tick / 24) % 2 == 0;
            let source = if on { "redstone_block" } else { "air" };
            if row % 2 == 1 {
                s.command(tick, format!("setblock 3 {Y} {z} {source}"));
            }
            let end = if on { "stone" } else { "air" };
            s.command(tick, format!("setblock 39 {Y} {z} {end}"));
        }
    }
    s
}

/// Water and lava that flow over steps, meet and dry up again.
fn fluids() -> Scene {
    let mut s = Scene::new("fluids", 3000, 64);
    for i in 0..60 {
        let (x, z) = (3 + i * 7 % 56, 3 + i * 13 % 56);
        s.fill([x, z, x + 3, z + 3], 1 + i % 7, "stone");
    }
    for i in 0..24 {
        let (x, z) = (4 + i % 6 * 10, 5 + i / 6 * 14);
        let fluid = if i % 3 == 2 { "lava" } else { "water" };
        for (n, tick) in (20 + unsigned(i) * 9..3000).step_by(330).enumerate() {
            let block = if n % 2 == 0 { fluid } else { "air" };
            s.command(tick, format!("setblock {x} {} {z} {block}", Y + 8));
        }
    }
    s.setup(format!("fill 28 {Y} 28 34 {Y} 34 sponge"));
    s.crowd(&["pig", "cow", "zombie"], 30, [2, 2, 60, 60]);
    s
}

/// Chains of TNT in ground of stone, sand and ore, with animals and chests on it.
fn tnt() -> Scene {
    let mut s = Scene::new("tnt", 2000, 48);
    s.fill([0, 0, 47, 47], 6, "stone");
    s.setup(format!("fill 0 {} 0 47 {} 47 sand", Y + 6, Y + 7));
    s.setup(format!("fill 0 {} 20 47 {} 26 iron_ore", Y + 1, Y + 4));
    for i in 0..16 {
        let (x, z) = (4 + i % 4 * 11, 4 + i / 4 * 11);
        s.setup(format!(
            "setblock {} {} {z} chest{{Items:[{{Slot:0b,id:\"diamond\",count:64}}]}}",
            x + 3,
            Y + 8
        ));
        s.setup(format!("summon sheep {x}.5 {} {}.5", Y + 8, z + 3));
        s.setup(format!(
            "fill {x} {} {z} {} {} {} tnt",
            Y + 5,
            x + 2,
            Y + 6,
            z + 2
        ));
        let tick = 40 + unsigned(i) * 110;
        s.command(tick, format!("setblock {x} {} {z} redstone_block", Y + 7));
        s.command(
            tick + 30,
            format!("summon creeper {}.5 {} {z}.5 {{ignited:1b}}", x + 6, Y + 8),
        );
    }
    s
}

/// Items that fall into channels, float, merge and end in hoppers, on ice or in lava.
fn items_in_water() -> Scene {
    const ITEMS: [&str; 5] = ["cobblestone", "wheat", "bone", "egg", "diamond_sword"];
    let mut s = Scene::new("items-in-water", 3000, 48);
    for lane in 0..12 {
        let z = 1 + lane * 3;
        s.fill([0, z + 1, 40, z + 1], 2, "stone");
        s.fill([0, z, 0, z], 2, "stone");
        for x in [1, 9, 17, 25] {
            s.setup(format!("setblock {x} {Y} {z} water"));
        }
        match lane % 3 {
            0 => s.setup(format!("setblock 33 -61 {z} hopper")),
            1 => s.fill([33, z, 38, z], 1, "blue_ice"),
            _ => s.setup(format!("setblock 34 -61 {z} lava")),
        }
        for (n, tick) in (1..2900).step_by(60).enumerate() {
            for i in 0..4 {
                let item = ITEMS[(n + jcast::index(lane + i)) % 5];
                let x = 2 + (i * 5 + lane) % 22;
                s.command(
                    tick,
                    format!(
                        "summon item {x}.3 {} {z}.6 {{Item:{{id:\"{item}\",count:{}}}}}",
                        Y + 4,
                        i + 1
                    ),
                );
            }
        }
    }
    s
}

/// Fields, cane, cactus, kelp, saplings and vines that grow fast in the rain.
fn crops() -> Scene {
    const FIELDS: [&str; 6] = [
        "wheat",
        "carrots",
        "potatoes",
        "beetroots",
        "pumpkin_stem",
        "melon_stem",
    ];
    let mut s = Scene::new("crops", 3000, 64);
    s.set("weather", "rain");
    s.rule("random_tick_speed", "40");
    s.rule("spawn_mobs", "true");
    for (field, z) in FIELDS.iter().zip((1..).step_by(6)) {
        s.setup(format!(
            "fill 1 -61 {z} 40 -61 {} farmland[moisture=7]",
            z + 4
        ));
        s.setup(format!("fill 1 -61 {} 40 -61 {} water", z + 2, z + 2));
        s.fill([1, z, 40, z + 1], 1, field);
        s.fill([1, z + 3, 40, z + 4], 1, field);
    }
    s.setup("fill 1 -61 40 40 -61 40 water");
    s.setup("fill 1 -61 41 40 -61 41 sand");
    s.fill([1, 41, 40, 41], 1, "sugar_cane");
    s.setup("fill 44 -61 1 62 -61 10 sand");
    for i in 0..40 {
        let (x, z) = (44 + i % 10 * 2, 1 + i / 10 * 3);
        s.setup(format!("setblock {x} {Y} {z} cactus"));
        let sapling = ["oak_sapling", "birch_sapling", "spruce_sapling", "bamboo"];
        s.setup(format!(
            "setblock {x} {Y} {} {}",
            z + 20,
            sapling[jcast::index(i % 4)]
        ));
    }
    s.setup("fill 44 -63 50 60 -61 60 water");
    s.setup("fill 44 -63 50 60 -63 60 kelp");
    s.fill([2, 46, 30, 50], 3, "stone");
    s.fill([2, 51, 30, 51], 3, "vine[north=true]");
    s.fill([2, 54, 30, 60], 1, "leaf_litter");
    s.crowd(&["rabbit", "sheep", "bee"], 24, [2, 2, 40, 60]);
    s
}

/// Minecarts on powered loops, with riders, chests and hoppers, and boats in a pool.
fn vehicles() -> Scene {
    const CARTS: [&str; 5] = [
        "minecart",
        "chest_minecart",
        "hopper_minecart",
        "minecart",
        "furnace_minecart",
    ];
    let mut s = Scene::new("vehicles", 3000, 64);
    for i in 0..8 {
        let z = 2 + i * 5;
        let (north, south) = (z, z + 3);
        s.setup(format!("fill 3 -61 {north} 28 -61 {south} redstone_block"));
        for side in [north, south] {
            s.fill([4, side, 27, side], 1, "rail[shape=east_west]");
            for x in [6, 7, 14, 15, 22, 23] {
                s.setup(format!(
                    "setblock {x} {Y} {side} powered_rail[shape=east_west,powered=true]"
                ));
            }
        }
        for x in [3, 28] {
            s.fill([x, north + 1, x, south - 1], 1, "rail[shape=north_south]");
        }
        for (x, side, shape) in [
            (3, north, "south_east"),
            (28, north, "south_west"),
            (3, south, "north_east"),
            (28, south, "north_west"),
        ] {
            s.setup(format!("setblock {x} {Y} {side} rail[shape={shape}]"));
        }
        for c in 0..4 {
            let cart = CARTS[jcast::index((i + c) % 5)];
            let rider = if cart == "minecart" {
                ",Passengers:[{id:\"minecraft:pig\"}]"
            } else {
                ""
            };
            s.setup(format!(
                "summon {cart} {}.5 {Y} {north}.5 {{Motion:[0.4,0.0,0.0]{rider}}}",
                6 + c * 5
            ));
        }
    }
    s.setup("fill 36 -62 4 60 -61 44 water");
    for i in 0..36 {
        let (x, z) = (38 + i % 6 * 4, 6 + i / 6 * 6);
        let rider = ["cow", "zombie", "villager"][jcast::index(i % 3)];
        s.setup(format!(
            "summon oak_boat {x}.5 {Y} {z}.5 {{Motion:[{},0.0,0.3],\
             Passengers:[{{id:\"minecraft:{rider}\"}}]}}",
            f64::from(i % 5) / 5.0 - 0.4
        ));
    }
    s.player("rider", 33.5, 33.5, &json!([]));
    s.command(
        20,
        "ride rider mount @e[type=minecraft:minecart,limit=1,sort=nearest]",
    );
    s.command(1500, "ride rider dismount");
    s.command(
        1520,
        "ride rider mount @e[type=minecraft:oak_boat,limit=1,sort=furthest]",
    );
    s
}

/// The first `n` slots of a container as SNBT, each with `count` of its item.
fn slots(n: i32, count: i32, item: impl Fn(i32) -> &'static str) -> String {
    (0..n).fold(String::new(), |mut all, slot| {
        let _ = write!(all, "{{Slot:{slot}b,id:\"{}\",count:{count}}},", item(slot));
        all
    })
}

/// Dispensers, skeletons, blazes and players that shoot.
fn projectiles() -> Scene {
    const AMMO: [&str; 6] = [
        "arrow",
        "snowball",
        "fire_charge",
        "egg",
        "wind_charge",
        "splash_potion",
    ];
    let mut s = Scene::new("projectiles", 2400, 48);
    s.set("time", 18000);
    s.walls([0, 0, 47, 47], 6, "stone");
    for i in 0..18 {
        let z = 4 + i * 2;
        let ammo = AMMO[jcast::index(i % 6)];
        let size = if ammo == "splash_potion" { 1 } else { 64 };
        let slots = slots(9, size, |_| ammo);
        s.setup(format!(
            "setblock 1 {} {z} dispenser[facing=east]{{Items:[{slots}]}}",
            Y + 1
        ));
        for (n, tick) in (10 + unsigned(i)..2400).step_by(10).enumerate() {
            let source = if n % 2 == 0 { "redstone_block" } else { "air" };
            s.command(tick, format!("setblock 1 {Y} {z} {source}"));
        }
    }
    s.crowd(
        &["skeleton", "stray", "blaze", "witch"],
        32,
        [30, 4, 44, 44],
    );
    s.crowd(&["iron_golem", "wolf", "turtle"], 15, [10, 4, 24, 44]);
    let shooters = [
        ("archer", "minecraft:bow", 30, 22),
        ("thrower", "minecraft:trident", 40, 15),
        ("pearler", "minecraft:ender_pearl", 50, 0),
        ("angler", "minecraft:fishing_rod", 60, 0),
        ("winder", "minecraft:wind_charge", 25, 0),
        ("snowman", "minecraft:snowball", 5, 0),
    ];
    for ((name, item, every, hold), z) in shooters.into_iter().zip((6..).step_by(6)) {
        s.player(
            name,
            26.5,
            f64::from(z) + 0.5,
            &json!([[9, "minecraft:arrow", 64]]),
        );
        s.shoot(name, item, every, hold, (-80.0, -12.0));
    }
    s.setup("effect give @a minecraft:regeneration infinite 4");
    s
}

/// 40 players on 14 by 14 blocks who fight with swords, maces, bows, tridents and shields,
/// place and dig blocks, eat, throw potions and ender pearls, change armour, drop items and
/// pick them up, and glide with rockets; totems save some, others die.
fn arena() -> Scene {
    const TICKS: u32 = 1200;
    let mut s = Scene::new("arena", TICKS, 32);
    s.set("difficulty", "normal");
    s.rule("keep_inventory", "false");
    s.walls([5, 5, 26, 26], 3, "stone");
    let worn = "[enchantments={protection:3,unbreaking:1}]";
    for i in 0..40 {
        let (x, z) = (9 + i % 7 * 2, 9 + i / 7 * 2);
        let name = format!("p{i}");
        s.player(
            &name,
            f64::from(x) + 0.5,
            f64::from(z) + 0.5,
            &json!([
                [5, "minecraft:golden_apple", 16],
                [6, "minecraft:ender_pearl", 8],
                [7, "minecraft:dirt", 64],
                [9, "minecraft:arrow", 64]
            ]),
        );
        let weapon = [
            "diamond_sword[enchantments={sharpness:3,fire_aspect:1}]",
            "mace",
            "bow[enchantments={power:1}]",
            "trident[enchantments={loyalty:3}]",
            "iron_sword[enchantments={knockback:1}]",
        ][jcast::index(i % 5)];
        let hand = ["totem_of_undying", "shield"][jcast::index(i % 2)];
        let chest = if i % 10 == 7 {
            "elytra"
        } else {
            "diamond_chestplate"
        };
        for (slot, item) in [
            ("hotbar.0", weapon.to_owned()),
            ("hotbar.1", "firework_rocket 16".to_owned()),
            (
                "hotbar.4",
                "splash_potion[potion_contents=strength,max_stack_size=16] 8".to_owned(),
            ),
            ("hotbar.8", format!("iron_chestplate{worn}")),
            ("weapon.offhand", hand.to_owned()),
            ("armor.head", format!("diamond_helmet{worn}")),
            ("armor.chest", chest.to_owned()),
            ("armor.feet", format!("iron_boots{worn}")),
        ] {
            s.setup(format!("item replace entity {name} {slot} with {item}"));
        }
        brawl(&mut s, &name, i, (x, z), TICKS);
    }
    s
}

/// The packets of fighter `name`, who steps around its place.
fn brawl(s: &mut Scene, name: &str, i: i32, (x, z): (i32, i32), ticks: u32) {
    const ROUND: u32 = 150;
    let number = unsigned(i);
    for tick in 5..ticks {
        let round = (tick + number * 11) % ROUND;
        let sequence = signed(tick);
        let yaw = jcast::d2f(f64::from((tick * 7 + number * 40) % 360));
        let step = f64::from((tick + number * 5) % 20);
        let here = (
            f64::from(x) + 0.5 + step.min(20.0 - step) * 0.1,
            f64::from(z) + 0.5,
        );
        let glides = i % 10 == 7 && round > 110;
        let y = f64::from(Y)
            + if glides {
                f64::from(round - 110) * 0.2
            } else {
                0.0
            };
        s.packet(
            tick,
            name,
            &MovePlayerPosRot {
                x: here.0,
                y,
                z: here.1,
                y_rot: yaw,
                x_rot: 10.0,
                flags: MoveFlags {
                    on_ground: !glides,
                    horizontal_collision: false,
                },
            },
        );
        let slot = |slot| SetCarriedItem { slot };
        let using = |hand, x_rot| UseItem {
            hand,
            sequence,
            y_rot: yaw,
            x_rot,
        };
        let block = BlockPos { x, y: Y, z: z + 1 };
        let act = |action| PlayerActionPacket {
            action,
            pos: block,
            direction: 1,
            sequence,
        };
        match round {
            0 => s.packet(tick, name, &slot(8)),
            // The chestplate changes places with the one worn.
            2 => s.packet(tick, name, &using(Hand::MainHand, 0.0)),
            4 => s.packet(tick, name, &slot(7)),
            5 => s.packet(tick, name, &act(DigAction::DropItem)),
            6 => s.packet(
                tick,
                name,
                &UseItemOn {
                    hand: Hand::MainHand,
                    pos: BlockPos { y: Y - 1, ..block },
                    face: 1,
                    cursor_x: 0.5,
                    cursor_y: 1.0,
                    cursor_z: 0.5,
                    inside: false,
                    world_border_hit: false,
                    sequence,
                },
            ),
            8 => s.packet(tick, name, &act(DigAction::StartDestroyBlock)),
            28 => s.packet(tick, name, &act(DigAction::StopDestroyBlock)),
            30 => s.packet(tick, name, &slot(5)),
            31 => s.packet(tick, name, &using(Hand::MainHand, 0.0)),
            66 => s.packet(tick, name, &slot(4)),
            67 => s.packet(tick, name, &using(Hand::MainHand, 60.0)),
            68 if i % 6 == 0 => s.packet(tick, name, &slot(6)),
            69 if i % 6 == 0 => s.packet(tick, name, &using(Hand::MainHand, 20.0)),
            70 => s.packet(tick, name, &slot(0)),
            112 if glides => {
                let action = PlayerAction::StartFallFlying;
                s.packet(
                    tick,
                    name,
                    &PlayerCommand {
                        entity_id: 0,
                        action,
                        data: 0,
                    },
                );
            }
            114 if glides => s.packet(tick, name, &slot(1)),
            116 if glides => s.packet(tick, name, &using(Hand::MainHand, 0.0)),
            r @ 72..110 if matches!(i % 5, 2 | 3) => match (r - 72) % 19 {
                0 => s.packet(tick, name, &using(Hand::MainHand, 0.0)),
                15 => s.packet(tick, name, &act(DigAction::ReleaseUseItem)),
                _ => {}
            },
            r @ 72..148 => match r % 12 {
                0 => {
                    let target = (i + 1 + signed(r / 12) % 3) % 40;
                    s.actions
                        .push(json!({"tick": tick, "op": "packet", "entity": name,
                        "packet": "attack", "data": "00", "target": format!("p{target}")}));
                    s.packet(tick, name, &Punch);
                }
                2 if i % 2 == 1 => s.packet(tick, name, &using(Hand::OffHand, 0.0)),
                10 if i % 2 == 1 => s.packet(tick, name, &act(DigAction::ReleaseUseItem)),
                _ => {}
            },
            _ => {}
        }
    }
}

/// Ticks of the players' scene and of one round of a player's work.
const PLAYER_TICKS: u32 = 2000;
const ROUND: u32 = 120;

/// 60 players that walk, build, dig, open chests, move items, eat, drop, fight and teleport to
/// the Nether, the End and back.
fn players() -> Scene {
    let mut s = Scene::new("players", PLAYER_TICKS, 64);
    s.set("difficulty", "easy");
    s.crowd(&["cow", "sheep", "chicken"], 30, [2, 2, 60, 60]);
    for i in 0..60 {
        let (col, row) = (i % 4, i / 4);
        // Two of five rows stand close together and fight.
        let z = 3 + row * 4 - if row % 5 == 4 { 2 } else { 0 };
        let x = 2 + col * 15;
        let name = format!("p{i}");
        s.setup(format!(
            "setblock {} {Y} {} chest{{Items:[{{Slot:0b,id:\"bread\",count:64}},\
             {{Slot:5b,id:\"torch\",count:33}}]}}",
            x + 5,
            z - 1
        ));
        s.player(
            &name,
            f64::from(x) + 0.5,
            f64::from(z) + 0.5,
            &json!([
                [0, "minecraft:cobblestone", 64],
                [1, "minecraft:iron_pickaxe", 1],
                [2, "minecraft:bread", 16],
                [3, "minecraft:iron_sword", 1],
                [10, "minecraft:dirt", 64],
                [38, "minecraft:iron_chestplate", 1]
            ]),
        );
        work(&mut s, &name, i, (x, z));
    }
    s.setup("effect give @a minecraft:regeneration infinite 2");
    // A vanished player in the crowd, and one that half of the others do not see.
    for i in (0..60).filter(|i| i % 10 != 3) {
        let name = format!("p{i}");
        if i != 21 {
            s.sight(40, Some(&name), "p21", Some(false));
        }
        if i % 2 == 1 {
            s.sight(60, Some(&name), "p8", Some(false));
            s.sight(700 + unsigned(i), Some(&name), "p8", None);
        }
        if i % 4 == 1 && i != 21 {
            s.sight(1000 + unsigned(i) * 5, Some(&name), "p21", Some(true));
            s.sight(1400, Some(&name), "p21", Some(false));
        }
    }
    s.sight(900, None, "p12", Some(false));
    s.sight(1200, None, "p12", Some(true));
    s
}

/// A spawn with armor stands, displays, signs and framed maps that mostly rest, and what
/// disturbs them: animals, arrows, blocks that go, pistons, water, explosions and commands.
fn decorations() -> Scene {
    const STANDS: [&str; 6] = [
        "{}",
        "{NoGravity:1b,ShowArms:1b,Tags:[\"held\"]}",
        "{Small:1b,equipment:{head:{id:\"carved_pumpkin\",count:1}}}",
        "{Marker:1b,CustomNameVisible:1b,CustomName:\"Shop\"}",
        "{NoGravity:1b,Invisible:1b,Invulnerable:1b}",
        "{NoBasePlate:1b,equipment:{feet:{id:\"iron_boots\",count:1},\
         mainhand:{id:\"stick\",count:1}}}",
    ];
    let mut s = Scene::new("decorations", 3000, 64);
    for i in 0..300 {
        let (x, z) = (2 + i % 20 * 3, 2 + i / 20 * 2);
        let kind = STANDS[jcast::index(i % 6)];
        // Some fall first, some stand in the air.
        let y = Y + if i % 7 == 3 { 4 } else { 0 };
        s.setup(format!("summon armor_stand {x}.5 {y} {z}.5 {kind}"));
    }
    s.fill([2, 40, 61, 40], 4, "stone");
    for i in 0..240 {
        let (x, y) = (2 + i % 60, Y + i / 60);
        s.setup(format!(
            "summon item_frame {x} {y} 41 {{Facing:3b,Item:{{id:\"filled_map\",count:1,\
             components:{{map_id:{}}}}}}}",
            i % 8
        ));
        s.setup(format!("setblock {x} {y} 39 oak_wall_sign[facing=north]"));
    }
    for i in 0..120 {
        let (x, z) = (2 + i % 30 * 2, 44 + i / 30 * 2);
        let kind = [
            "block_display ~ ~ ~ {block_state:{Name:\"stone\"}}",
            "item_display ~ ~ ~ {item:{id:\"diamond\",count:1}}",
            "text_display ~ ~ ~ {text:\"Spawn\",billboard:\"center\"}",
        ][jcast::index(i % 3)];
        s.setup(format!(
            "execute positioned {x}.5 {} {z}.5 run summon {kind}",
            Y + 1
        ));
    }
    s.crowd(&["cow", "chicken", "pig", "sheep"], 24, [4, 4, 58, 30]);
    s.player(
        "visitor",
        31.5,
        34.5,
        &json!([[0, "minecraft:filled_map", 1]]),
    );
    // One thing after another happens somewhere between the stands.
    for (n, tick) in (200..3000).step_by(40).enumerate() {
        let n = i32::try_from(n).unwrap_or(0);
        let (x, z) = (2 + n * 7 % 20 * 3, 2 + n * 3 % 15 * 2);
        let near = format!("@e[type=armor_stand,limit=1,sort=nearest,x={x},y={Y},z={z}]");
        let line = match n % 14 {
            0 => format!("setblock {x} {} {z} air", Y - 1),
            1 => format!("setblock {x} {Y} {z} water"),
            2 => format!("summon arrow {x}.5 {} {z}.5", Y + 3),
            3 => format!("tp {near} ~ ~2 ~"),
            4 => format!("setblock {x} {Y} {z} stone"),
            5 => format!("data merge entity {near} {{Motion:[0.3d,0.4d,0.0d]}}"),
            6 => format!("effect give {near} levitation 2 0"),
            7 => format!("summon tnt {x} {Y} {z} {{fuse:5}}"),
            8 => format!("data merge entity {near} {{NoGravity:0b}}"),
            9 => format!("damage {near} 1 player_attack by visitor"),
            10 => format!("setblock {x} {Y} {z} lava"),
            11 => format!("item replace entity {near} armor.head with diamond_helmet"),
            12 => format!("summon minecart {x}.5 {Y} {z}.5"),
            _ => format!("fill {x} {Y} {z} {x} {Y} {z} cobweb"),
        };
        s.command(tick, line);
    }
    s
}

/// A hub of 1,200 displays, frames and armor stands that rest, and twelve players that walk and
/// look around in it, so that they come into sight and leave it; some displays move, ride, go
/// and come back, and some players teleport, watch or leave for another dimension. Plugins hide
/// and show a player and some of the displays ([`sights`]).
fn displays() -> Scene {
    const SIZE: i32 = HUB;
    const TICKS: u32 = 1200;
    let mut s = Scene::new("displays", TICKS, SIZE);
    s.setup(format!("forceload add 0 0 {} {}", SIZE - 1, SIZE - 1));
    for i in 0..1200 {
        let (x, z) = hub_place(i);
        let kind = match i % 8 {
            0 => "item_display ~ ~ ~ {item:{id:\"diamond\",count:1}}",
            1 | 2 => "text_display ~ ~ ~ {text:\"Shop\",billboard:\"center\"}",
            3 => "armor_stand ~ ~ ~ {NoGravity:1b,Marker:1b}",
            4 => "interaction ~ ~ ~ {width:1f,height:1f}",
            _ => "block_display ~ ~ ~ {block_state:{Name:\"stone\"}}",
        };
        let kind = kind.replacen('{', &format!("{{UUID:[I;0,7,7,{i}],"), 1);
        s.command(
            2,
            format!(
                "execute positioned {x}.5 {} {z}.5 run summon {kind}",
                Y + 2 + i % 3
            ),
        );
    }
    for i in 0..12 {
        let name = format!("p{i}");
        let (number, lane) = (unsigned(i), f64::from(6 + i * 12) + 0.5);
        let at = |tick: u32| {
            let step = signed((tick + number * 41) % 520);
            6.5 + f64::from(if step < 260 { step } else { 520 - step }) * 0.5
        };
        // Half of them walk along x, the others along z; every third only looks around.
        let place = |tick: u32| match i % 6 {
            0 | 3 => (at(5), lane),
            1 | 5 => (at(tick), lane),
            _ => (lane, at(tick)),
        };
        let (x, z) = place(5);
        s.player(&name, x, z, &json!([]));
        for tick in 5..TICKS {
            if HUB_AWAY
                .iter()
                .any(|(p, away)| *p == i && away.contains(&tick))
            {
                continue;
            }
            let (x, z) = place(tick);
            let turn = f32::from(u8::try_from(tick % 90).unwrap_or(0));
            s.packet(
                tick,
                &name,
                &MovePlayerPosRot {
                    x,
                    y: f64::from(Y),
                    z,
                    y_rot: turn * 4.0 - 180.0,
                    x_rot: turn / 3.0,
                    flags: MoveFlags {
                        on_ground: true,
                        horizontal_collision: false,
                    },
                },
            );
        }
    }
    for (n, tick) in (100..TICKS).step_by(10).enumerate() {
        let n = i32::try_from(n).unwrap_or(0);
        let (x, z) = (n * 31 % SIZE, n * 17 % SIZE);
        let near = |kind: &str| format!("@e[type={kind},limit=1,sort=nearest,x={x},y={Y},z={z}]");
        let line = match n % 10 {
            0 => format!("tp {} ~ ~1 ~", near("block_display")),
            1 => format!("tp {} {z} {} {x}", near("text_display"), Y + 2),
            2 => format!("kill {}", near("item_display")),
            3 => format!(
                "summon block_display {x} {} {z} {{block_state:{{Name:\"dirt\"}}}}",
                Y + 1
            ),
            4 => format!(
                "ride {} mount {}",
                near("text_display"),
                near("armor_stand")
            ),
            5 => format!("tp {} {z} {} {x}", near("armor_stand"), Y + 2),
            6 => format!(
                "data merge entity {} {{text:\"{n}\"}}",
                near("text_display")
            ),
            7 => format!("tp p{} {z} {Y} {x}", n % 12),
            8 => format!(
                "gamemode {} p{}",
                ["spectator", "survival"][jcast::index(n / 10 % 2)],
                n / 20 % 12
            ),
            _ => format!(
                "execute in minecraft:{} run tp p3 20.5 {Y} 20.5",
                ["the_nether", "overworld"][jcast::index(n / 10 % 2)]
            ),
        };
        s.command(tick, line);
    }
    sights(&mut s);
    s
}

/// The blocks along a side of the hub.
const HUB: i32 = 144;

/// Where the display `i` stands: six groups close together, and the rest spread over the hub.
fn hub_place(i: i32) -> (i32, i32) {
    if i < 900 {
        let (group, at) = (i / 150, i % 150);
        (8 + group % 3 * 52 + at % 15, 20 + group / 3 * 76 + at / 15)
    } else {
        (i * 37 % HUB, i * 53 % HUB)
    }
}

/// The players of the hub that are disconnected for a while.
const HUB_AWAY: [(i32, std::ops::Range<u32>); 2] = [(9, 700..716), (0, 750..766)];

/// What plugins hide and show in the hub: p0 from everybody, as a vanished admin; some displays
/// from some players, one of them from so many that they are not looked up at once; others only
/// shown to some. The vehicles and passengers among them move, and p0 and its viewers die, change
/// worlds and their view distance, and reconnect.
fn sights(s: &mut Scene) {
    let hub = |i: i32| {
        format!(
            "uuid:{:x}",
            (7_u128 << 64) | (7 << 32) | u128::from(unsigned(i))
        )
    };
    let id = |i: i32| format!("00000000-0000-0007-0000-0007{:08x}", unsigned(i));
    let vanish = |s: &mut Scene, tick: u32, from: &str| {
        s.sight(tick, Some(from), "p0", Some(false));
    };
    for i in 1..12 {
        vanish(s, 30, &format!("p{i}"));
    }
    // p1: 40, p2: 300 and p4: 900 displays; p6 only one, and a vehicle everybody misses.
    for (viewer, count) in [("p1", 40), ("p2", 300), ("p4", 900), ("p6", 1)] {
        for i in 0..count {
            s.sight(31, Some(viewer), &hub(i * 7 % 1200), Some(false));
        }
    }
    // Everything in some chunks from two players; p11 is near when it sees all of it again.
    for i in (0..1200).filter(|&i| {
        let (x, z) = hub_place(i);
        x < 32 && (96..112).contains(&z)
    }) {
        s.sight(32, Some("p5"), &hub(i), Some(false));
        s.sight(33, Some("p11"), &hub(i), Some(false));
        s.sight(600, Some("p11"), &hub(i), None);
        s.sight(900, Some("p5"), &hub(i), None);
    }
    // On a hidden vehicle, and hidden on one that shows.
    s.command(40, format!("ride {} mount {}", id(5), id(6)));
    s.command(40, format!("ride {} mount {}", id(13), id(14)));
    for i in 1..12 {
        s.sight(41, Some(&format!("p{i}")), &hub(6), Some(false));
        s.sight(41, Some(&format!("p{i}")), &hub(13), Some(false));
    }
    for (tick, x, z) in [(560, 90, 90), (600, 20, 20), (620, 130, 30), (980, 60, 60)] {
        s.command(tick, format!("tp {} {x} {} {z}", id(6), Y + 2));
        s.command(tick + 5, format!("tp {} {z} {} {x}", id(14), Y + 2));
    }
    // Hidden from everybody by default, and shown to two players.
    for n in 0..12 {
        let i = 5 + n * 96;
        s.sight(50, None, &hub(i), Some(false));
        s.sight(60, Some("p1"), &hub(i), Some(true));
        s.sight(60, Some("p7"), &hub(i), Some(true));
        s.sight(880 + unsigned(n) * 2, None, &hub(i), Some(n % 2 == 0));
    }
    // One after another changes its mind, also about the admin; not p5 and p11, which
    // have to miss everything in their chunks.
    for (n, tick) in (70..1190).step_by(3).enumerate() {
        let n = i32::try_from(n).unwrap_or(0);
        let viewer = [1, 2, 4, 6, 7, 8, 10][jcast::index(n % 7)];
        let sees = [Some(false), Some(true), None][jcast::index(n / 7 % 3)];
        s.sight(tick, Some(&format!("p{viewer}")), &hub(n * 31 % 1200), sees);
    }
    for (tick, sees) in [(200, None), (230, Some(false)), (1100, Some(true))] {
        s.sight(tick, Some("p5"), "p0", sees);
    }
    // The admin rides, and a player rides something hidden from the others.
    s.command(500, format!("ride p0 mount {}", id(21)));
    s.command(500, format!("ride p6 mount {}", id(29)));
    for i in [1, 2, 4, 5, 7, 8] {
        s.sight(510, Some(&format!("p{i}")), &hub(29), Some(false));
    }
    s.command(530, format!("tp {} 70 {} 70", id(21), Y + 2));
    s.command(530, format!("tp {} 100 {} 40", id(29), Y + 2));
    s.command(550, "ride p0 dismount");
    s.command(550, "ride p6 dismount");
    // p3 is in the Nether from 390 to 490.
    let to = |world: &str| format!("execute in minecraft:{world} run tp p0 20.5 {Y} 20.5");
    s.command(400, to("the_nether"));
    s.command(440, to("overworld"));
    for (name, tick, (x, z)) in [("p8", 250, (102.5, 40.5)), ("p0", 640, (20.5, 6.5))] {
        s.command(tick, format!("kill {name}"));
        let action = ClientCommandAction::PerformRespawn;
        s.packet(tick + 10, name, &ClientCommand { action });
        s.command(tick + 12, format!("tp {name} {x} {Y} {z}"));
    }
    for (i, away) in &HUB_AWAY {
        let name = format!("p{i}");
        s.session(away.start, "leave", &name);
        s.session(away.end - 1, "rejoin", &name);
    }
    // A plugin hides the admin when somebody joins.
    vanish(s, 715, "p9");
    for i in (1..12).filter(|i| *i != 3) {
        vanish(s, 765, &format!("p{i}"));
    }
    for (name, tick, view_distance) in [("p10", 800, 2), ("p1", 850, 2), ("p10", 900, 4)] {
        let info = ClientInfo {
            view_distance,
            ..ClientInfo::default()
        };
        s.packet(tick, name, &ClientInformation(info));
    }
}

/// What data packs run every tick: scores, selectors, conditions, data, effects and texts for
/// twelve players and the animals around them, and repeating command blocks.
fn commands() -> Scene {
    const EVERY_TICK: [&str; 16] = [
        "scoreboard players add @a clock 1",
        "execute as @a[scores={clock=40..}] run scoreboard players set @s clock 0",
        "execute as @a at @s if block ~ ~-1 ~ grass_block run scoreboard players add @s grass 1",
        "execute as @e[type=cow] at @s if entity @a[distance=..12] run tag @s add seen",
        "tag @e[type=cow,tag=seen,limit=3,sort=random] remove seen",
        "execute as @a store result score @s health run data get entity @s Health",
        "execute as @a at @s run particle flame ~ ~2 ~ 0.1 0.1 0.1 0 1",
        "title @a[scores={clock=1}] actionbar {score:{name:\"@s\",objective:\"grass\"}}",
        "execute if score p0 grass > p1 grass run scoreboard players operation p1 grass += p0 clock",
        "data modify storage test:scene last set from entity @e[type=pig,limit=1,sort=nearest] Pos",
        "execute store result storage test:scene count int 1 if entity @e[type=!player]",
        "effect give @a[scores={clock=20}] speed 1 0 true",
        "execute as @a[team=red] at @s unless entity @a[team=blue,distance=..5] run tag @s add free",
        "tp @e[type=armor_stand,limit=1] ~ ~ ~ ~5 ~",
        "execute as @e[type=pig] at @s run tp @s ^ ^ ^0.05",
        "execute as @a[nbt={OnGround:1b},limit=4] run scoreboard players add total ground 1",
    ];
    let mut s = Scene::new("data-pack-commands", 1200, 48);
    s.crowd(&["cow", "pig", "sheep"], 60, [2, 2, 44, 44]);
    s.setup(format!("summon armor_stand 24.5 {Y} 24.5"));
    for objective in ["clock", "grass", "ground"] {
        s.setup(format!("scoreboard objectives add {objective} dummy"));
    }
    s.setup("scoreboard objectives add health dummy");
    s.setup("scoreboard objectives setdisplay sidebar grass");
    s.setup("team add red");
    s.setup("team add blue");
    for i in 0..12 {
        let at = |n: i32| f64::from(6 + n * 11) + 0.5;
        s.player(&format!("p{i}"), at(i % 4), at(i / 4), &json!([]));
        let team = if i % 2 == 0 { "red" } else { "blue" };
        s.setup(format!("team join {team} p{i}"));
    }
    for i in 0..40 {
        let (x, z) = (2 + i % 20 * 2, 46 - i / 20 * 2);
        s.setup(format!(
            "setblock {x} {Y} {z} repeating_command_block{{auto:1b,\
             Command:\"execute if entity @a[x={x},y={Y},z={z},distance=..{}]\"}}",
            5 + i
        ));
    }
    for tick in 5..s.ticks() {
        for line in EVERY_TICK {
            s.command(tick, line);
        }
        if tick % 100 == 0 {
            s.command(tick, "give @a bread 3");
            s.command(tick, "clear @a bread 2");
            s.command(
                tick,
                "tellraw @a [{text:\"Round \"},{selector:\"@a[team=red]\"}]",
            );
        }
    }
    s
}

/// The packets of player `name` around its chest.
fn work(s: &mut Scene, name: &str, i: i32, (x, z): (i32, i32)) {
    let number = unsigned(i);
    // Some leave for another dimension for 300 ticks.
    let away = (i % 10 == 3).then(|| {
        let from = 300 + number * 10;
        let world = if i % 20 == 3 { "the_nether" } else { "the_end" };
        (from, from + 300, world)
    });
    let at = |tick: u32| {
        // Ten blocks forth and back.
        let step = signed((tick + number * 3) % 100);
        f64::from(x) + 0.5 + f64::from(if step < 50 { step } else { 100 - step }) * 0.2
    };
    let mut opened = 0;
    for tick in 5..PLAYER_TICKS {
        let gone = away.filter(|(from, to, _)| (*from..*to).contains(&tick));
        let y = if gone.is_some() { 4 } else { Y };
        let here = at(tick);
        if let Some((from, to, world)) = away
            && (tick == from || tick == to)
        {
            let world = if tick == from { world } else { "overworld" };
            let line = format!("execute in minecraft:{world} run tp {name} {here} {y} {z}.5");
            s.command(tick, line);
            continue;
        }
        let yaw = if (tick + number * 3) % 100 < 50 {
            -90.0
        } else {
            90.0
        };
        s.packet(
            tick,
            name,
            &MovePlayerPosRot {
                x: here,
                y: f64::from(y),
                z: f64::from(z) + 0.5,
                y_rot: yaw,
                x_rot: 20.0,
                flags: MoveFlags {
                    on_ground: true,
                    horizontal_collision: false,
                },
            },
        );
        let sequence = signed(tick);
        let slot = |slot| SetCarriedItem { slot };
        // The block next to the lane the player stood beside at the start of this step.
        let beside = |ago: u32| BlockPos {
            x: soulshale_base::math::floor(at(tick - ago)),
            y,
            z: z + 1,
        };
        let click = |pos| UseItemOn {
            hand: Hand::MainHand,
            pos,
            face: 1,
            cursor_x: 0.5,
            cursor_y: 1.0,
            cursor_z: 0.5,
            inside: false,
            world_border_hit: false,
            sequence,
        };
        let dig = |action, pos| PlayerActionPacket {
            action,
            pos,
            direction: 1,
            sequence,
        };
        let menu = |slot, button, input| ContainerClick {
            container_id: (opened - 1) % 100 + 1,
            state_id: 0,
            slot,
            button,
            input,
            changed: Vec::new(),
            carried: HashedStack::default(),
        };
        match (tick + number * 7) % ROUND {
            2 => s.packet(tick, name, &slot(0)),
            4 => {
                let mut below = beside(0);
                below.y -= 1;
                s.packet(tick, name, &click(below));
            }
            8 => s.packet(tick, name, &slot(1)),
            10 => s.packet(tick, name, &dig(DigAction::StartDestroyBlock, beside(6))),
            30 => s.packet(tick, name, &dig(DigAction::StopDestroyBlock, beside(26))),
            40 => {
                opened += 1;
                s.packet(
                    tick,
                    name,
                    &click(BlockPos {
                        x: x + 5,
                        y,
                        z: z - 1,
                    }),
                );
            }
            43 => s.packet(tick, name, &menu(0, 0, ContainerInput::QuickMove)),
            46 => s.packet(tick, name, &menu(5, 1, ContainerInput::Pickup)),
            48 => s.packet(tick, name, &menu(12, 0, ContainerInput::Pickup)),
            50 => s.packet(tick, name, &menu(54, 0, ContainerInput::QuickMove)),
            54 => {
                let container_id = (opened - 1) % 100 + 1;
                s.packet(tick, name, &ContainerClose { container_id });
            }
            60 => s.packet(tick, name, &slot(2)),
            61 => s.packet(
                tick,
                name,
                &UseItem {
                    hand: Hand::MainHand,
                    sequence,
                    y_rot: yaw,
                    x_rot: 20.0,
                },
            ),
            96 => s.packet(tick, name, &dig(DigAction::DropItem, beside(0))),
            98 => s.packet(tick, name, &slot(3)),
            r @ (100 | 112) => {
                s.packet(tick, name, &Punch);
                if (i / 4) % 5 == 4 && gone.is_none() {
                    // An attack carries the id of its target.
                    s.actions
                        .push(json!({"tick": tick, "op": "packet", "entity": name,
                        "packet": "attack", "data": "00", "target": format!("p{}", i - 4)}));
                } else if r == 112 {
                    s.packet(tick, name, &dig(DigAction::SwapItemWithOffhand, beside(0)));
                }
            }
            _ => {}
        }
    }
}
