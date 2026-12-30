//! More groups of the "events" step ([`super::events`]): another player next to the client
//! ([`super::guest`]), what the client asks for (command suggestions, statistics, a recipe it
//! lacks the items for, entity data), and what only plugins send (`tools/client-tour`):
//! resource packs, cookies, tab list texts, links, chat deletion, a transfer.

use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use sha1::{Digest as _, Sha1};
use soulshale_protocol::Packet;
use soulshale_protocol::chat::{LastSeenUpdate, MessageSignature, PackedSignature};
use soulshale_protocol::codec::write_varint;
use soulshale_protocol::packets::play::clientbound as cb;
use soulshale_protocol::packets::play::serverbound as sb;
use soulshale_protocol::types::{BlockPos, Vec3};

use super::events::Group;
use super::guest::Guest;
use super::{GUI_SCALE, HEIGHT, PLATFORM_Y, Session, WIDTH, sleep_ms};
use crate::Result;

pub(super) const GROUPS: &[Group] = &[
    (
        "another player",
        another_player,
        &[
            "add_entity",
            "animate",
            "block_destruction",
            "damage_event",
            "entity_event",
            "hurt_animation",
            "move_entity_pos",
            "move_entity_pos_rot",
            "player_chat",
            "player_combat_end",
            "player_info_remove",
            "player_info_update",
            "remove_entities",
            "rotate_head",
            "set_entity_data",
            "set_equipment",
            "swing_animation",
        ],
    ),
    (
        "suggestions, statistics, recipe",
        asked,
        &[
            "award_stats",
            "command_suggestions",
            "place_ghost_recipe",
            "tag_query",
        ],
    ),
    (
        "vehicle moves and biomes",
        moves,
        &[
            "chunks_biomes",
            "move_minecart_along_track",
            "move_vehicle",
            "teleport_entity",
        ],
    ),
    (
        "tab list, links, cookies, deleted chat",
        plugin,
        &[
            "cookie_request",
            "custom_chat_completions",
            "custom_payload",
            "debug_sample",
            "delete_chat",
            "game_test_highlight_pos",
            "select_advancements_tab",
            "server_links",
            "store_cookie",
            "tab_list",
        ],
    ),
    (
        "resource pack",
        resource_pack,
        &["resource_pack", "resource_pack_pop", "resource_pack_push"],
    ),
    ("transfer", transfer, &["transfer"]),
];

/// The groups that need not run for every version every night ([`super::events::Selection`]).
pub(super) const RARE: &[&str] = &[
    "suggestions, statistics, recipe",
    "vehicle moves and biomes",
    "tab list, links, cookies, deleted chat",
    "resource pack",
    "transfer",
];

impl Session {
    /// Sends the client a packet of the server's version as a plugin does.
    fn packet<P: Packet>(&mut self, packet: &P) -> Result<()> {
        let mut body = Vec::new();
        write_varint(&mut body, P::ID);
        packet.encode(&mut body);
        let hex = hex(&body);
        self.tour("packet", &hex)
    }

    /// `/tour <what> <client> <rest>` of the test plugin.
    fn tour(&mut self, what: &str, rest: &str) -> Result<()> {
        let command = format!("tour {what} {} {rest}", self.name);
        let out = self.rcon(command.trim_end())?;
        if out.trim() == "done" {
            Ok(())
        } else {
            Err(format!("`{}`: {}", command.trim_end(), out.trim()))
        }
    }

    /// Waits for `text` in what the client answered to packs and cookie requests.
    fn answered(&mut self, seconds: u64, text: &str) -> Result<()> {
        let command = format!("tour answers {}", self.name);
        let start = Instant::now();
        let mut all = String::new();
        while start.elapsed() < Duration::from_secs(seconds) {
            let out = self.rcon(&command)?;
            all.push_str(out.trim_start_matches("answers:"));
            all.push(' ');
            if all.contains(text) {
                return Ok(());
            }
            sleep_ms(200);
        }
        Err(format!("the client did not answer `{text}`, only `{all}`"))
    }

