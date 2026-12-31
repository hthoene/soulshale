//! Everything a recorder observes after a tick: a hash per part and, for the tick that is
//! written in full, a line `part`, `key`, `value` (separated by tabs) per thing.

use std::collections::HashMap;
use std::fmt::{self, Write as _};

use serde_json::Value;
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::{BlockStates, ChunkLight, PalettedContainer, ProtoChunk};
use soulshale_data::block::{BlockId, BlockState};
use soulshale_game::level::Level;
use soulshale_game::poi::Occupancy;
use soulshale_nbt::Tag;
use soulshale_protocol::sets::ClientboundPlay;
use soulshale_world::entity::EntityId;
use soulshale_world::ticks::LevelTicks;

use crate::game_world::entity_detail;
use crate::world::{ScenarioWorld, state_name};

/// The parts of a tick's state, in the order of their hashes.
pub const PARTS: [&str; 11] = [
    "world",
    "random",
    "blocks",
    "light",
    "block ticks",
    "fluid ticks",
    "block entities",
    "entities",
    "points of interest",
    "commands",
    "packets",
];
const WORLD: usize = 0;
const RANDOM: usize = 1;
const BLOCKS: usize = 2;
const LIGHT: usize = 3;
const BLOCK_TICKS: usize = 4;
const FLUID_TICKS: usize = 5;
const BLOCK_ENTITIES: usize = 6;
const ENTITIES: usize = 7;
const POI: usize = 8;
const COMMANDS: usize = 9;
const PACKETS: usize = 10;

/// A 64-bit hash of a stream of bytes; the same bytes in other pieces give another one.
#[derive(Clone, Copy, Default)]
struct Hash(u64);

impl Hash {
    fn word(&mut self, word: u64) {
        let mixed = (self.0.rotate_left(26) ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = mixed ^ (mixed >> 32);
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.word(bytes.len() as u64);
        for chunk in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.word(u64::from_le_bytes(word));
        }
    }
}

impl fmt::Write for Hash {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.bytes(s.as_bytes());
        Ok(())
    }
}

/// Where the observed things go: their part's hash and, for a full tick, a line.
struct Out<'a> {
    hashes: [Hash; PARTS.len()],
    text: Option<&'a mut String>,
}

impl Out<'_> {
    /// `key` has `value`, hashed as written.
    fn put(&mut self, part: usize, key: impl fmt::Display, value: impl fmt::Display) {
        let _ = write!(self.hashes[part], "{key}\t{value}");
        self.line(part, key, value);
    }

    /// The line of `key` in a full tick, without hashing.
    fn line(&mut self, part: usize, key: impl fmt::Display, value: impl fmt::Display) {
        if let Some(text) = &mut self.text {
            let line = format!("{}\t{key}\t{value}", PARTS[part]).replace('\n', "\\n");
            text.push_str(&line);
            text.push('\n');
        }
    }

    /// The saved data `nbt` of `key`, one line per field.
    fn saved(&mut self, part: usize, key: &str, nbt: &soulshale_nbt::Compound) {
        let mut fields: Vec<(&str, &Tag)> = nbt.iter().collect();
        fields.sort_unstable_by_key(|f| f.0);
        for (field, tag) in fields {
            self.hashes[part].bytes(field.as_bytes());
            hash_tag(&mut self.hashes[part], tag);
            if self.text.is_some() {
                let mut value = String::new();
                write_tag(&mut value, tag);
                self.line(part, format_args!("{key} {field}"), value);
            }
        }
    }

    /// The fields of a detail object of `key`.
    fn detail(&mut self, part: usize, key: &str, detail: &serde_json::Map<String, Value>) {
        for (field, value) in detail {
            self.put(part, format_args!("{key} {field}"), value);
        }
    }
}

