//! JSON serialization for `/soulshale lag`, `/soulshale profile`, and `/soulshale memory`
//! reports exposed to plugins via `soulshale.server::report`.

use serde_json::{Value, json};
use soulshale_base::ChunkPos;

use super::lag::{LagReport, LagRow, View};
use super::{Report, Row};
use crate::commands::MemoryData;

/// Version of the JSON report schema.
const SCHEMA_VERSION: u32 = 1;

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
    rows.iter().map(lag_row_json).collect()
}

fn finite_or_zero(value: f64) -> f64 {
    if value.is_finite() { value } else { 0.0 }
}

/// Serializes a finished [`LagReport`] as a schema-versioned JSON string.
pub(crate) fn lag_json(report: &LagReport) -> String {
    json!({
        "schema": SCHEMA_VERSION,
        "kind": "lag",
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

/// Serializes a finished profile [`Report`] as a schema-versioned JSON string.
pub(crate) fn profile_json(report: &Report) -> String {
    let tps = if report.seconds > 0.0 {
        finite_or_zero(report.ticks as f64 / report.seconds)
    } else {
        0.0
    };
    let w = &report.waste;
    json!({
        "schema": SCHEMA_VERSION,
        "kind": "profile",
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

/// Serializes a [`MemoryData`] snapshot as a schema-versioned JSON string.
pub(crate) fn memory_json(data: &MemoryData) -> String {
    let network = data.network.map(|n| {
        json!({
            "connections": n.connections,
            "buffers_bytes": n.buffers_bytes,
            "queued_bytes": n.queued_bytes,
        })
    });
    let worlds: Vec<Value> = data
        .worlds
        .iter()
        .map(|w| {
            json!({
                "dimension": w.dimension,
                "chunks_bytes": w.chunks_bytes,
                "chunk_stored_bytes": w.chunk_stored_bytes,
                "entities_bytes": w.entities_bytes,
                "block_entities_bytes": w.block_entities_bytes,
                "chunk_packets_bytes": w.chunk_packets_bytes,
                "generation_state_bytes": w.generation_state_bytes,
                "generation_jobs_bytes": w.generation_jobs_bytes,
                "generation_jobs": w.generation_jobs,
                "generator_loaded": w.generator_loaded,
            })
        })
        .collect();
    json!({
        "schema": SCHEMA_VERSION,
        "kind": "memory",
        "process_rss_bytes": data.process_rss_bytes,
        "process_peak_bytes": data.process_peak_bytes,
        "process_owned_bytes": data.process_owned_bytes,
        "memory_limit_bytes": data.memory_limit_bytes,
        "huge_pages_bytes": data.huge_pages_bytes,
        "allocator_active_bytes": data.allocator_active_bytes,
        "allocator_reserve_bytes": data.allocator_reserve_bytes,
        "program_bytes": data.program_bytes,
        "outside_heap_bytes": data.outside_heap_bytes,
        "other_bytes": data.other_bytes,
        "plugins": data.plugins,
        "jvm": data.jvm,
        "tick_history_bytes": data.tick_history_bytes,
        "network": network,
        "totals": {
            "chunks_bytes": data.chunks_bytes,
            "chunk_stored_bytes": data.chunk_stored_bytes,
            "entities_bytes": data.entities_bytes,
            "block_entities_bytes": data.block_entities_bytes,
            "chunk_packets_bytes": data.chunk_packets_bytes,
            "generation_state_bytes": data.generation_state_bytes,
            "generation_jobs_bytes": data.generation_jobs_bytes,
        },
        "worlds": worlds,
    })
    .to_string()
}