    /// Closes whatever screen the client has open, on every version.
    fn close_screen(&mut self) -> Result<()> {
        self.packet(&cb::ContainerCloseClientbound { container_id: 0 })?;
        sleep_ms(200);
        Ok(())
    }

    /// Clicks a point of the screen in GUI pixels.
    fn click_gui(&self, x: i32, y: i32) -> Result<()> {
        let (x, y) = ((x * GUI_SCALE).to_string(), (y * GUI_SCALE).to_string());
        self.xdo(&["mousemove", &x, &y, "sleep", "0.2", "click", "1"])?;
        sleep_ms(400);
        Ok(())
    }

    /// Whether the client's version has cookies and transfers (1.20.5).
    fn has_cookies(&self) -> bool {
        !["1.20.1", "1.20.2", "1.20.3", "1.20.4"].contains(&self.version.as_str())
    }
}

fn another_player(s: &mut Session) -> Result<()> {
    let (x, y, n) = (s.x, PLATFORM_Y, s.name.clone());
    let g = format!("guest{x}");
    let place = format!("tp {g} {x}.5 {y} -1.5 180 0");
    s.run(&[format!("gamemode survival {n}")])?;
    let guest = Guest::join(s.port, &g)?;
    s.run(&[
        format!("gamemode survival {g}"),
        format!("clear {g}"),
        place.clone(),
    ])?;
    sleep_ms(700);
    guest.walk([0.0, 0.0, -1.0], 6)?;
    guest.walk([0.0, 0.0, 1.0], 4)?;
    s.screenshot("events-another-player");
    // Equipment, sneaking, sprinting, a swing, eating, a shield, a bow.
    s.run(&[
        format!("item replace entity {g} armor.head with player_head[profile={{name:\"Player\"}}]"),
        format!("item replace entity {g} armor.chest with iron_chestplate[trim={{pattern:\"sentry\",material:\"gold\"}}]"),
        format!("item replace entity {g} armor.legs with leather_leggings[dyed_color=255]"),
        format!("item replace entity {g} armor.feet with diamond_boots[enchantments={{protection:4}}]"),
        format!("item replace entity {g} weapon.offhand with shield"),
        format!("item replace entity {g} weapon.mainhand with bow"),
        format!("item replace entity {g} inventory.0 with arrow 5"),
        format!("effect give {g} glowing 2"),
    ])?;
    let sneak = |shift| {
        sb::PlayerInput(sb::Input {
            shift,
            ..sb::Input::default()
        })
    };
    guest.send(sneak(true))?;
    sleep_ms(200);
    guest.send(sneak(false))?;
    let entity = guest.entity()?;
    for action in [
        sb::PlayerAction::StartSprinting,
        sb::PlayerAction::StopSprinting,
    ] {
        guest.send(sb::PlayerCommand {
            entity_id: entity,
            action,
            data: 0,
        })?;
        sleep_ms(100);
    }
    guest.send(sb::Punch)?;
    for hand in [sb::Hand::MainHand, sb::Hand::OffHand] {
        guest.send(sb::UseItem {
            hand,
            sequence: 1,
            y_rot: 90.0,
            x_rot: 0.0,
        })?;
        sleep_ms(400);
        guest.send(dig(sb::DigAction::ReleaseUseItem, BlockPos::default(), 2))?;
        sleep_ms(100);
    }
    s.packet(&cb::Animate {
        entity_id: entity,
        action: 1,
    })?;
    // Blocks: cracks, then one placed.
    let block = BlockPos::new(x + 1, y - 1, -1);
    s.run(&[
        format!("setblock {} {} {} obsidian", block.x, block.y, block.z),
        format!("item replace entity {g} weapon.mainhand with diamond_pickaxe"),
    ])?;
    guest.send(dig(sb::DigAction::StartDestroyBlock, block, 3))?;
    sleep_ms(700);
    guest.send(dig(sb::DigAction::AbortDestroyBlock, block, 4))?;
    // Hits, teams, chat, game modes, latency, a vehicle.
    let team = format!("guests{x}");
    guest.send(sb::Chat {
        message: "hello everyone".to_owned(),
        timestamp: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|t| i64::try_from(t.as_millis()).ok())
            .unwrap_or(0),
        salt: 0,
        signature: None,
        last_seen: LastSeenUpdate::default(),
    })?;
    s.run(&[
        format!("damage {g} 1 player_attack by {n}"),
        format!("damage {n} 1 player_attack by {g}"),
        format!("team add {team}"),
        format!("team join {team} {g}"),
        format!("team modify {team} prefix {{text:\"[G] \",color:\"gold\"}}"),
        format!("team modify {team} color red"),
        format!("execute as {g} run say hello"),
        format!("execute as {g} run me waves"),
        format!("execute as {g} run msg {n} psst"),
        format!("team remove {team}"),
        format!("gamemode creative {g}"),
        format!("gamemode spectator {g}"),
        format!("gamemode survival {g}"),
        format!(
            "summon oak_boat {}.5 {y} -1.5 {{Tags:[\"tour{x}\",\"gb{x}\"]}}",
            x - 1
        ),
        format!("ride {g} mount @e[tag=gb{x},limit=1]"),
    ])?;
    sleep_ms(300);
    s.run(&[
        format!("ride {g} dismount"),
        // Out of sight and back.
        format!("tp {g} {x}.5 {y} 600"),
    ])?;
    sleep_ms(300);
    s.run(std::slice::from_ref(&place))?;
    sleep_ms(300);
    s.run(&[format!("kill {g}")])?;
    sleep_ms(500);
    guest.send(sb::ClientCommand {
        action: sb::ClientCommandAction::PerformRespawn,
    })?;
    sleep_ms(500);
    s.run(&[
        place,
        format!("item replace entity {g} weapon.mainhand with totem_of_undying"),
    ])?;
    sleep_ms(300);
    s.run(&[
        format!("damage {g} 100 generic"),
        format!("kick {g} bye"),
        format!("effect give {n} instant_health 1 4"),
    ])?;
    sleep_ms(300);
    drop(guest);
    Ok(())
}