/// Hashes a tag; the fields of a compound have no order.
fn hash_tag(h: &mut Hash, tag: &Tag) {
    h.word(u64::from(tag.tag_type().id()));
    match tag {
        Tag::Byte(v) => h.word(i64::from(*v).cast_unsigned()),
        Tag::Short(v) => h.word(i64::from(*v).cast_unsigned()),
        Tag::Int(v) => h.word(i64::from(*v).cast_unsigned()),
        Tag::Long(v) => h.word(v.cast_unsigned()),
        Tag::Float(v) => h.word(u64::from(v.to_bits())),
        Tag::Double(v) => h.word(v.to_bits()),
        Tag::String(v) => h.bytes(v.as_bytes()),
        Tag::ByteArray(v) => {
            h.word(v.len() as u64);
            for x in v {
                h.word(i64::from(*x).cast_unsigned());
            }
        }
        Tag::IntArray(v) => {
            h.word(v.len() as u64);
            for x in v {
                h.word(i64::from(*x).cast_unsigned());
            }
        }
        Tag::LongArray(v) => {
            h.word(v.len() as u64);
            for x in v {
                h.word(x.cast_unsigned());
            }
        }
        Tag::List(v) => {
            h.word(v.0.len() as u64);
            v.0.iter().for_each(|t| hash_tag(h, t));
        }
        Tag::Compound(c) => {
            let sum = c.iter().fold(0_u64, |sum, (key, tag)| {
                let mut field = Hash::default();
                field.bytes(key.as_bytes());
                hash_tag(&mut field, tag);
                sum.wrapping_add(field.0)
            });
            h.word(sum);
        }
    }
}

/// A tag as text, the fields of a compound by name; numbers are written so that different ones
/// look different.
fn write_tag(out: &mut String, tag: &Tag) {
    let _ = match tag {
        Tag::Byte(v) => write!(out, "{v}b"),
        Tag::Short(v) => write!(out, "{v}s"),
        Tag::Int(v) => write!(out, "{v}"),
        Tag::Long(v) => write!(out, "{v}L"),
        Tag::Float(v) => write!(out, "{v:?}f"),
        Tag::Double(v) => write!(out, "{v:?}"),
        Tag::String(v) => write!(out, "{v:?}"),
        Tag::ByteArray(v) => write!(out, "{v:?}"),
        Tag::IntArray(v) => write!(out, "{v:?}"),
        Tag::LongArray(v) => write!(out, "{v:?}"),
        Tag::List(v) => {
            out.push('[');
            for t in &v.0 {
                write_tag(out, t);
                out.push(',');
            }
            write!(out, "]")
        }
        Tag::Compound(c) => {
            let mut fields: Vec<(&str, &Tag)> = c.iter().collect();
            fields.sort_unstable_by_key(|f| f.0);
            out.push('{');
            for (key, tag) in fields {
                let _ = write!(out, "{key}:");
                write_tag(out, tag);
                out.push(',');
            }
            write!(out, "}}")
        }
    };
}

/// What the last tick saw of a section: its blocks, their hash and the positions of its blocks
/// with a block entity.
struct SeenSection {
    blocks: PalettedContainer<BlockStates>,
    hash: u64,
    block_entities: Vec<BlockPos>,
}

/// What the last tick saw of a chunk: only what changed since is read again.
struct SeenChunk {
    sections: Vec<SeenSection>,
    light: (ChunkLight, u64),
}

/// Observes the state after every tick.
#[derive(Default)]
pub(super) struct Observer {
    chunks: HashMap<(String, ChunkPos), SeenChunk>,
}

