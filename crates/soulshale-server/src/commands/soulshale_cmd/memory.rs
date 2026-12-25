//! `soulshale memory`: the process's resident memory and what it is made of.

use soulshale_protocol::text::Component;
use soulshale_protocol::text::style;

use super::{
    Detail, ServerFacts, WorldSnapshot, bytes_or_unknown, field, limit_text, lines_hover, short, t,
    value,
};
use crate::diagnostics;
use crate::global::Global;

/// `soulshale memory`.
pub(super) fn memory(
    _: &Global,
    facts: &ServerFacts,
    worlds: &[WorldSnapshot],
    _: Detail,
    _: Option<&str>,
) -> Vec<Component> {
    memory_impl(
        facts,
        worlds,
        soulshale_platform::limits::process(),
        soulshale_platform::limits::huge_page_memory(),
    )
}

/// Computed memory breakdown shared by `/soulshale memory` and the plugin memory report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemoryData {
    pub(crate) process_rss_bytes: Option<u64>,
    pub(crate) process_peak_bytes: Option<u64>,
    pub(crate) process_owned_bytes: Option<u64>,
    pub(crate) memory_limit_bytes: Option<u64>,
    pub(crate) huge_pages_bytes: Option<u64>,
    pub(crate) allocator_active_bytes: Option<u64>,
    pub(crate) allocator_reserve_bytes: Option<u64>,
    pub(crate) program_bytes: Option<u64>,
    pub(crate) outside_heap_bytes: Option<u64>,
    pub(crate) other_bytes: Option<u64>,
    pub(crate) plugins: usize,
    pub(crate) jvm: bool,
    pub(crate) tick_history_bytes: u64,
    pub(crate) chunks_bytes: u64,
    pub(crate) chunk_stored_bytes: u64,
    pub(crate) entities_bytes: u64,
    pub(crate) block_entities_bytes: u64,
    pub(crate) chunk_packets_bytes: u64,
    pub(crate) generation_state_bytes: u64,
    pub(crate) generation_jobs_bytes: u64,
    pub(crate) network: Option<NetworkMemoryData>,
    pub(crate) worlds: Vec<WorldMemoryData>,
}

/// Network buffer figures in [`MemoryData`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NetworkMemoryData {
    pub(crate) connections: usize,
    pub(crate) buffers_bytes: u64,
    pub(crate) queued_bytes: u64,
}

/// Per-world memory breakdown in [`MemoryData`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorldMemoryData {
    pub(crate) dimension: String,
    pub(crate) chunks_bytes: u64,
    pub(crate) chunk_stored_bytes: u64,
    pub(crate) entities_bytes: u64,
    pub(crate) block_entities_bytes: u64,
    pub(crate) chunk_packets_bytes: u64,
    pub(crate) generation_state_bytes: u64,
    pub(crate) generation_jobs_bytes: u64,
    pub(crate) generation_jobs: usize,
    pub(crate) generator_loaded: bool,
}