fn dig(action: sb::DigAction, pos: BlockPos, sequence: i32) -> sb::PlayerActionPacket {
    sb::PlayerActionPacket {
        action,
        pos,
        direction: 1,
        sequence,
    }
}

fn asked(s: &mut Session) -> Result<()> {
    let (x, y, n) = (s.x, PLATFORM_Y, s.name.clone());
    // The server answers these: loot tables, boss bars, objectives.
    s.run(&[format!("bossbar add tour:s{x} \"Bar\"")])?;
    for line in ["/loot give @s loot chests/", "/bossbar get "] {
        s.key("t")?;
        sleep_ms(300);
        s.xdo(&["type", "--delay", "15", line])?;
        sleep_ms(400);
        s.screenshot("events-suggestions");
        s.key("ctrl+a")?;
        s.key("BackSpace")?;
        s.key("Return")?;
        sleep_ms(200);
    }
    s.run(&[format!("bossbar remove tour:s{x}")])?;
    // The third button of the pause screen.
    s.key("Escape")?;
    sleep_ms(500);
    s.xdo(&["key", "--delay", "80", "Tab", "Tab", "Tab", "Return"])?;
    sleep_ms(600);
    s.screenshot("events-statistics");
    s.close_screen()?;
    // F3+I copies the data of the block in front.
    s.look_ahead()?;
    s.run(&[format!("setblock {x} {y} 2 barrel")])?;
    sleep_ms(300);
    s.key("F3+i")?;
    sleep_ms(300);
    // The only recipe in the book, without the items for it: what lies around from the groups
    // before (a mob's bone) unlocks its own recipe once picked up. Each fails without a match.
    for command in [
        "kill @e[type=item]".to_owned(),
        format!("clear {n}"),
        format!("recipe take {n} *"),
    ] {
        let _ = s.rcon(&command);
    }
    s.run(&[
        format!("setblock {x} {y} 2 air"),
        format!("gamemode survival {n}"),
        format!("recipe give {n} crafting_table"),
    ])?;
    s.key("e")?;
    sleep_ms(500);
    let (w, h) = (WIDTH / GUI_SCALE, HEIGHT / GUI_SCALE);
    s.click_gui((w - 176) / 2 + 114, h / 2 - 13)?;
    s.click_gui((w - 147) / 2 - 86 + 23, (h - 166) / 2 + 43)?;
    s.screenshot("events-recipe");
    s.click_gui((w - 176) / 2 + 77 + 114, h / 2 - 13)?;
    s.key("Escape")?;
    s.run(&[format!("recipe take {n} *")])
}

