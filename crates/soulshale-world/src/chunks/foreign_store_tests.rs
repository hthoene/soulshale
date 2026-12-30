//! Saves with a store that writes later and reports commits as done at once (the default of
//! [`ChunkStore::commit`]).

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::slots::{
    ChunkStore, CompletionTarget, MemoryStore, Priority, RecordKey, RecordMeta, StoreOp,
    StoreResult, Token,
};
use soulshale_storage::{AnvilCodec, Compression};

use super::Chunks;
use super::owed::Owed;
use super::refused_tests::{blank_world, world_on};
use super::unsaveable_tests::{furnish, load, records, unload};

const POS: ChunkPos = ChunkPos::new(0, 0);

type Batch = (Token, Vec<StoreOp>, CompletionTarget);

/// Answers reads at once and keeps writes until [`Slow::write`].
#[derive(Default)]
struct Slow {
    store: MemoryStore,
    queued: Mutex<Vec<Batch>>,
}

impl ChunkStore for Slow {
    fn submit(&self, token: Token, ops: Vec<StoreOp>, priority: Priority, to: CompletionTarget) {
        if matches!(ops[..], [StoreOp::Get(_) | StoreOp::Meta(_), ..]) {
            self.store.submit(token, ops, priority, to);
        } else {
            self.queued.lock().expect("queued").push((token, ops, to));
        }
    }

    fn cancel(&self, _: Token) {}
}

impl Slow {
    /// Writes what is queued, or fails it; how many batches.
    fn write(&self, works: bool) -> usize {
        let queued = std::mem::take(&mut *self.queued.lock().expect("queued"));
        let count = queued.len();
        for (token, ops, to) in queued {
            if works {
                self.store.submit(token, ops, Priority::Background, to);
                continue;
            }
            for index in 0..ops.len() {
                let error = io::Error::other("the database is gone");
                to.post(token, index, StoreResult::Failed(error));
            }
        }
        count
    }
}

/// Starts a save and returns what it says after a few ticks each time it is asked.
fn save(chunks: &mut Chunks) -> impl Fn(&mut Chunks) -> Option<bool> + use<> {
    let saved = Arc::new(Mutex::new(None));
    let told = Arc::clone(&saved);
    chunks.start_save_round(None);
    chunks.when_saved(Box::new(move |ok| *told.lock().expect("told") = Some(ok)));
    move |chunks| {
        for _ in 0..60 {
            chunks.autosave_step(Duration::from_secs(1));
            chunks.tick();
        }
        *saved.lock().expect("told")
    }
}

#[test]
fn a_save_waits_for_the_writes_of_unloaded_chunks_and_tells_of_failed_ones() {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let info = blank_world(&std::env::temp_dir());
    let codec = Arc::new(AnvilCodec::new(&info, Compression::Deflate));
    let store = Arc::<Slow>::default();
    let mut chunks = world_on(info, codec, store.clone());
    let ticket = load(&mut chunks, POS);
    furnish(&mut chunks, POS);
    unload(&mut chunks, POS, ticket);

    let first = save(&mut chunks);
    assert_eq!(first(&mut chunks), None, "nothing is written yet");
    assert_eq!(records(&store.store, POS), [false; 3]);
    assert!(store.write(false) > 0);
    assert_eq!(first(&mut chunks), Some(false), "its writes failed");
    assert!(chunks.outstanding_writes());

    // The next save writes them again and is done with them only.
    let second = save(&mut chunks);
    assert_eq!(second(&mut chunks), None);
    assert!(store.write(true) > 0);
    assert_eq!(second(&mut chunks), Some(true));
    assert_eq!(records(&store.store, POS), [true; 3]);
    assert!(!chunks.outstanding_writes());

    // A loaded chunk is saved again as it is by then.
    let ticket = load(&mut chunks, POS);
    chunks.set_block(BlockPos::new(0, 4, 0), 1);
    let third = save(&mut chunks);
    assert_eq!(third(&mut chunks), None);
    assert!(store.write(false) > 0);
    assert_eq!(third(&mut chunks), Some(false));
    let fourth = save(&mut chunks);
    assert_eq!(fourth(&mut chunks), None);
    assert!(store.write(true) > 0);
    assert_eq!(fourth(&mut chunks), Some(true));
    unload(&mut chunks, POS, ticket);
}

#[test]
fn an_older_write_that_failed_never_follows_a_newer_one() {
    let key = RecordKey::chunk(soulshale_chunk::slots::DimensionId(0), POS);
    let put = |byte: u8| StoreOp::Put {
        key,
        meta: RecordMeta::default(),
        bytes: Arc::from([byte]),
    };
    let failed = || StoreResult::Failed(io::Error::other("full"));
    let mut owed = Owed::default();
    owed.submitted(Token(1), &[put(1)]);
    owed.commit(1);
    owed.submitted(Token(2), &[put(2)]);
    // The newer one belongs to the next commit: the first one lacks its write.
    owed.answered(Token(1), 0, failed());
    assert!(owed.settled(1) && !owed.settled(2));
    assert!(owed.result(1).is_err() && !owed.has_failed());
    // Answers in the other order, and the newest fails.
    owed.submitted(Token(3), &[put(3)]);
    owed.answered(Token(3), 0, failed());
    owed.answered(Token(2), 0, StoreResult::Done);
    let again = owed.take_failed(|_| true);
    assert!(matches!(&again[..], [StoreOp::Put { bytes, .. }] if bytes[..] == [3]));
    owed.commit(2);
    assert!(owed.settled(2) && owed.result(2).is_ok());
}
