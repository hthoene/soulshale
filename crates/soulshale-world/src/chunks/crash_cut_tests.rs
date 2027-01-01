//! What a joint save point stores of a running generation: a crash after it leaves a world that
//! goes on as if it had not happened. A decorated chunk does not decorate again, so the save
//! point has to hold what it wrote into the chunks around it.

use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_chunk::ProtoChunk;
use soulshale_chunk::slots::{
    ChunkCodec, ChunkGenerator, ChunkStatus, ChunkStore, Completion, CompletionTarget, DimensionId,
    MemoryStore, Neighbours, Priority, RecordKey, StoreOp, StoreResult, Token, WorldInfo,
};
use soulshale_storage::{AnvilCodec, Compression};

use super::step_tests::{NoLight, Slow};
use super::{ChunkSettings, ChunkSlots, Chunks, FULL_LEVEL};
use crate::chunks::refused_tests::blank_world;

/// The features of each chunk set one block of their own in the 3×3 chunks around it.
struct Mark(WorldInfo);

/// Where the features of the chunk at `(-dx, -dz)` from a chunk put their block in it.
fn place(dx: i32, dz: i32) -> (u32, u32) {
    ((dx + 1).cast_unsigned(), (dz + 1).cast_unsigned())
}

impl ChunkGenerator for Mark {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        ProtoChunk::empty(pos, &self.0)
    }

    fn generate(
        &self,
        status: ChunkStatus,
        targets: &mut [ProtoChunk],
        neighbours: &mut Neighbours<'_>,
    ) {
        if status != ChunkStatus::Features {
            return;
        }
        for target in targets {
            for (dx, dz) in around() {
                let (x, z) = place(dx, dz);
                let pos = ChunkPos::new(target.pos.x + dx, target.pos.z + dz);
                let chunk = if (dx, dz) == (0, 0) {
                    &mut *target
                } else {
                    neighbours.get_mut(pos).expect("the features need it")
                };
                chunk.chunk.set_block(x, 0, z, 1);
            }
        }
    }
}

fn around() -> impl Iterator<Item = (i32, i32)> {
    (-1..=1).flat_map(|dx| (-1..=1).map(move |dz| (dx, dz)))
}

/// The chunk as the store has it.
fn stored(store: &MemoryStore, codec: &AnvilCodec, pos: ChunkPos) -> Option<ProtoChunk> {
    let (to, answer) = CompletionTarget::with_waker(Arc::new(|| {}));
    let key = RecordKey::chunk(DimensionId(0), pos);
    store.submit(Token(1), vec![StoreOp::Get(key)], Priority::Background, to);
    let Ok(Completion::Op { result, .. }) = answer.recv() else {
        panic!("no answer");
    };
    match result {
        StoreResult::Record(meta, bytes) => {
            Some(codec.decode(pos, &meta, &bytes).expect("a record").value)
        }
        _ => None,
    }
}

#[test]
fn a_joint_save_point_holds_what_decorated_chunks_wrote_around_them() {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let info = blank_world(&std::env::temp_dir());
    let codec = Arc::new(AnvilCodec::new(&info, Compression::Deflate));
    let store = Arc::new(MemoryStore::default());
    let pool = Arc::new(Slow::default());
    let slots = ChunkSlots {
        store: store.clone(),
        codec: codec.clone(),
        generator: Arc::new(Mark(info.clone())),
        light: Arc::new(NoLight),
        executor: pool.clone(),
    };
    let mut chunks = Chunks::new(info, ChunkSettings::default(), slots);
    let _ticket = chunks.add_ticket(ChunkPos::new(0, 0), FULL_LEVEL - 4);
    let (mut decorated, mut working) = (0, 0);
    for step in 0..3000 {
        pool.run(7);
        chunks.tick();
        if step % 50 != 0 {
            continue;
        }
        working += chunks.system.as_ref().map_or(0, |system| {
            let features = |h: &&super::system::ProtoHolder| {
                h.busy && h.status() >= Some(ChunkStatus::Terrain)
            };
            system.protos.values().filter(features).count()
        });
        // No other save: the store has the state of the last save point.
        chunks.start_save_round(None);
        chunks.begin_group(&|n, job| (0..n).for_each(job));
        pool.run(usize::MAX);
        chunks.end_group();
        for x in -12..=12 {
            for z in -12..=12 {
                let pos = ChunkPos::new(x, z);
                let Some(chunk) = stored(&store, &codec, pos) else {
                    continue;
                };
                if chunk.status < ChunkStatus::Features {
                    continue;
                }
                decorated += 1;
                for (dx, dz) in around() {
                    let at = ChunkPos::new(x + dx, z + dz);
                    let (bx, bz) = place(dx, dz);
                    let block = stored(&store, &codec, at).and_then(|c| c.chunk.block(bx, 0, bz));
                    assert_eq!(
                        block,
                        Some(1),
                        "step {step}: {pos:?} is decorated, not in {at:?}"
                    );
                }
            }
        }
    }
    assert!(decorated > 100 && working > 0, "{decorated} {working}");
}
