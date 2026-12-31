//! Steps that run in one job ([`super::system`]'s `joined_step`).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use soulshale_base::hash::FxHashMap;
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::light::ChunkLight;
use soulshale_chunk::slots::{
    ChunkGenerator, ChunkStatus, LightEngine, Neighbours, NullCodec, NullStore, ProtoChunk,
    WorldInfo,
};

use super::step_tests::Slow;
use crate::chunks::{ChunkSettings, ChunkSlots, Chunks, FULL_LEVEL};

/// Notes in which job each step of a chunk ran and the status it found.
#[derive(Default)]
struct Notes {
    job: AtomicUsize,
    steps: Mutex<FxHashMap<(ChunkPos, ChunkStatus), usize>>,
}

impl Notes {
    fn note(&self, step: ChunkStatus, targets: &[ProtoChunk]) {
        let mut steps = self.steps.lock().unwrap();
        for target in targets {
            assert_eq!(target.status.next(), Some(step), "{:?}", target.pos);
            let twice = steps.insert((target.pos, step), self.job.load(Ordering::Relaxed));
            assert_eq!(twice, None, "{step:?} of {:?} ran twice", target.pos);
        }
    }
}

struct Noting {
    info: WorldInfo,
    notes: Arc<Notes>,
    plugin: bool,
}

impl ChunkGenerator for Noting {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        ProtoChunk::empty(pos, &self.info)
    }

    fn generate(&self, step: ChunkStatus, targets: &mut [ProtoChunk], _: &mut Neighbours<'_>) {
        self.notes.note(step, targets);
    }

    fn generates_groups(&self) -> bool {
        true
    }

    fn runs_plugin_code(&self) -> bool {
        self.plugin
    }
}

struct NotingLight(Arc<Notes>);

impl LightEngine for NotingLight {
    fn initialize_light(&self, targets: &mut [ProtoChunk]) {
        self.0.note(ChunkStatus::InitializeLight, targets);
    }

    fn light_chunks(&self, _: &mut [ProtoChunk], _: &mut Neighbours<'_>) {}

    fn relight(&self, _: &[BlockPos], _: &Neighbours<'_>) -> Vec<(ChunkPos, ChunkLight)> {
        Vec::new()
    }
}

/// The biomes run in the job of the structure references and the light layers start in that of
/// the features, for single chunks and for groups; every step runs once, after the one before
/// it. A plugin's generator is called for one step per job.
#[test]
fn steps_with_nothing_between_them_share_a_job() {
    for (side, plugin) in [(1, false), (4, false), (1, true)] {
        let info = super::step_tests::world().0.info().clone();
        let notes = Arc::new(Notes::default());
        let pool = Arc::new(Slow::default());
        let slots = ChunkSlots {
            store: Arc::new(NullStore),
            codec: Arc::new(NullCodec),
            generator: Arc::new(Noting {
                info: info.clone(),
                notes: Arc::clone(&notes),
                plugin,
            }),
            light: Arc::new(NotingLight(Arc::clone(&notes))),
            executor: pool.clone(),
        };
        let settings = ChunkSettings {
            pregen_group_side: side,
            ..ChunkSettings::default()
        };
        let mut chunks = Chunks::new(info, settings, slots);
        let area: Vec<_> = (0..4)
            .flat_map(|x| (0..4).map(move |z| ChunkPos::new(x, z)))
            .collect();
        for &pos in &area {
            chunks.add_pregen_ticket(pos, FULL_LEVEL);
        }
        for _ in 0..20_000 {
            notes.job.fetch_add(1, Ordering::Relaxed);
            pool.run(1);
            chunks.tick();
            if area.iter().all(|&pos| chunks.is_full(pos)) {
                break;
            }
        }
        let steps = notes.steps.lock().unwrap();
        for pos in area {
            assert!(chunks.is_full(pos), "{pos:?}");
            let job = |step| steps[&(pos, step)];
            let (references, biomes) = (ChunkStatus::StructureReferences, ChunkStatus::Biomes);
            assert_eq!(job(references) == job(biomes), !plugin, "{pos:?}");
            let light = ChunkStatus::InitializeLight;
            assert_eq!(job(ChunkStatus::Features), job(light), "{pos:?}");
        }
    }
}
