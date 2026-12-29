//! Vanilla world generation as a library: noise, density functions, biomes, surface rules, carvers, features and structures.
//!
//! The crate generates terrain bit-exactly like Vanilla 26.3 for the same seed. It knows nothing
//! about worlds or threads: the chunk scheduler and the parity tests run the [`Stage`]s of a
//! [`TerrainGenerator`] on batches of chunks.
//!
//! Vanilla 26.3 evaluates density functions in `float` over whole volumes; the port keeps Java's
//! operation order and `float`/`double` conversions everywhere.

pub mod anchor;
pub mod aquifer;
mod behaviour;
pub mod biome;
pub mod blending;
pub mod blocks;
pub mod carver;
pub mod density;
/// The kernels `build.rs` generated for the Vanilla programs ([`density::kernel`], #291 S7).
pub mod density_kernels {
    include!(concat!(env!("OUT_DIR"), "/density_kernels.rs"));
}
mod error;
pub mod feature;
pub mod generator;
pub mod interval;
pub mod material;
pub mod mth;
pub mod noise;
pub mod noise_columns;
pub mod parts;
pub mod place;
pub mod proto;
pub mod random;
pub mod random_state;
pub mod settings;
pub mod slot;
mod spawn_finder;
pub mod structure;
pub mod template;
pub mod volume;

pub use error::{EntryError, Error};
pub use generator::{
    DENSE_CHUNKS, DimensionSpec, FlatSettings, NeighbourBiomes, Stage, TerrainGenerator,
    TerrainJob, TerrainMemo, TerrainStep, TerrainSteps, memo_key,
};
pub use proto::ProtoChunk;
pub use random_state::RandomState;
pub use slot::{SharedTerrain, VanillaChunkGenerator};
pub use structure::{NeighbourStarts, ReferencedStarts};

#[cfg(test)]
mod field_tests;

#[cfg(test)]
extern crate self as soulshale_worldgen;

#[cfg(test)]
#[path = "../tests/common/mod.rs"]
pub(crate) mod test_support;
