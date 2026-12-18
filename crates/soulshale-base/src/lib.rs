//! Shared foundations: Java-exact maths, RNGs, positions, AABB, slot map, bitsets, per-tick arena and the hashing policy.
//!
//! Everything here is plain data and pure functions. Nothing knows about worlds, the network or
//! the server.

pub mod aabb;
pub mod arena;
pub mod bitset;
pub mod date;
pub mod fpenv;
pub mod hash;
pub mod java_int_map;
pub mod java_long_set;
pub mod jcast;
pub mod jmath;
pub mod math;
mod mth_tables;
#[cfg(feature = "peak-alloc")]
pub mod peak_alloc;
pub mod pos;
pub mod prefetch;
pub mod random;
pub mod scratch;
pub mod slot_map;
pub mod vec3;

pub use aabb::Aabb;
pub use arena::TickArena;
pub use bitset::BitSet;
pub use pos::{BlockPos, ChunkPos, Direction, SectionPos, block_pos_of};
pub use random::{
    LegacyPositionalFactory, LegacyRandom, PositionalRandomFactory, RandomSource,
    XoroshiroPositionalFactory, XoroshiroRandom,
};
pub use slot_map::{RawKey, SlotKey, SlotMap};
pub use vec3::Vec3;
pub mod session;

/// Probe only: notes for the tick log line of the current tick.
pub mod probe {
    use std::fmt::Write;
    use std::sync::Mutex;
    use std::time::Instant;
    static NOTE: Mutex<String> = Mutex::new(String::new());
    /// Appends `key=micros since start`.
    pub fn lap(key: &str, start: Instant) {
        let mut n = NOTE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = write!(n, " {key}={}", start.elapsed().as_micros());
    }
    /// Appends `key=value`.
    pub fn val(key: &str, v: usize) {
        let mut n = NOTE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = write!(n, " {key}={v}");
    }
    /// Takes the notes.
    pub fn take() -> String {
        std::mem::take(&mut *NOTE.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }
}