impl Observer {
    /// The hashes of [`PARTS`] after a tick, with the feedback of its commands; `text` gets the
    /// lines of a full tick.
    pub(super) fn observe(
        &mut self,
        world: &mut dyn ScenarioWorld,
        feedback: &[String],
        text: Option<&mut String>,
    ) -> Result<[u64; PARTS.len()], String> {
        let mut out = Out {
            hashes: [Hash::default(); PARTS.len()],
            text,
        };
        let mut seen = std::mem::take(&mut self.chunks);
        world.each_level(&mut |name, level| {
            world_values(&mut out, name, level);
            let mut chunks = Vec::new();
            level.chunks.for_each_full(&mut |pos| chunks.push(pos));
            chunks.sort_unstable_by_key(|c| (c.z, c.x));
            for &pos in &chunks {
                let Some(chunk) = level.chunks.chunk(pos) else {
                    continue;
                };
                let key = (name.to_owned(), pos);
                let now = see(seen.remove(&key), chunk);
                chunk_state(&mut out, name, level, pos, &now);
                self.chunks.insert(key, now);
            }
            for (part, ticks) in [
                (BLOCK_TICKS, level.chunks.block_ticks()),
                (FLUID_TICKS, level.chunks.fluid_ticks()),
            ] {
                scheduled(&mut out, part, name, ticks, &chunks);
            }
            points_of_interest(&mut out, name, level, &chunks);
            entities(&mut out, name, level);
        });
        let mut scores = Vec::new();
        world.scores(&mut scores);
        scores.sort_unstable();
        for (i, line) in scores.iter().enumerate() {
            out.put(WORLD, format_args!("score {i}"), line);
        }
        for (i, line) in feedback.iter().enumerate() {
            out.put(COMMANDS, i, line);
        }
        for (player, packets) in world.packets()? {
            for (i, packet) in packets.into_iter().enumerate() {
                packet_state(&mut out, &player, i, &packet);
            }
        }
        Ok(out.hashes.map(|h| h.0))
    }
}

/// The time, the weather, the raids and the randoms of a level.
fn world_values(out: &mut Out<'_>, name: &str, level: &mut Level) {
    let random = level.random().state();
    out.put(RANDOM, format_args!("{name} level random"), random);
    let position = level.rand_value();
    out.put(
        RANDOM,
        format_args!("{name} random tick positions"),
        position,
    );
    let sequences = level
        .random_sequences()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .to_nbt();
    out.saved(RANDOM, "random sequence", &sequences);
    let entity_seeds = level.seeds.parity_mut().resume_seed();
    out.put(
        RANDOM,
        format_args!("{name} seeds of new entities"),
        format_args!("{entity_seeds:?}"),
    );
    let clocks: Vec<i64> = level
        .values
        .clocks()
        .clocks
        .iter()
        .map(|c| c.total_ticks)
        .collect();
    out.put(
        WORLD,
        name,
        format_args!(
            "time {} clocks {clocks:?} weather {:?}",
            level.game_time(),
            level.weather()
        ),
    );
    let raids = level.entities.raids.save();
    out.saved(WORLD, &format!("{name} raids"), &raids);
}

/// Reads what changed in `chunk` since `before`.
fn see(before: Option<SeenChunk>, chunk: &ProtoChunk) -> SeenChunk {
    let (pos, blocks) = (chunk.pos, &chunk.chunk);
    let mut old = before.map(|b| (b.sections.into_iter(), b.light));
    let sections = (0..)
        .zip(blocks.sections())
        .map(|(i, section)| {
            let old = old.as_mut().and_then(|o| o.0.next());
            match old.filter(|o| o.blocks == *section.blocks()) {
                Some(same) => same,
                None => see_section(section.blocks(), pos, blocks.min_y() + 16 * i),
            }
        })
        .collect();
    let light = match old.map(|o| o.1).filter(|(l, _)| l == blocks.light()) {
        Some(same) => same,
        None => (blocks.light().clone(), hash_light(blocks.light())),
    };
    SeenChunk { sections, light }
}

fn see_section(
    blocks: &PalettedContainer<BlockStates>,
    chunk: ChunkPos,
    bottom: i32,
) -> SeenSection {
    let mut hash = Hash::default();
    let mut block_entities = Vec::new();
    for (i, state) in (0_i32..).zip(states(blocks)) {
        hash.word(u64::from(state.0));
        if state.block().info().block_entity != u16::MAX {
            block_entities.push(BlockPos::new(
                (chunk.x << 4) + (i & 15),
                bottom + (i >> 8),
                (chunk.z << 4) + ((i >> 4) & 15),
            ));
        }
    }
    SeenSection {
        blocks: blocks.clone(),
        hash: hash.0,
        block_entities,
    }
}

/// The blocks of a section in y, z, x order.
fn states(blocks: &PalettedContainer<BlockStates>) -> impl Iterator<Item = BlockState> + '_ {
    (0..4096).map(|i| BlockState(blocks.get(i)))
}

