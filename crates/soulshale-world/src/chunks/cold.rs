//! The chunk of a holder, live or cold (#298): a loaded chunk that does not tick, or whose
//! generation goes no further, is packed ([`ColdPacking`]) after it has been cold for a while and
//! unpacked on the next access.
//!
//! A read through `&self` ([`Slot::as_ref`]) unpacks into a copy that lives until the next
//! tick ([`Slot::settle`] makes it the live chunk again); a write ([`Slot::as_mut`]) unpacks
//! in place. Both log the chunk ([`ThawLog`]), so the runtime packs it again later. What the
//! runtime reads about the chunk to schedule it ([`Slot::status`]) or to store its entities,
//! POI and block entities ([`Slot::meta`], [`Slot::meta_mut`]) never unpacks it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use soulshale_base::ChunkPos;
use soulshale_chunk::{ColdCodec, ColdPacking, ProtoChunk};

/// The chunks unpacked since the runtime last looked.
#[derive(Clone, Debug, Default)]
pub(super) struct ThawLog(Arc<Mutex<Vec<ChunkPos>>>);

impl ThawLog {
    fn push(&self, pos: ChunkPos) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(pos);
    }

    /// Moves the logged chunks into `out`.
    pub(super) fn take(&self, out: &mut Vec<ChunkPos>) {
        out.append(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

/// The chunks of one owner (the world, the chunk system) that are packed soon or were.
#[derive(Debug, Default)]
pub(super) struct ColdQueue {
    /// Chunks that may be packed from a tick on, in tick order.
    pub(super) due: VecDeque<(u64, ChunkPos)>,
    /// The cold chunks unpacked since the last tick.
    pub(super) thawed: ThawLog,
}

impl ColdQueue {
    /// The next chunk that may be packed at `tick`.
    pub(super) fn next(&mut self, tick: u64) -> Option<ChunkPos> {
        let (_, pos) = self.due.pop_front_if(|(due, _)| *due <= tick)?;
        Some(pos)
    }
}

/// What a job made of a chunk ([`pack`]).
pub(super) struct Packed {
    /// The chunk as it was.
    pub(super) chunk: Arc<ProtoChunk>,
    /// Its blocks were dense: the same chunk with the blocks in its sections.
    sections: Option<Box<ProtoChunk>>,
    /// `None`: too little to gain.
    packing: Option<ColdPacking>,
}

/// Packs a chunk for [`Slot::freeze`], on a worker.
pub(super) fn pack(chunk: Arc<ProtoChunk>, codec: ColdCodec) -> Packed {
    let sections = chunk.chunk.is_dense().then(|| {
        let mut sections = Box::new(ProtoChunk::clone(&chunk));
        sections.chunk.pack_blocks();
        sections
    });
    let packing = sections.as_deref().unwrap_or(&chunk).chunk.pack_cold(codec);
    Packed {
        chunk,
        sections,
        packing,
    }
}

/// A packed chunk.
#[derive(Debug)]
pub(super) struct Cold {
    /// The chunk without its packed parts ([`soulshale_chunk::Chunk::strip_cold`]): everything
    /// but `chunk` is as it was.
    shell: ProtoChunk,
    packing: ColdPacking,
    /// The unpacked copy a read made, until [`Slot::settle`].
    thawed: OnceLock<Arc<ProtoChunk>>,
    log: ThawLog,
}

impl Cold {
    fn unpack(&self) -> ProtoChunk {
        let mut chunk = self.shell.clone();
        chunk.chunk.restore_cold(&self.packing);
        chunk
    }

    #[cold]
    #[inline(never)]
    fn read(&self) -> &Arc<ProtoChunk> {
        self.thawed.get_or_init(|| {
            self.log.push(self.shell.pos);
            Arc::new(self.unpack())
        })
    }
}

/// The chunk of a holder.
#[derive(Debug, Default)]
pub(super) enum Slot {
    /// Not loaded yet.
    #[default]
    Empty,
    Live(Arc<ProtoChunk>),
    Cold(Box<Cold>),
}

impl Slot {
    /// The chunk; a cold one is unpacked into a copy until the next [`Slot::settle`].
    #[inline]
    pub(super) fn as_ref(&self) -> Option<&Arc<ProtoChunk>> {
        match self {
            Slot::Live(chunk) => Some(chunk),
            Slot::Empty => None,
            Slot::Cold(cold) => Some(cold.read()),
        }
    }

    /// The chunk for writing; a cold one becomes live.
    #[inline]
    pub(super) fn as_mut(&mut self) -> Option<&mut Arc<ProtoChunk>> {
        if let Slot::Cold(_) = self {
            self.thaw();
        }
        match self {
            Slot::Live(chunk) => Some(chunk),
            _ => None,
        }
    }

    /// Whether there is no chunk yet.
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        matches!(self, Slot::Empty)
    }

    /// Puts `chunk` in; the one it replaces, unless that was packed.
    pub(super) fn replace(&mut self, chunk: Arc<ProtoChunk>) -> Option<Arc<ProtoChunk>> {
        match std::mem::replace(self, Slot::Live(chunk)) {
            Slot::Live(old) => Some(old),
            Slot::Empty => None,
            Slot::Cold(cold) => cold.thawed.into_inner(),
        }
    }

    /// The chunk if it is live (or was read since it was packed): no unpacking.
    #[inline]
    pub(super) fn live(&self) -> Option<&Arc<ProtoChunk>> {
        match self {
            Slot::Live(chunk) => Some(chunk),
            Slot::Empty => None,
            Slot::Cold(cold) => cold.thawed.get(),
        }
    }

    /// Takes the chunk out (a cold one unpacked).
    pub(super) fn take(&mut self) -> Option<Arc<ProtoChunk>> {
        self.thaw();
        match std::mem::take(self) {
            Slot::Live(chunk) => Some(chunk),
            _ => None,
        }
    }

    /// Whether the chunk is packed.
    #[inline]
    pub(super) fn is_cold(&self) -> bool {
        matches!(self, Slot::Cold(_))
    }

    /// The chunk for reading anything but its blocks, light and heightmaps (its biomes too),
    /// without unpacking.
    #[inline]
    pub(super) fn meta(&self) -> Option<&ProtoChunk> {
        match self {
            Slot::Live(chunk) => Some(chunk),
            Slot::Empty => None,
            Slot::Cold(cold) => Some(cold.thawed.get().map_or(&cold.shell, |c| &**c)),
        }
    }

    /// The chunk for changing anything but its `chunk`, without unpacking.
    pub(super) fn meta_mut(&mut self) -> Option<&mut ProtoChunk> {
        self.settle();
        match self {
            Slot::Live(chunk) => Some(Arc::make_mut(chunk)),
            Slot::Empty => None,
            Slot::Cold(cold) => Some(&mut cold.shell),
        }
    }

    /// Heap bytes of what the chunk carries besides blocks, light and heightmaps: for storage
    /// and for its generation ([`ProtoChunk::stored_heap_bytes`],
    /// [`ProtoChunk::generation_heap_bytes`]; a packed chunk's unpacked copy shares them).
    pub(super) fn carried_heap_bytes(&self) -> (usize, usize) {
        let chunk = match self {
            Slot::Live(chunk) => &**chunk,
            Slot::Empty => return (0, 0),
            Slot::Cold(cold) => &cold.shell,
        };
        (chunk.stored_heap_bytes(), chunk.generation_heap_bytes())
    }

    /// Heap bytes of the chunk (packed: what it takes packed).
    pub(super) fn heap_bytes(&self) -> usize {
        match self {
            Slot::Live(chunk) => size_of::<ProtoChunk>() + chunk.chunk.heap_bytes(),
            Slot::Empty => 0,
            Slot::Cold(cold) => {
                size_of::<Cold>()
                    + cold.shell.chunk.heap_bytes()
                    + cold.packing.heap_bytes()
                    + cold
                        .thawed
                        .get()
                        .map_or(0, |c| size_of::<ProtoChunk>() + c.chunk.heap_bytes())
            }
        }
    }

    /// Unpacks a cold chunk in place.
    fn thaw(&mut self) {
        if !self.is_cold() {
            return;
        }
        let Slot::Cold(cold) = std::mem::take(self) else {
            unreachable!()
        };
        let Cold {
            mut shell,
            packing,
            thawed,
            log,
        } = *cold;
        log.push(shell.pos);
        let chunk = thawed.into_inner().unwrap_or_else(|| {
            shell.chunk.restore_cold(&packing);
            Arc::new(shell)
        });
        *self = Slot::Live(chunk);
    }

    /// A cold chunk that was read since it was packed becomes live (the copy the read made);
    /// returns whether it did.
    pub(super) fn settle(&mut self) -> bool {
        if let Slot::Cold(cold) = self
            && let Some(chunk) = cold.thawed.take()
        {
            *self = Slot::Live(chunk);
            return true;
        }
        false
    }

    /// Packs the live chunk with what its job made when nothing else holds it and it is still the
    /// one the job had; returns `false` if it is to be tried again later.
    pub(super) fn freeze(&mut self, packed: Packed, log: &ThawLog) -> bool {
        let Packed {
            chunk,
            sections,
            packing,
        } = packed;
        let Some(packing) = packing else {
            return true;
        };
        if !matches!(self, Slot::Live(live) if Arc::ptr_eq(live, &chunk)) {
            return false;
        }
        drop(chunk);
        let Slot::Live(live) = std::mem::take(self) else {
            unreachable!()
        };
        let mut shell = match Arc::try_unwrap(live) {
            Ok(shell) => shell,
            Err(live) => {
                // A job or a snapshot still holds it.
                *self = Slot::Live(live);
                return false;
            }
        };
        if let Some(sections) = sections {
            shell = *sections;
        }
        shell.chunk.strip_cold(&packing);
        *self = Slot::Cold(Box::new(Cold {
            shell,
            packing,
            thawed: OnceLock::new(),
            log: log.clone(),
        }));
        true
    }
}

impl From<Option<Arc<ProtoChunk>>> for Slot {
    fn from(chunk: Option<Arc<ProtoChunk>>) -> Self {
        chunk.map_or(Slot::Empty, Slot::Live)
    }
}