fn moves(s: &mut Session) -> Result<()> {
    let (x, y, n) = (s.x, PLATFORM_Y, s.name.clone());
    let at = |z: f64| Vec3 {
        x: f64::from(x) + 0.5,
        y: f64::from(y),
        z,
    };
    s.run(&[
        format!("summon oak_boat {x}.5 {y} -3.5 {{Tags:[\"tour{x}\",\"mb{x}\"]}}"),
        format!("summon minecart {x}.5 {y} 1.5 {{Tags:[\"tour{x}\",\"mc{x}\"]}}"),
        format!("ride {n} mount @e[tag=mb{x},limit=1]"),
    ])?;
    sleep_ms(400);
    s.run(&[
        format!("tp @e[tag=mb{x}] {x}.5 {y} -2.5"),
        format!("execute as @e[tag=mb{x}] at @s run tp @s ~ ~1 ~ ~10 ~"),
        format!("tp @e[tag=mc{x}] {x}.5 {y} 2.5 90 0"),
    ])?;
    sleep_ms(300);
    s.packet(&cb::MoveVehicleBack {
        position: at(-4.5),
        y_rot: 20.0,
        x_rot: 0.0,
    })?;
    let id = s.rcon(&format!("tour id @e[tag=mc{x},limit=1]"))?;
    let id = id
        .trim()
        .strip_prefix("id: ")
        .and_then(|i| i.parse().ok())
        .ok_or(format!("tour id: {id}"))?;
    let step = |z: f64| cb::MinecartStep {
        position: at(z),
        movement: Vec3 {
            x: 0.0,
            y: 0.0,
            z: 0.1,
        },
        y_rot: 64,
        x_rot: 0,
        weight: 1.0,
    };
    s.packet(&cb::MoveMinecartAlongTrack {
        entity_id: id,
        steps: vec![step(1.6), step(1.8), step(2.0)],
    })?;
    s.run(&[
        format!("ride {n} dismount"),
        format!(
            "fillbiome {} {y} -8 {} {} 0 cherry_grove",
            x - 3,
            x + 3,
            y + 3
        ),
        format!("fillbiome {} {y} -8 {} {} 0 the_void", x - 3, x + 3, y + 3),
    ])?;
    sleep_ms(500);
    Ok(())
}

fn plugin(s: &mut Session) -> Result<()> {
    let n = s.name.clone();
    s.tour("show", "")?;
    s.xdo(&["keydown", "Tab", "sleep", "0.7"])?;
    s.screenshot("events-tab-list");
    s.xdo(&["keyup", "Tab"])?;
    s.tour("hide", "")?;
    s.tour("channels", "")?;
    if s.has_cookies() {
        s.tour("cookie", "crumbs")?;
        s.answered(5, "cookie=crumbs")?;
    }
    s.run(&[format!("execute as {n} run say to be deleted")])?;
    s.packet(&cb::DeleteChat {
        signature: PackedSignature::Full(MessageSignature(Box::new([7; 256]))),
    })?;
    s.packet(&cb::DebugSample {
        sample: vec![50_000_000, 20_000_000, 1_000_000, 29_000_000],
        kind: cb::DebugSampleType::TickTime,
    })?;
    let pos = BlockPos::new(s.x, PLATFORM_Y, 0);
    s.packet(&cb::GameTestHighlightPos {
        absolute: pos,
        relative: BlockPos::default(),
    })?;
    s.packet(&cb::SelectAdvancementsTab { tab: None })?;
    // The links of the pause screen.
    s.key("Escape")?;
    sleep_ms(500);
    s.screenshot("events-links");
    s.close_screen()
}