fn hash_light(light: &ChunkLight) -> u64 {
    let mut hash = Hash::default();
    for layer in light.sky().iter().chain(light.block()) {
        hash.bytes(&layer.to_bytes());
    }
    hash.0
}

/// The blocks, the light and the block entities of a chunk.
fn chunk_state(out: &mut Out<'_>, name: &str, level: &Level, pos: ChunkPos, now: &SeenChunk) {
    let inhabited = level.chunks.inhabited_time(pos).unwrap_or(0);
    out.put(
        WORLD,
        format_args!("{name} chunk {},{} inhabited", pos.x, pos.z),
        inhabited,
    );
    let min_section = level.chunks.chunk(pos).map_or(0, |c| c.chunk.min_y() >> 4);
    for (y, section) in (min_section..).zip(&now.sections) {
        out.hashes[BLOCKS].word(section.hash);
        if out.text.is_some() {
            let mut value = String::new();
            let mut run: (Option<BlockState>, u32) = (None, 0);
            for state in states(&section.blocks).map(Some).chain([None]) {
                if state == run.0 {
                    run.1 += 1;
                    continue;
                }
                if let Some(of) = run.0 {
                    let _ = write!(value, "{}*{}|", state_name(of), run.1);
                }
                run = (state, 1);
            }
            out.line(
                BLOCKS,
                format_args!("{name} section {},{y},{}", pos.x, pos.z),
                value,
            );
        }
        for &at in &section.block_entities {
            if let Some(nbt) = level.block_entity_nbt(at) {
                let key = format!("{name} {},{},{}", at.x, at.y, at.z);
                out.put(BLOCK_ENTITIES, &key, "");
                out.saved(BLOCK_ENTITIES, &key, &nbt);
            }
        }
    }
    out.hashes[LIGHT].word(now.light.1);
    if out.text.is_some() {
        let light = &now.light.0;
        for (kind, layers) in [("sky", light.sky()), ("block", light.block())] {
            for (y, layer) in (min_section - 1..).zip(layers) {
                let mut value = String::new();
                for byte in layer.to_bytes() {
                    let _ = write!(value, "{:x}{:x}", byte & 15, byte >> 4);
                }
                out.line(
                    LIGHT,
                    format_args!("{name} {kind} light {},{y},{}", pos.x, pos.z),
                    value,
                );
            }
        }
    }
}

/// The scheduled ticks in the order they run.
fn scheduled(out: &mut Out<'_>, part: usize, name: &str, ticks: &LevelTicks, chunks: &[ChunkPos]) {
    let mut all: Vec<_> = chunks.iter().flat_map(|&c| ticks.ticks_in(c)).collect();
    all.sort_by_key(LevelTicks::drain_order);
    for (i, t) in all.into_iter().enumerate() {
        let kind = if part == BLOCK_TICKS {
            BlockId(t.kind).name()
        } else {
            soulshale_data::registry::FLUID.name(t.kind).unwrap_or("?")
        };
        out.put(
            part,
            format_args!("{name} {i}"),
            format_args!(
                "{kind} at {},{},{} in tick {} priority {}",
                t.pos.x, t.pos.y, t.pos.z, t.trigger, t.priority.0
            ),
        );
    }
}

/// The points of interest and their free tickets.
fn points_of_interest(out: &mut Out<'_>, name: &str, level: &Level, chunks: &[ChunkPos]) {
    let Some(radius) = chunks
        .iter()
        .map(|c| c.x.abs().max(c.z.abs()) * 16 + 16)
        .max()
    else {
        return;
    };
    let mut records =
        level
            .entities
            .poi
            .in_square(|_| true, BlockPos::new(0, 0, 0), radius, Occupancy::Any);
    records.sort_unstable_by_key(|r| (r.pos.x, r.pos.y, r.pos.z));
    for r in records {
        out.put(
            POI,
            format_args!("{name} {},{},{}", r.pos.x, r.pos.y, r.pos.z),
            format_args!("{} free {}", r.ty.name(), r.free_tickets),
        );
    }
}

