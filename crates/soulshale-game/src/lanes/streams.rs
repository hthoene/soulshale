//! The thread-local streams of the game in a lane round: the randoms Vanilla creates fresh
//! (entity seeds, UUIDs, sound seeds, the orbs' random) live per thread, so the runners of a
//! round must use them in walk order like the level random.
//!
//! The world's thread hands its streams to the round ([`hand_in`]) and keeps markers in
//! their place; every runner thread does the same with its own ([`enter`]). The first use of
//! a marker in a unit takes the turn and the stream ([`soulshale_base::order::claim`]); every
//! unit gives back what it took ([`give_back`]). After the round the world's thread takes the
//! streams back ([`take_back`]) and every other runner thread gets its own back ([`leave`]).
//! Outside rounds none of this runs.
//!
//! The parity scenarios' shuffle seed is no stream but a setting: the runners copy it.

use std::cell::RefCell;
use std::thread::LocalKey;

use soulshale_base::order::{Runner, Sequencer, Stream};
use soulshale_base::random::LegacyRandom;

use crate::mob::EntitySeeds;

/// The thread-local randoms that are streams of a round, with their stream.
const RANDOMS: [(Stream, &LocalKey<RefCell<LegacyRandom>>); 3] = [
    (Stream::EntityRandom, &crate::experience_orb::ORB_RANDOM),
    (Stream::Uuids, &crate::block::tnt::UUID_RANDOM),
    (Stream::SoundSource, &crate::survival::SOUND_SOURCE),
];

/// A runner thread's own streams while it runs a round ([`enter`], [`leave`]).
#[derive(Debug)]
pub struct ThreadStreams {
    randoms: [LegacyRandom; RANDOMS.len()],
    seeds: Option<EntitySeeds>,
    shuffle: Option<i64>,
}

/// The world thread's setting the runners copy.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    shuffle: Option<i64>,
}

/// On the world's thread before the runners start: hands its streams to the round and keeps
/// markers in their place. Returns what the runner threads copy.
pub fn hand_in(sequencer: &Sequencer) -> Settings {
    // First the seeds: their first use on a thread draws from the thread's own sound source.
    if let Some(seeds) = crate::mob::seeds::ENTITY_SEEDS.take() {
        sequencer.put(Stream::EntitySeeds, seeds);
    }
    for (stream, key) in RANDOMS {
        let state = key.replace(LegacyRandom::marked(stream));
        sequencer.put(stream, state);
    }
    Settings {
        shuffle: crate::mob::seeds::SHUFFLE_SEED.get(),
    }
}

/// On the world's thread after the round: takes the streams back.
pub fn take_back(sequencer: &Sequencer) {
    for (stream, key) in RANDOMS {
        if let Some(state) = sequencer.take::<LegacyRandom>(stream) {
            key.replace(state);
        }
    }
    let seeds = sequencer.take::<EntitySeeds>(Stream::EntitySeeds);
    crate::mob::seeds::ENTITY_SEEDS.set(seeds);
}

/// On a runner thread other than the world's, before its first unit: puts markers in place
/// of the thread's own streams and copies the world thread's settings.
pub fn enter(settings: Settings) -> ThreadStreams {
    // First the seeds: their first use on a thread draws from the thread's own sound source.
    let seeds = crate::mob::seeds::ENTITY_SEEDS.take();
    let randoms = RANDOMS.map(|(stream, key)| key.replace(LegacyRandom::marked(stream)));
    ThreadStreams {
        randoms,
        seeds,
        shuffle: crate::mob::seeds::SHUFFLE_SEED.replace(settings.shuffle),
    }
}

/// On a runner thread after its last unit: its own streams come back.
pub fn leave(own: ThreadStreams) {
    let ThreadStreams {
        randoms,
        seeds,
        shuffle,
    } = own;
    for ((_, key), state) in RANDOMS.into_iter().zip(randoms) {
        key.replace(state);
    }
    crate::mob::seeds::ENTITY_SEEDS.set(seeds);
    crate::mob::seeds::SHUFFLE_SEED.set(shuffle);
}

/// After every unit on every runner: gives back the streams the unit took.
pub fn give_back(runner: &Runner) {
    for (stream, key) in RANDOMS {
        key.with_borrow_mut(|random| runner.give_back(stream, random));
    }
    if let Some(seeds) = crate::mob::seeds::ENTITY_SEEDS.take() {
        runner.give_back_state(Stream::EntitySeeds, seeds);
    }
}
