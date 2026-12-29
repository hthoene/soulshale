//! A synchronous load of many chunks gives what loading them one by one gives.

use std::sync::{Arc, Mutex};

use soulshale_base::ChunkPos;
use soulshale_chunk::slots::{
    ChunkGenerator, ChunkStatus, MemoryStore, Neighbours, NullCodec, ProtoChunk, WorldInfo,
};

use super::area::load_area;
use super::step_tests::{NoLight, Ranked, world};
use crate::chunks::{ChunkSettings, ChunkSlots, Chunks};

/// Empty chunks that note the order of their features steps.
struct Noting(WorldInfo, Mutex<Vec<ChunkPos>>);

impl ChunkGenerator for Noting {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        ProtoChunk::empty(pos, &self.0)
    }

    fn generate(&self, status: ChunkStatus, chunks: &mut [ProtoChunk], _: &mut Neighbours<'_>) {
        if status == ChunkStatus::Features {
            self.1.lock().unwrap().extend(chunks.iter().map(|c| c.pos));
        }
    }
}

/// The chunks of the area in the order they went live, and the order of all features steps.
fn load(area: &[ChunkPos], player: Option<ChunkPos>, together: bool) -> [Vec<ChunkPos>; 2] {
    let info = world().0.info().clone();
    let generator = Arc::new(Noting(info.clone(), Mutex::default()));
    let slots = ChunkSlots {
        store: Arc::new(MemoryStore::default()),
        codec: Arc::new(NullCodec),
        generator: generator.clone(),
        light: Arc::new(NoLight),
        executor: Arc::new(Ranked::default()),
    };
    let settings = ChunkSettings {
        view_distance: 2,
        simulation_distance: 2,
        max_jobs: 4,
        vanilla_feature_order: true,
        ..ChunkSettings::default()
    };
    let mut chunks = Chunks::new(info, settings, slots);
    if let Some(at) = player {
        chunks.add_player_ticket(at);
        chunks.apply_tickets_between_ticks();
    }
    if together {
        for &pos in area {
            chunks.add_ticket(pos, 31);
        }
        assert!(load_area(&mut chunks, area));
    } else {
        for &pos in area {
            chunks.add_ticket(pos, 31);
            chunks.load_now(pos);
        }
    }
    let mut live = Vec::new();
    chunks.take_promoted(&mut live);
    live.retain(|pos| area.contains(pos));
    assert!(area.iter().all(|&pos| chunks.is_full(pos)));
    assert_eq!(live.len(), area.len(), "each goes live once");
    let features = generator.1.lock().unwrap().clone();
    [live, features]
}

/// The chunks go live in the order they were asked for, and any two features steps that write
/// into the same chunks run in the order of loading the chunks one by one, also where a player's
/// distance would order them otherwise.
#[test]
fn an_area_loads_like_its_chunks_one_by_one() {
    let area: Vec<ChunkPos> = (0..6)
        .flat_map(|x| (0..5).map(move |z| ChunkPos::new(x, z)))
        .collect();
    for player in [None, Some(ChunkPos::new(9, 7)), Some(ChunkPos::new(2, 3))] {
        let [live, features] = load(&area, player, true);
        assert_eq!(live, area, "player {player:?}");
        let [_, one_by_one] = load(&area, player, false);
        let written = |pos: &ChunkPos| area.iter().any(|a| a.chessboard_distance(*pos) <= 1);
        let place = |order: &[ChunkPos], pos| order.iter().position(|&p| p == pos);
        let steps: Vec<ChunkPos> = one_by_one.iter().copied().filter(written).collect();
        assert_eq!(steps.len(), 8 * 7);
        for (i, &first) in steps.iter().enumerate() {
            for &second in &steps[i + 1..] {
                if first.chessboard_distance(second) <= 2 {
                    assert!(
                        place(&features, first) < place(&features, second),
                        "player {player:?}: {first:?} before {second:?}"
                    );
                }
            }
        }
    }
}