/// The order the entities tick in, and every entity with its position, motion, saved data, random, goals,
/// path, passengers and, for a player, its inventory, statistics and advancements.
fn entities(out: &mut Out<'_>, name: &str, level: &mut Level) {
    let (order, mut rows) = walk(level);
    out.put(ENTITIES, format_args!("{name} tick order"), order);
    let level: &Level = level;
    let ents = &level.entities;
    let core = ents.store.columns();
    rows.extend((0..core.id.len()).filter(|&r| !ents.store.is_ticking(core.id[r])));
    rows.sort_unstable_by_key(|&r| core.network_id[r].0);
    for row in rows {
        let id: EntityId = core.id[row];
        let network_id = core.network_id[row].0;
        let key = format!("{name} {} #{network_id}", core.kind[row].name());
        out.put(
            ENTITIES,
            &key,
            format_args!(
                "uuid {:x} at {:?} motion {:?} rotation {:?} flags {:?} pose {:?}",
                core.uuid[row],
                core.pos[row],
                core.velocity[row],
                core.rot[row],
                core.flags[row],
                core.pose[row]
            ),
        );
        let riders = ents.passengers_of(id);
        if !riders.is_empty() {
            let riders: Vec<_> = riders
                .iter()
                .filter_map(|&r| ents.store.row(r))
                .map(|r| core.network_id[r].0)
                .collect();
            out.put(
                ENTITIES,
                format_args!("{key} passengers"),
                format_args!("{riders:?}"),
            );
        }
        if let Some(nbt) = level.save_entity(id) {
            out.saved(ENTITIES, &key, &nbt);
        }
        if let Some(item) = ents.item(id) {
            out.put(ENTITIES, format_args!("{key} random"), item.random);
        }
        let data = level.game_data();
        if let Some(d) = entity_detail(data, ents, id, &|_| None, &|_| true, true, true, true) {
            out.detail(ENTITIES, &key, &d);
        }
        if let Some(player) = ents.player(id) {
            player_state(out, &key, player);
        }
    }
}

/// The entities in the order the next tick walks over them: their network ids and their rows.
fn walk(level: &mut Level) -> (String, Vec<usize>) {
    let store = &mut level.entities.store;
    let mut cursor = store.tick_cursor();
    let (mut order, mut rows) = (String::new(), Vec::new());
    while let Some(id) = store.next_to_tick(&mut cursor) {
        if let Some(row) = store.row(id) {
            let _ = write!(order, "{} ", store.columns().network_id[row].0);
            rows.push(row);
        }
    }
    (order, rows)
}

fn player_state(out: &mut Out<'_>, key: &str, player: &soulshale_game::player::PlayerData) {
    let mut saved = soulshale_nbt::Compound::new();
    player.inventory.save(&mut saved);
    soulshale_game::menu::save_menu_items(&player.inventory, &mut saved);
    player.survival.save(&mut saved);
    saved.insert("recipeBook", player.recipe_book.save());
    out.saved(ENTITIES, key, &saved);
    out.put(
        ENTITIES,
        format_args!("{key} statistics"),
        player.stats.to_json(),
    );
    let progress = &player.advancements;
    for (index, advancement) in progress.advancements().iter() {
        for (c, criterion) in (0_u16..).zip(&advancement.criteria) {
            if progress.criterion_done(index, c) {
                out.put(
                    ENTITIES,
                    format_args!("{key} criterion"),
                    format_args!("{}#{}", advancement.id, criterion.name),
                );
            }
        }
    }
}

/// A packet as sent.
fn packet_state(out: &mut Out<'_>, player: &str, index: usize, packet: &[u8]) {
    out.hashes[PACKETS].bytes(player.as_bytes());
    out.hashes[PACKETS].bytes(packet);
    if out.text.is_some() {
        let key = format!("to {player} {index}");
        match ClientboundPlay::decode(packet) {
            Ok(p) => out.line(PACKETS, key, format_args!("{p:?}")),
            Err(_) => out.line(PACKETS, key, format_args!("{packet:02x?}")),
        }
    }
}