fn resource_pack(s: &mut Session) -> Result<()> {
    let pack = pack()?;
    let hash = hex(&Sha1::digest(pack));
    let web = Web::start(pack)?;
    s.tour(
        "pack",
        &format!("http://127.0.0.1:{}/pack.zip {hash}", web.port),
    )?;
    sleep_ms(700);
    s.screenshot("events-pack-prompt");
    // The prompt's first button accepts.
    s.xdo(&["key", "--delay", "80", "Tab", "Return"])?;
    // `resource_pack_status`: 0 loaded.
    let loaded = s.answered(30, "pack=0 ");
    s.screenshot("events-pack-loaded");
    loaded?;
    s.tour("unpack", "")?;
    sleep_ms(1200);
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// A small pack every version takes.
fn pack() -> Result<&'static [u8]> {
    static PACK: OnceLock<std::result::Result<Vec<u8>, String>> = OnceLock::new();
    PACK.get_or_init(|| {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, text) in [
            (
                "pack.mcmeta",
                "{\"pack\":{\"description\":\"tour\",\"pack_format\":15,\
                 \"supported_formats\":[15,999],\"min_format\":15,\"max_format\":999}}",
            ),
            (
                "assets/minecraft/lang/en_us.json",
                "{\"menu.game\":\"Tour pack\"}",
            ),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .map_err(|e| format!("pack: {e}"))?;
            zip.write_all(text.as_bytes())
                .map_err(|e| format!("pack: {e}"))?;
        }
        zip.finish()
            .map(std::io::Cursor::into_inner)
            .map_err(|e| format!("pack: {e}"))
    })
    .as_deref()
    .map_err(Clone::clone)
}

/// A web server that answers every request with the same file, until dropped.
struct Web {
    port: u16,
    stop: Arc<AtomicBool>,
}

impl Web {
    #[allow(
        clippy::disallowed_methods,
        reason = "thread of a test tool, not a server thread"
    )]
    fn start(file: &'static [u8]) -> Result<Self> {
        let error = |e: std::io::Error| format!("pack server: {e}");
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(error)?;
        let port = listener.local_addr().map_err(error)?.port();
        listener.set_nonblocking(true).map_err(error)?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                let Ok((mut client, _)) = listener.accept() else {
                    sleep_ms(20);
                    continue;
                };
                let _ = client.set_nonblocking(false);
                let _ = client.set_read_timeout(Some(Duration::from_secs(5)));
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.ends_with(b"\r\n\r\n") {
                    match client.read(&mut buf) {
                        Ok(n) if n > 0 => request.extend(buf.iter().take(n)),
                        _ => break,
                    }
                }
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    file.len()
                );
                let _ = client.write_all(head.as_bytes());
                let _ = client.write_all(file);
            }
        });
        Ok(Self { port, stop })
    }
}

impl Drop for Web {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// To the same server through the same relay; cookies travel along.
fn transfer(s: &mut Session) -> Result<()> {
    let n = s.name.clone();
    if !s.has_cookies() {
        return Ok(());
    }
    s.tour("cookie", "carried")?;
    s.answered(5, "cookie=carried")?;
    let joined = format!("{n} joined the game");
    let count = |s: &Session| s.client_log().matches(&joined).count();
    let before = count(s);
    s.run(&[format!("transfer 127.0.0.1 {} {n}", s.join_port)])?;
    let start = Instant::now();
    while count(s) == before {
        if start.elapsed() > Duration::from_secs(30) {
            s.screenshot("events-transfer");
            return Err(format!(
                "not back 30 s after the transfer: {}",
                s.disconnect_reason()
            ));
        }
        sleep_ms(300);
    }
    sleep_ms(1500);
    s.tour("cookie", "")?;
    s.answered(5, "cookie=carried")
}
