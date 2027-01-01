//! The movement `brawl`: many players who fight, build and use items on one platform, like an
//! event or a `PvP` arena. Builds the platform, hands out what the bots need (the slots of
//! `tools/loadbot/src/bot/brawl.rs`) and measures each thread of the server.

use std::collections::BTreeMap;
use std::process::Command;

use serde_json::Value;

use super::{Options, Result, Session, Target, command_output, round};
use crate::bench::commands;

pub(super) const MOVEMENT: &str = "brawl";
/// How far the bots go from the middle.
const RADIUS: &str = "25";
/// Half the side of the platform.
const EDGE: i32 = 40;
/// The platform's height, above all terrain.
const FLOOR: i32 = 200;

/// The load bot's arguments for a run with such a step.
pub(super) fn bot_args(o: &Options) -> &'static [&'static str] {
    if o.movements.iter().any(|m| m == MOVEMENT) {
        &["--radius", RADIUS]
    } else {
        &[]
    }
}

/// Before the bots of a step join: the platform is there and nobody fights.
pub(super) fn prepare(session: &mut Session) -> Result<()> {
    let mut lines: Vec<String> = [
        "gamerule spawn_mobs false",
        "gamerule keep_inventory true",
        "gamerule respawn_radius 15",
        "gamerule advance_time false",
        "gamerule advance_weather false",
        "gamerule send_command_feedback false",
        "gamerule immediate_respawn true",
        "time set noon",
    ]
    .map(str::to_owned)
    .to_vec();
    lines.push(format!("forceload add -{EDGE} -{EDGE} {EDGE} {EDGE}"));
    commands(&session.host, session.target, &lines)?;
    std::thread::sleep(std::time::Duration::from_secs(5));
    let e = EDGE;
    let quarters = [(-e, -e), (0, -e), (-e, 0), (0, 0)];
    let mut lines = quarters
        .map(|(x, z)| {
            let (to_x, to_z) = (x + e, z + e);
            format!("fill {x} {FLOOR} {z} {to_x} {FLOOR} {to_z} minecraft:stone")
        })
        .to_vec();
    lines.push(format!("setworldspawn 0 {} 0", FLOOR + 1));
    commands(&session.host, session.target, &lines)?;
    session.bot("movement still")
}

/// Once `players` bots are there: everybody gets the same things, and the fight begins.
pub(super) fn begin(session: &mut Session, players: u64) -> Result<()> {
    commands(&session.host, session.target, &kit(players))?;
    session.bot(&format!("movement {MOVEMENT}"))
}

fn kit(players: u64) -> Vec<String> {
    const ARMOUR: &str = r#"[enchantments={"minecraft:protection":4,"minecraft:unbreaking":3}]"#;
    let all = [
        (
            "hotbar.0",
            r#"diamond_sword[enchantments={"minecraft:sharpness":2}]"#,
        ),
        ("hotbar.1", "mace"),
        ("hotbar.2", r#"bow[enchantments={"minecraft:infinity":1}]"#),
        (
            "hotbar.3",
            r#"trident[enchantments={"minecraft:loyalty":3}]"#,
        ),
        (
            "hotbar.4",
            r#"splash_potion[max_stack_size=64,potion_contents="minecraft:swiftness"] 64"#,
        ),
        ("hotbar.5", "golden_apple 64"),
        ("hotbar.6", "ender_pearl 16"),
        ("hotbar.7", "dirt 64"),
        ("inventory.0", "arrow 64"),
        ("weapon.offhand", "totem_of_undying"),
    ];
    let armour = [
        ("hotbar.8", "iron_chestplate"),
        ("armor.head", "diamond_helmet"),
        ("armor.chest", "diamond_chestplate"),
        ("armor.legs", "diamond_leggings"),
        ("armor.feet", "diamond_boots"),
    ];
    let give =
        |who: &str, slot: &str, item: &str| format!("item replace entity {who} {slot} with {item}");
    let mut lines: Vec<String> = all.iter().map(|(s, item)| give("@a", s, item)).collect();
    lines.extend(
        armour
            .iter()
            .map(|(s, item)| give("@a", s, &format!("{item}{ARMOUR}"))),
    );
    for i in 0..players {
        let name = format!("bot{i:05}");
        if i % 16 == 8 {
            lines.push(give(&name, "armor.chest", "elytra[unbreakable={}]"));
            lines.push(give(&name, "hotbar.8", "firework_rocket 64"));
        }
        if i % 8 == 6 {
            lines.push(give(&name, "weapon.offhand", "shield"));
        }
    }
    lines.push("effect give @a minecraft:regeneration infinite 1".to_owned());
    lines
}

/// The CPU time of each thread name of the server so far, in clock ticks.
pub(super) type Threads = BTreeMap<String, u64>;

pub(super) fn threads(host: &str, target: Target) -> Option<Threads> {
    let out = command_output(Command::new("ssh").args([
        host,
        &format!(
            "cat /proc/$(systemctl show -p MainPID --value {})/task/*/stat 2> /dev/null; true",
            target.unit()
        ),
    ]))
    .ok()?;
    let mut all = Threads::new();
    for line in out.lines() {
        let (Some((_, rest)), Some((_, stat))) = (line.split_once('('), line.rsplit_once(')'))
        else {
            continue;
        };
        let name = rest.rsplit_once(')').map_or(rest, |(name, _)| name);
        let fields: Vec<&str> = stat.split_whitespace().collect();
        let time = |i: usize| fields.get(i).and_then(|f| f.parse::<u64>().ok());
        *all.entry(name.to_owned()).or_default() += time(11)? + time(12)?;
    }
    Some(all)
}

/// CPU milliseconds per tick of each thread name between two readings of `ticks` ticks.
pub(super) fn per_tick(a: &Threads, b: &Threads, clock_ticks: u64, ticks: u64) -> Value {
    let scale = 1e3 / clock_ticks.max(1) as f64 / ticks.max(1) as f64;
    b.iter()
        .map(|(name, t)| {
            let used = t.saturating_sub(a.get(name).copied().unwrap_or(0));
            (name.clone(), used as f64 * scale)
        })
        .filter(|(_, ms)| *ms >= 0.05)
        .map(|(name, ms)| (name, round(Some(ms))))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

#[test]
fn threads_are_counted_per_tick() {
    let a = Threads::from([("net".to_owned(), 100)]);
    let b = Threads::from([("net".to_owned(), 300), ("idle".to_owned(), 0)]);
    assert_eq!(per_tick(&a, &b, 100, 200), serde_json::json!({"net": 10.0}));
}

#[test]
fn every_bot_gets_its_weapons() {
    let lines = kit(16);
    assert!(
        lines
            .iter()
            .any(|l| l.contains("bot00008 armor.chest with elytra"))
    );
    assert_eq!(lines.iter().filter(|l| l.contains("shield")).count(), 2);
}