/// Computes the shared memory breakdown from server facts, world snapshots, and OS stats.
pub(crate) fn memory_data(
    facts: &ServerFacts,
    worlds: &[WorldSnapshot],
    process: soulshale_platform::limits::ProcessStats,
    huge_pages: Option<u64>,
) -> MemoryData {
    let mut chunks_bytes = 0u64;
    let mut chunk_stored_bytes = 0u64;
    let mut entities_bytes = 0u64;
    let mut block_entities_bytes = 0u64;
    let mut chunk_packets_bytes = 0u64;
    let mut generation_state_bytes = 0u64;
    let mut generation_jobs_bytes = 0u64;
    let mut world_rows = Vec::with_capacity(worlds.len());
    for w in worlds {
        let (
            chunks,
            stored,
            entities,
            block_entities,
            packets,
            gen_state,
            gen_jobs,
            jobs,
            generator_loaded,
        ) = w
            .memory
            .as_ref()
            .map_or((0, 0, 0, 0, 0, 0, 0, 0, false), |m| {
                (
                    m.chunks as u64,
                    m.chunk_stored as u64,
                    m.entities as u64,
                    m.block_entities as u64,
                    m.packets as u64,
                    m.generation_state as u64,
                    m.generation as u64,
                    m.generation_jobs,
                    m.generator,
                )
            });
        chunks_bytes += chunks;
        chunk_stored_bytes += stored;
        entities_bytes += entities;
        block_entities_bytes += block_entities;
        chunk_packets_bytes += packets;
        generation_state_bytes += gen_state;
        generation_jobs_bytes += gen_jobs;
        world_rows.push(WorldMemoryData {
            dimension: w.dimension.clone(),
            chunks_bytes: chunks,
            chunk_stored_bytes: stored,
            entities_bytes: entities,
            block_entities_bytes: block_entities,
            chunk_packets_bytes: packets,
            generation_state_bytes: gen_state,
            generation_jobs_bytes: gen_jobs,
            generation_jobs: jobs,
            generator_loaded,
        });
    }
    let tick_history_bytes = (crate::tick_rate::HISTORY * 8) as u64;
    let network = facts.net.map(|net| NetworkMemoryData {
        connections: net.connections,
        buffers_bytes: net.buffers as u64,
        queued_bytes: net.queued as u64,
    });
    let counted = chunks_bytes
        + chunk_stored_bytes
        + entities_bytes
        + block_entities_bytes
        + chunk_packets_bytes
        + tick_history_bytes
        + generation_state_bytes
        + generation_jobs_bytes
        + network.map_or(0, |n| n.buffers_bytes);
    let program_bytes = process
        .rss
        .zip(process.owned)
        .map(|(rss, owned)| rss.saturating_sub(owned));
    let allocator_reserve_bytes = facts.allocator.reserve;
    let outside_heap_bytes = facts
        .allocator
        .active
        .zip(process.owned)
        .map(|(active, owned)| {
            owned.saturating_sub(active.saturating_add(allocator_reserve_bytes.unwrap_or(0)))
        });
    let known = counted
        + program_bytes.unwrap_or(0)
        + allocator_reserve_bytes.unwrap_or(0)
        + outside_heap_bytes.unwrap_or(0);
    let other_bytes = match (facts.allocator.active, outside_heap_bytes) {
        (Some(active), Some(_)) => Some(active.saturating_sub(counted)),
        _ => process.rss.map(|rss| rss.saturating_sub(known)),
    };
    MemoryData {
        process_rss_bytes: process.rss,
        process_peak_bytes: process.peak,
        process_owned_bytes: process.owned,
        memory_limit_bytes: facts.memory_limit,
        huge_pages_bytes: huge_pages,
        allocator_active_bytes: facts.allocator.active,
        allocator_reserve_bytes,
        program_bytes,
        outside_heap_bytes,
        other_bytes,
        plugins: facts.plugins,
        jvm: facts.jvm,
        tick_history_bytes,
        chunks_bytes,
        chunk_stored_bytes,
        entities_bytes,
        block_entities_bytes,
        chunk_packets_bytes,
        generation_state_bytes,
        generation_jobs_bytes,
        network,
        worlds: world_rows,
    }
}

/// The lines of `soulshale memory`: the parts the server counts (world data, cached chunk
/// packets, network buffers), the program's file pages, the allocator's reserve and what lies
/// outside the allocator's pages where the system and the allocator tell them, and the rest of
/// the heap as "Other"; `huge_pages` is the resident memory in transparent huge pages.
pub(super) fn memory_impl(
    facts: &ServerFacts,
    worlds: &[WorldSnapshot],
    process: soulshale_platform::limits::ProcessStats,
    huge_pages: Option<u64>,
) -> Vec<Component> {
    let data = memory_data(facts, worlds, process, huge_pages);
    let mut hover = vec![format!(
        "Peak: {}",
        bytes_or_unknown(data.process_peak_bytes)
    )];
    if let Some(huge) = data.huge_pages_bytes.filter(|&h| h > 0) {
        hover.push(format!(
            "In transparent huge pages: {}\nSetting: performance.memory.huge-pages",
            diagnostics::bytes(huge)
        ));
    }
    let mut lines = vec![
        style::title(t("memory", "Memory", vec![])),
        lines_hover(
            style::text(t(
                "memory.process",
                "Process: %s of %s",
                vec![
                    value(bytes_or_unknown(data.process_rss_bytes)),
                    value(limit_text(data.memory_limit_bytes)),
                ],
            )),
            &hover,
        ),
    ];
    for (key, label, about, per) in world_parts(worlds) {
        let bytes: u64 = per.iter().map(|(_, b)| b).sum();
        let mut hover: Vec<String> = Vec::new();
        if !about.is_empty() {
            hover.push(about.to_owned());
        }
        hover.extend(
            per.iter()
                .filter(|(w, _)| !w.is_empty())
                .map(|(w, b)| format!("{}: {}", short(w), diagnostics::bytes(*b))),
        );
        lines.push(part(key, label, bytes, &hover));
    }
    let generation = generation_part(worlds);
    lines.push(part(
        "memory.generation",
        "Chunk generation",
        generation.0,
        &generation.1,
    ));
    if let Some(net) = facts.net {
        lines.push(part(
            "memory.network",
            "Network buffers",
            net.buffers as u64,
            &net_hover(net),
        ));
    }
    let system_parts = [
        (
            "memory.program",
            "Program",
            data.program_bytes,
            "Code and constant tables, read from the program file:\n\
             the system drops them when memory runs short\n\
             and reads them again when they are used",
        ),
        (
            "memory.reserve",
            "Allocator reserve",
            data.allocator_reserve_bytes,
            "Freed memory the allocator keeps for reuse:\n\
             it goes back to the system about a second after it was freed",
        ),
        (
            "memory.outside_heap",
            "Outside the heap",
            data.outside_heap_bytes,
            "Memory outside the allocator's pages: the threads' stacks,\n\
             the allocator's own tables and what libraries map themselves\n\
             (such as the Open Bukkit Layer's JVM)",
        ),
    ];
    for (key, label, bytes, about) in system_parts {
        if let Some(bytes) = bytes {
            lines.push(part(key, label, bytes, &[about.to_owned()]));
        }
    }
    lines.push(lines_hover(
        field(
            "memory.other",
            "Other",
            style::value(bytes_or_unknown(data.other_bytes)),
        ),
        &other_hover(facts, worlds, data.outside_heap_bytes.is_none()),
    ));
    lines
}

