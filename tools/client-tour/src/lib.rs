//! `/tour <what> <player>`: what only a plugin sends to a client, for the "events" step of
//! `cargo xtask multiversion client-parity` (`xtask/src/realclients/more.rs`).

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fmt::Write as _;

use soulshale_plugin::abi::client::{completion_action, server_link};
use soulshale_plugin::event::ResourcePack;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Npc, ServerLink, TabEntry, raw};

/// The pack [`Tour`] pushes and pops.
const PACK: Uuid = Uuid::from_u128(0x7061_636b);
/// The tab list entry without a player.
const ENTRY: Uuid = Uuid::from_u128(0x0065_6e74_7279);
const COOKIE: &str = "tour:cookie";
/// The `textures` property of a profile: a skin on Mojang's texture server.
const SKIN: &str = "eyJ0ZXh0dXJlcyI6eyJTS0lOIjp7InVybCI6Imh0dHA6Ly90ZXh0dXJlcy5taW5lY3JhZnQubmV0L3RleHR1cmUvMWE0YWY3MTg0NTVkNGFhYjUyOGU3YTYxZjg2ZmEyNWU2YTM2OWQxNzY4ZGNiMTNmN2RmMzE5YTcxM2ViODEwYiJ9fX0=";

#[derive(Default)]
struct Tour {
    /// What the clients answered to packs and cookie requests.
    answers: HashMap<Uuid, String>,
    npcs: HashMap<Uuid, Uuid>,
}

type Run = fn(&mut Tour, &Ctx<'_>, Player, &str) -> Result<()>;

/// The actions with the player and the rest of the line.
const ACTIONS: &[(&str, Run)] = &[
    ("show", show),
    ("hide", hide),
    ("channels", channels),
    ("cookie", cookie),
    ("pack", pack),
    ("unpack", |_, _, player, _| {
        player.pop_resource_pack(Some(PACK))
    }),
    ("packet", packet),
];

/// Tab list texts and an entry with a skin, an NPC with a skin, links, chat words.
fn show(this: &mut Tour, ctx: &Ctx<'_>, player: Player, _: &str) -> Result<()> {
    player.tab_list(
        &text!("<gold>Header</gold>\n<hover:show_text:'more'>second line</hover>"),
        &text!("<gray>Footer <click:open_url:'https://example.com'>link</click>"),
    )?;
    player.view().tab_entry(
        &TabEntry::new(ENTRY, "Entry")
            .skin(SKIN, None)
            .latency(50)
            .display_name(text!("<red>An entry")),
    )?;
    let at = ctx.entity(player.uuid()).location()?;
    let pos = Vec3 {
        z: at.pos.z + 4.0,
        ..at.pos
    };
    let npc = Npc::player("TourNpc").skin(SKIN, None).listed(true);
    let npc = ctx.world(at.world).spawn_npc(&npc, pos, 180.0, 0.0)?;
    this.npcs.insert(player.uuid(), npc);
    let label = text!("<aqua>Our page");
    player.server_links(&[
        ServerLink::known(server_link::WEBSITE, "https://example.com"),
        ServerLink::custom(&label, "https://example.com/page"),
    ])?;
    player.chat_completions(completion_action::SET, &["tourword", "otherword"])
}

fn hide(this: &mut Tour, ctx: &Ctx<'_>, player: Player, _: &str) -> Result<()> {
    if let Some(npc) = this.npcs.remove(&player.uuid()) {
        ctx.entity(npc).remove()?;
    }
    player.view().remove_tab_entry(ENTRY)?;
    player.tab_list(&Text::default(), &Text::default())?;
    player.chat_completions(completion_action::REMOVE, &["otherword"])
}

fn channels(_: &mut Tour, _: &Ctx<'_>, player: Player, _: &str) -> Result<()> {
    player.announce_channels(&["tour:channel", "tour:other"])?;
    player.plugin_message("tour:channel", b"some bytes")?;
    player.plugin_message("tour:unknown", &[0; 300])
}

fn cookie(_: &mut Tour, _: &Ctx<'_>, player: Player, value: &str) -> Result<()> {
    if !value.is_empty() {
        raw::client::store_cookie(player.uuid(), COOKIE, value.as_bytes())?;
    }
    raw::client::request_cookie(player.uuid(), COOKIE)
}

/// `<url> <sha1>`.
fn pack(_: &mut Tour, _: &Ctx<'_>, player: Player, rest: &str) -> Result<()> {
    let (url, hash) = rest.split_once(' ').unwrap_or((rest, ""));
    player.push_resource_pack(&ResourcePack {
        id: PACK,
        url,
        hash,
        prompt: Some(&text!("<yellow>Load the pack")),
        required: false,
    })
}

/// A packet body of the server's version in hexadecimal digits.
fn packet(_: &mut Tour, _: &Ctx<'_>, player: Player, hex: &str) -> Result<()> {
    let body: Option<Vec<u8>> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i.saturating_add(2))?, 16).ok())
        .collect();
    player.send_packet(&body.ok_or_else(|| Error::msg("not hexadecimal"))?)
}

impl Plugin for Tour {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        load.on::<event::PlayerResourcePack>()
            .handle(|this, _ctx, e| {
                let _ = write!(
                    this.answers.entry(e.player()).or_default(),
                    "pack={} ",
                    e.status()
                );
                Ok(())
            })?;
        load.on::<event::CookieResponse>().handle(|this, _ctx, e| {
            let value = String::from_utf8_lossy(e.value()).into_owned();
            let _ = write!(
                this.answers.entry(e.player()).or_default(),
                "cookie={value} "
            );
            Ok(())
        })?;
        let mut command = Command::<Self>::literal("tour").requires_level(2).then(
            Command::literal("answers").then(
                Command::<Self>::argument("player", ArgType::Player).executes(|this, _ctx, inv| {
                    let player = inv.players("player").first().copied().unwrap_or(Uuid::NIL);
                    let answers = this.answers.remove(&player).unwrap_or_default();
                    inv.reply(&text!("answers: {answers}"))?;
                    Ok(1)
                }),
            ),
        );
        command = command.then(Command::literal("id").then(
            Command::<Self>::argument("entity", ArgType::Entity).executes(|_, ctx, inv| {
                let entity = inv.entities("entity").first().copied().unwrap_or(Uuid::NIL);
                let id = ctx.entity(entity).network_id()?;
                inv.reply(&text!("id: {id}"))?;
                Ok(1)
            }),
        ));
        for &(name, run) in ACTIONS {
            command = command.then(
                Command::literal(name).then(
                    Command::<Self>::argument("player", ArgType::Player)
                        .executes(move |this, ctx, inv| act(this, ctx, inv, run))
                        .then(
                            Command::<Self>::argument("rest", ArgType::GreedyString)
                                .executes(move |this, ctx, inv| act(this, ctx, inv, run)),
                        ),
                ),
            );
        }
        load.command(command)?;
        Ok(Self::default())
    }
}

fn act(
    this: &mut Tour,
    ctx: &Ctx<'_>,
    inv: &soulshale_plugin::Invocation<'_>,
    run: Run,
) -> Result<i32> {
    let player = inv
        .players("player")
        .first()
        .copied()
        .ok_or_else(|| Error::msg("no player"))?;
    let rest = inv.string("rest").unwrap_or_default();
    run(this, ctx, Player::new(player), rest)?;
    inv.reply(&text!("done"))?;
    Ok(1)
}

soulshale_plugin::export_plugin!(Tour);
