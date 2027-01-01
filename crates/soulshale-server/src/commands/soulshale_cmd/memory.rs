//! `soulshale memory`: the process's resident memory and what it is made of.

use std::sync::Arc;

use soulshale_command::error::CommandError;
use soulshale_protocol::text::Component;
use soulshale_protocol::text::style;

use super::{
    CommandSource, Detail, ServerFacts, WorldSnapshot, bytes_or_unknown, field, limit_text,
    lines_hover, not_running, server_facts, short, t, value,
};
use crate::diagnostics::java_memory::{self, JavaMemory};
use crate::diagnostics::{self, snapshot};
use crate::server::Server;

/// `soulshale memory`: every world counts its parts between its ticks, then the JVM of the Open
/// Bukkit Layer is asked, off the worlds' threads, and the process is measured.
pub(super) fn memory(
    frame: &Arc<crate::frame::Frame>,
    source: &CommandSource,
) -> Result<i32, CommandError> {
    let handle = frame.handle.get().ok_or_else(not_running)?;
    let source = source.clone();
    handle.run_global(move |server: &mut Server| {
        let mut facts = server_facts(server, true);
        let global = Arc::clone(server.global_arc());
        let budget = Arc::clone(server.budget());
        server.gather_worlds(
            |world| snapshot(world, Detail::Memory),
            move |worlds: Vec<WorldSnapshot>| {
                let asked = Arc::clone(&global);
                java_memory::with(&asked, move |java| {
                    facts.java = java;
                    facts.allocator = budget.allocator_memory();
                    let process = soulshale_platform::limits::process();
                    let huge_pages = soulshale_platform::limits::huge_page_memory();
                    source.answer(
                        &global.parts(),
                        memory_impl(&facts, &worlds, process, huge_pages),
                    );
                });
            },
        );
    });
    Ok(1)
}

/// The lines of `soulshale memory`: the parts the server counts (world data, cached chunk
/// packets, network buffers), the program's file pages, the allocator's reserve and gaps, the JVM, the C
/// library's memory and what else lies outside the allocator's pages where the system, the
/// allocator and the JVM tell them, and the rest of the heap as "Other"; `huge_pages` is the
/// resident memory in transparent huge pages.
pub(super) fn memory_impl(
    facts: &ServerFacts,
    worlds: &[WorldSnapshot],
    process: soulshale_platform::limits::ProcessStats,
    huge_pages: Option<u64>,
) -> Vec<Component> {
    let mut hover = vec![format!("Peak: {}", bytes_or_unknown(process.peak))];
    if let Some(huge) = huge_pages.filter(|&h| h > 0) {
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
                    value(bytes_or_unknown(process.rss)),
                    value(limit_text(facts.memory_limit)),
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
    let rest = rest(facts, worlds, process);
    if let Some((java, bytes)) = facts.java.as_ref().zip(rest.java) {
        lines.push(part("memory.java", "Java", bytes, &java_hover(java)));
    }
    let apart = rest.outside_heap.is_some();
    let system_parts = [
        (
            "memory.libraries",
            "Native libraries",
            rest.libraries,
            "Memory in use by Java itself (garbage collector, names of classes,\n\
             compiler) and by libraries that plugins bring along, such as databases",
        ),
        (
            "memory.program",
            "Program",
            rest.program,
            "Code and constant tables, read from the program file:\n\
             the system drops them when memory runs short\n\
             and reads them again when they are used",
        ),
        (
            "memory.reserve",
            "Allocator reserve",
            facts.allocator.reserve,
            "Freed memory the allocator keeps for reuse:\n\
             it goes back to the system about a second after it was freed",
        ),
        (
            "memory.gaps",
            "Allocator gaps",
            facts.allocator.gaps.filter(|_| apart),
            "Room between the data in memory: a page that holds\n\
             a small piece of data stays whole. New data fills it first",
        ),
        (
            "memory.outside_heap",
            "Outside the heap",
            rest.unassigned.filter(|_| apart),
            match (rest.java, facts.jvm) {
                (Some(_), _) => {
                    "The threads' stacks, freed memory Java and the libraries keep\n\
                     for reuse, and the tables of the allocator and of Java's\n\
                     garbage collector"
                }
                (None, true) => {
                    "Java (the Open Bukkit Layer), which did not tell its memory,\n\
                     the threads' stacks, the allocator's own tables\n\
                     and what libraries map themselves"
                }
                (None, false) => {
                    "Memory outside the allocator's pages: the threads' stacks,\n\
                     the allocator's own tables and what libraries map themselves"
                }
            },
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
            style::value(bytes_or_unknown(if apart {
                rest.other
            } else {
                rest.unassigned
            })),
        ),
        &other_hover(facts, worlds, !apart, rest.java.is_some()),
    ));
    lines
}

/// The memory of the tick history.
pub(crate) fn tick_history_bytes() -> u64 {
    (crate::tick_rate::HISTORY * 8) as u64
}