/// What chunk generation holds: the state chunks being generated keep between their steps,
/// and the copies the jobs running now work on; with the hover per world.
fn generation_part(worlds: &[WorldSnapshot]) -> (u64, Vec<String>) {
    let mut bytes = 0u64;
    let mut hover = vec![
        "The state of the chunks being generated (between\n\
         their steps) and the chunk copies of the jobs running now"
            .to_owned(),
    ];
    for w in worlds {
        let Some(m) = &w.memory else {
            continue;
        };
        let (state, jobs) = (m.generation_state as u64, m.generation as u64);
        bytes += state + jobs;
        if state + jobs > 0 {
            hover.push(format!(
                "{}: {} state, {} in {} jobs",
                short(&w.dimension),
                diagnostics::bytes(state),
                diagnostics::bytes(jobs),
                m.generation_jobs
            ));
        }
    }
    (bytes, hover)
}

/// The hover of the network line: the connections and what is queued for them.
fn net_hover(net: soulshale_net::NetMemory) -> Vec<String> {
    let mut hover = vec!["Receive and send buffers of the connections".to_owned()];
    hover.push(format!("{} connections", net.connections));
    if let Some(each) = net.buffers.checked_div(net.connections) {
        hover.push(format!(
            "{} per connection",
            diagnostics::bytes(each as u64)
        ));
    }
    hover.push(format!(
        "Queued to send: {}\n(chunk packets in the queues are shared with\nthe cached chunk packets)",
        diagnostics::bytes(net.queued as u64)
    ));
    hover
}

/// A part of the memory as a line with its hover lines.
fn part(key: &str, label: &str, bytes: u64, hover: &[String]) -> Component {
    let line = field(key, label, style::value(diagnostics::bytes(bytes)));
    if hover.is_empty() {
        line
    } else {
        lines_hover(line, hover)
    }
}

/// A part the worlds count: key, label, what it holds, and the bytes per world.
type WorldPart = (&'static str, &'static str, &'static str, Vec<(String, u64)>);

/// The parts the worlds count (and the tick history).
fn world_parts(worlds: &[WorldSnapshot]) -> [WorldPart; 5] {
    let per_world = |f: fn(&diagnostics::WorldMemory) -> usize| -> Vec<(String, u64)> {
        worlds
            .iter()
            .map(|w| {
                (
                    w.dimension.clone(),
                    w.memory.as_ref().map_or(0, |m| f(m) as u64),
                )
            })
            .collect()
    };
    [
        (
            "memory.chunks",
            "Chunks",
            "Blocks, light and heightmaps, and the tags stored\n\
             with them (entities and POI of chunks not live, ticks)",
            per_world(|m| m.chunks + m.chunk_stored),
        ),
        ("memory.entities", "Entities", "", per_world(|m| m.entities)),
        (
            "memory.block_entities",
            "Block entities",
            "",
            per_world(|m| m.block_entities),
        ),
        (
            "memory.chunk_packets",
            "Chunk packets",
            "Encoded chunks cached for sending,\nshared by the players that load them",
            per_world(|m| m.packets),
        ),
        (
            "memory.tick_history",
            "Tick history",
            "",
            vec![(String::new(), (crate::tick_rate::HISTORY * 8) as u64)],
        ),
    ]
}

/// What "Other" holds: the game's data, the world generators in memory, the plugins; with
/// `everything_else` also what lies outside the allocator's pages.
fn other_hover(
    facts: &ServerFacts,
    worlds: &[WorldSnapshot],
    everything_else: bool,
) -> Vec<String> {
    let generators: Vec<&str> = worlds
        .iter()
        .filter(|w| w.memory.is_some_and(|m| m.generator))
        .map(|w| short(&w.dimension))
        .collect();
    let mut other = vec![
        "Game data and registries, caches, the work buffers".to_owned(),
        "of chunk generation and light, the allocator's gaps".to_owned(),
    ];
    if everything_else {
        other.push("Thread stacks, the allocator's own tables".to_owned());
    }
    other.push(if generators.is_empty() {
        "World generators: none in memory".to_owned()
    } else {
        format!("World generators of {}", generators.join(", "))
    });
    other.push(format!("and {} plugins", facts.plugins));
    if facts.jvm && everything_else {
        // The layer's JVM allocates outside Soulshale's accounting: its heap, code and
        // threads are part of the process's resident memory, so of "Other".
        other.push("Includes the Open Bukkit Layer's JVM (heap, code, threads)".to_owned());
    }
    other
}
