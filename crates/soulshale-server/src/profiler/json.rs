//! The reports of `/soulshale lag`, `/soulshale profile` and `/soulshale memory` as JSON for
//! plugins (`soulshale.server`'s `report`), described in `docs/plugins-items.md`: a new field
//! keeps the schema, a changed or removed one raises it.

use serde_json::{Value, json};
use soulshale_base::ChunkPos;
use soulshale_platform::limits::ProcessStats;

use super::lag::{LagReport, LagRow, View};
use super::{Report, Row};
use crate::commands::{ServerFacts, rest, tick_history_bytes};
use crate::diagnostics::{WorldMemory, WorldSnapshot};

/// Version of the JSON report schema.
const SCHEMA_VERSION: u32 = 1;
/// The most rows of a ranking of the lag report: the one of the chunks has every chunk with an
/// entity or a block entity.
const LAG_ROWS: usize = 100;

fn chunk_json(chunk: Option<&(String, ChunkPos)>) -> Option<Value> {
    chunk.map(|(dimension, pos)| json!({ "dimension": dimension, "x": pos.x, "z": pos.z }))
}

fn lag_row_json(row: &LagRow) -> Value {
    let mut obj = json!({
        "name": row.name,
        "millis_per_tick": row.millis_per_tick,
        "percent": row.percent,
        "count": row.count,
        "details": row.details,
    });
    if let (Some(chunk), Some(map)) = (chunk_json(row.chunk.as_ref()), obj.as_object_mut()) {
        map.insert("chunk".to_owned(), chunk);
    }
    obj
}

fn row_json(row: &Row) -> Value {
    let mut obj = json!({
        "name": row.name,
        "millis_per_tick": row.millis_per_tick,
        "percent": row.percent,
        "count": row.count,
    });
    if let (Some(chunk), Some(map)) = (chunk_json(row.chunk.as_ref()), obj.as_object_mut()) {
        map.insert("chunk".to_owned(), chunk);
    }
    obj
}

fn rows_json(rows: &[Row]) -> Vec<Value> {
    rows.iter().map(row_json).collect()
}

fn lag_rows_json(rows: &[LagRow]) -> Vec<Value> {
    rows.iter().take(LAG_ROWS).map(lag_row_json).collect()
}

fn finite_or_zero(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

/// A [`LagReport`] that finished at this uptime.
pub(crate) fn lag_json(uptime_millis: u64, report: &LagReport) -> String {
    json!({
        "schema": SCHEMA_VERSION,
        "kind": "lag",
        "uptime_millis": uptime_millis,
        "seconds": finite_or_zero(report.seconds),
        "ticks": report.ticks,
        "mspt": finite_or_zero(report.mspt),
        "tps": finite_or_zero(report.tps()),
        "rankings": {
            "chunks": lag_rows_json(report.rows(View::Chunks)),
            "entities": lag_rows_json(report.rows(View::Entities)),
            "blocks": lag_rows_json(report.rows(View::Blocks)),
            "worlds": lag_rows_json(report.rows(View::Worlds)),
            "plugins": lag_rows_json(report.rows(View::Plugins)),
        },
    })
    .to_string()
}

/// A profile [`Report`] that finished at this uptime.
pub(crate) fn profile_json(uptime_millis: u64, report: &Report) -> String {
    let tps = if report.seconds > 0.0 {
        finite_or_zero(report.ticks as f64 / report.seconds)
    } else {
        0.0
    };
    let w = &report.waste;
    json!({
        "schema": SCHEMA_VERSION,
        "kind": "profile",
        "uptime_millis": uptime_millis,
        "seconds": finite_or_zero(report.seconds),
        "ticks": report.ticks,
        "mspt": finite_or_zero(report.mspt),
        "tps": tps,
        "sync_loads": {
            "count": report.sync_loads.0,
            "millis": u64::try_from(report.sync_loads.1.as_millis()).unwrap_or(u64::MAX),
        },
        "relights": {
            "computed": report.relights.computed,
            "discarded": report.relights.discarded,
            "millis": u64::try_from(report.relights.time.as_millis()).unwrap_or(u64::MAX),
        },
        "waste": {
            "made_full": w.made_full,
            "steps_skipped": w.steps_skipped,
            "loads_cancelled": w.loads_cancelled,
            "done_unneeded": w.done_unneeded,
            "unloaded_unfinished": w.unloaded_unfinished,
            "unloaded_unsent": w.unloaded_unsent,
            "reloaded": w.reloaded,
        },
        "phases": rows_json(&report.phases),
        "unattributed": rows_json(&report.unattributed),
        "entity_types": rows_json(&report.entity_types),
        "chunks": rows_json(&report.chunks),
        "plugins": rows_json(&report.plugins),
        "block_work": rows_json(&report.block_work),
        "spawning": rows_json(&report.spawning),
    })
    .to_string()
}

fn world_memory_json(m: &WorldMemory) -> Value {
    json!({
        "chunks_bytes": m.chunks,
        "chunk_stored_bytes": m.chunk_stored,
        "entities_bytes": m.entities,
        "block_entities_bytes": m.block_entities,
        "chunk_packets_bytes": m.packets,
        "generation_state_bytes": m.generation_state,
        "generation_jobs_bytes": m.generation,
        "generation_jobs": m.generation_jobs,
        "generator_loaded": m.generator,
    })
}

/// The parts of the memory, gathered at this uptime.
pub(crate) fn memory_json(
    uptime_millis: u64,
    facts: &ServerFacts,
    worlds: &[WorldSnapshot],
    process: ProcessStats,
    huge_pages: Option<u64>,
) -> String {
    let rest = rest(facts, worlds, process);
    let network = facts.net.map(|n| {
        json!({
            "connections": n.connections,
            "buffers_bytes": n.buffers,
            "queued_bytes": n.queued,
        })
    });
    let rows: Vec<Value> = worlds
        .iter()
        .map(|w| {
            let mut row = world_memory_json(&w.memory.unwrap_or_default());
            if let Some(map) = row.as_object_mut() {
                map.insert("dimension".to_owned(), json!(w.dimension));
            }
            row
        })
        .collect();
    json!({
        "schema": SCHEMA_VERSION,
        "kind": "memory",
        "uptime_millis": uptime_millis,
        "process_rss_bytes": process.rss,
        "process_peak_bytes": process.peak,
        "process_owned_bytes": process.owned,
        "memory_limit_bytes": facts.memory_limit,
        "huge_pages_bytes": huge_pages,
        "allocator_active_bytes": facts.allocator.active,
        "allocator_reserve_bytes": facts.allocator.reserve,
        "program_bytes": rest.program,
        "outside_heap_bytes": rest.outside_heap,
        "other_bytes": rest.other,
        "plugins": facts.plugins,
        "jvm": facts.jvm,
        "tick_history_bytes": tick_history_bytes(),
        "network": network,
        "totals": world_memory_json(&WorldMemory::total(worlds)),
        "worlds": rows,
    })
    .to_string()
}