/// The memory outside the parts the server counts itself, as far as the system and the allocator
/// tell it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Rest {
    /// The program's code and constant tables: resident memory the process does not own.
    pub(crate) program: Option<u64>,
    /// What the process owns beyond the allocator's pages: thread stacks, the allocator's own
    /// tables, memory other libraries map themselves.
    pub(crate) outside_heap: Option<u64>,
    /// With the allocator's pages known, what of them the counted parts and the gaps leave; else what of the
    /// resident memory they leave.
    pub(crate) other: Option<u64>,
    /// The JVM: its heap, classes, compiled code and direct buffers. A part of `outside_heap`,
    /// or of `other` where that is not known.
    pub(crate) java: Option<u64>,
    /// What the C library's allocator has handed out besides the direct buffers in `java`; a part
    /// of the same.
    pub(crate) libraries: Option<u64>,
    /// What `java` and `libraries` leave of it.
    pub(crate) unassigned: Option<u64>,
}

/// See [`Rest`].
pub(crate) fn rest(
    facts: &ServerFacts,
    worlds: &[WorldSnapshot],
    process: soulshale_platform::limits::ProcessStats,
) -> Rest {
    let counted = diagnostics::WorldMemory::total(worlds).bytes()
        + tick_history_bytes()
        + facts.net.map_or(0, |net| net.buffers as u64);
    let program = process
        .rss
        .zip(process.owned)
        .map(|(rss, owned)| rss.saturating_sub(owned));
    let reserve = facts.allocator.reserve.unwrap_or(0);
    let outside_heap = facts
        .allocator
        .active
        .zip(process.owned)
        .map(|(active, owned)| owned.saturating_sub(active + reserve));
    let other = match facts.allocator.active {
        Some(active) if outside_heap.is_some() => {
            Some(active.saturating_sub(counted + facts.allocator.gaps.unwrap_or(0)))
        }
        _ => {
            let known = counted + program.unwrap_or(0) + reserve;
            process.rss.map(|rss| rss.saturating_sub(known))
        }
    };
    let java = facts.java.as_ref().and_then(JavaMemory::total);
    let left = outside_heap
        .or(other)
        .map(|bytes| bytes.saturating_sub(java.unwrap_or(0)));
    let direct = facts.java.as_ref().and_then(|j| j.direct).unwrap_or(0);
    // Handed out memory nobody wrote to yet is not resident: more than there is left tells
    // nothing about where the memory is.
    let libraries = facts
        .allocator
        .libraries
        .filter(|_| java.is_some())
        .map(|bytes| bytes.saturating_sub(direct))
        .filter(|&bytes| left.is_some_and(|left| bytes <= left));
    Rest {
        program,
        outside_heap,
        other,
        java,
        libraries,
        unassigned: left.map(|left| left - libraries.unwrap_or(0)),
    }
}

/// The hover of the Java line: what the JVM told of its parts.
fn java_hover(java: &JavaMemory) -> Vec<String> {
    let bytes = diagnostics::bytes;
    let mut hover = vec!["The Open Bukkit Layer and its plugins".to_owned()];
    let mut line = |label: &str, value: Option<String>| {
        hover.extend(value.map(|value| format!("{label}: {value}")));
    };
    line("Heap in use", java.heap_used.map(bytes));
    line(
        "Heap reserved",
        java.heap_reserved.map(|reserved| match java.heap_resident {
            Some(resident) => format!("{}, {} of it in memory", bytes(reserved), bytes(resident)),
            None => bytes(reserved),
        }),
    );
    line("Heap limit", java.heap_limit.map(bytes));
    line(
        "Setting",
        java.heap_setting
            .as_ref()
            .map(|key| format!("{key} under [jvm] in plugins/openbukkit/config.toml")),
    );
    line("Loaded classes", java.classes.map(bytes));
    line("Compiled code", java.code.map(bytes));
    line("Direct buffers", java.direct.map(bytes));
    line("Threads", java.threads.map(|n| n.to_string()));
    line("Garbage collector", java.collector.clone());
    hover.push(
        "Heap that is reserved but not in use is normal:\n\
         Java keeps it and cleans up when it needs the space.\n\
         All Java plugins share it, Java does not tell the part of each"
            .to_owned(),
    );
    hover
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
            vec![(String::new(), tick_history_bytes())],
        ),
    ]
}

/// What "Other" holds: the game's data, the world generators in memory, the plugins; with
/// `everything_else` also what lies outside the allocator's pages, `java_apart` without the JVM's
/// own parts.
fn other_hover(
    facts: &ServerFacts,
    worlds: &[WorldSnapshot],
    everything_else: bool,
    java_apart: bool,
) -> Vec<String> {
    let generators: Vec<&str> = worlds
        .iter()
        .filter(|w| w.memory.is_some_and(|m| m.generator))
        .map(|w| short(&w.dimension))
        .collect();
    let mut other = vec![
        "Game data and registries, caches, the work buffers".to_owned(),
        "of chunk generation and light".to_owned(),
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
        // The layer's JVM allocates outside Soulshale's accounting: what it does not tell is
        // part of the process's resident memory, so of "Other".
        other.push(if java_apart {
            "Includes what Java does not tell: its garbage collector,\nnames of classes, compiler and threads".to_owned()
        } else {
            "Includes the Open Bukkit Layer's JVM (heap, code, threads)".to_owned()
        });
    }
    other
}
