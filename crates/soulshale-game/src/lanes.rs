//! Lane rounds of the entity phase: the world's entities tick in several lanes at once, each
//! unit (a root of the serial walk with its passengers) on the lane that holds its
//! surroundings, and the result is the serial walk's to the bit (see
//! `soulshale_base::order` for the walk order and `soulshale_world::entity` for the store).
//!
//! - [`streams`]: the thread-local randoms and seeds, handed between the runners in walk
//!   order.

pub mod streams;
