//! The events of a world's tick for the players near them. In a crowd each one goes to hundreds
//! of players: the events are collected, then each player gets all of its own at once, in their
//! order, instead of each event visiting every connection.

use super::{Arc, Entities, LevelParticles, SharedPacket, live_within, particles_reach};
use soulshale_game::player::PacketSink;
use soulshale_protocol::frame::small_frame;
use soulshale_world::entity::EntityId;

/// Packets below this size are queued together.
const SMALL: usize = 256;
/// Most packets queued at once.
const TOGETHER: u32 = 64;
/// Events collected at most before they are sent.
const EVENTS: usize = 1024;

/// Whom an event reaches.
enum Reach<'a> {
    /// The players within the range but one.
    Within((f64, f64, f64), f64, Option<EntityId>),
    /// Those who see the particles: their place and whether they reach far.
    Particles(&'a LevelParticles),
}

struct Event<'a> {
    reach: Reach<'a>,
    packet: Arc<SharedPacket>,
    /// Its frame in [`Gathered::frames`], empty for a packet that is not small.
    frame: (usize, usize),
}

/// Events that wait to be sent.
#[derive(Default)]
pub(super) struct Gathered<'a> {
    events: Vec<Event<'a>>,
    frames: Vec<u8>,
    /// The compression threshold of the frames: that of the first player.
    threshold: Option<usize>,
}

impl<'a> Gathered<'a> {
    /// `PlayerList.broadcast(except, x, y, z, range, dimension, packet)`.
    pub(super) fn within(
        &mut self,
        entities: &Entities,
        at: (f64, f64, f64),
        range: f64,
        except: Option<EntityId>,
        packet: &Arc<SharedPacket>,
    ) {
        self.add(entities, Reach::Within(at, range, except), packet);
    }

    /// `ServerLevel.sendParticles`: to the players whose block centre is closer than 32 blocks
    /// (512 when the packet overrides the client's limiter).
    pub(super) fn particles(&mut self, entities: &Entities, particles: &'a LevelParticles) {
        let packet = SharedPacket::of(particles);
        self.add(entities, Reach::Particles(particles), &packet);
    }

    fn add(&mut self, entities: &Entities, reach: Reach<'a>, packet: &Arc<SharedPacket>) {
        if self.events.is_empty() {
            let Some((_, first)) = entities.all_players().next() else {
                return;
            };
            self.threshold = first.connection.sink.frame_threshold();
        }
        let start = self.frames.len();
        if packet.len() < SMALL && self.threshold.is_none_or(|t| packet.len() < t) {
            small_frame(packet.body(), self.threshold.is_some(), &mut self.frames);
        }
        self.events.push(Event {
            reach,
            packet: Arc::clone(packet),
            frame: (start, self.frames.len()),
        });
        if self.events.len() >= EVENTS {
            self.send(entities);
        }
    }

    /// Sends what was collected; before anything else goes to the players.
    pub(super) fn send(&mut self, entities: &Entities) {
        if self.events.is_empty() {
            return;
        }
        let mut own = Own::default();
        for (id, player) in entities.all_players() {
            let Some(pos) = entities.store.get(id).map(|e| e.pos()) else {
                continue;
            };
            let sink = &*player.connection.sink;
            for (index, event) in self.events.iter().enumerate() {
                let reached = match &event.reach {
                    Reach::Within(at, range, except) => {
                        Some(id) != *except && live_within(pos, *at, *range)
                    }
                    Reach::Particles(particles) => particles_reach(pos, particles),
                };
                if !reached {
                    continue;
                }
                let (start, end) = event.frame;
                if start == end {
                    own.send(self, sink);
                    sink.send_shared(&event.packet);
                    continue;
                }
                own.frames
                    .extend_from_slice(self.frames.get(start..end).unwrap_or_default());
                own.events.push(index);
                own.packets = own.packets.saturating_add(1);
                if own.packets >= TOGETHER {
                    own.send(self, sink);
                }
            }
            own.send(self, sink);
        }
        self.events.clear();
        self.frames.clear();
    }
}

/// The small packets one player gets next.
#[derive(Default)]
struct Own {
    frames: Vec<u8>,
    packets: u32,
    events: Vec<usize>,
}

impl Own {
    fn send(&mut self, gathered: &Gathered<'_>, sink: &dyn PacketSink) {
        if self.packets == 0 {
            return;
        }
        if !sink.send_small_frames(&self.frames, self.packets, gathered.threshold) {
            let events = self.events.iter();
            for event in events.filter_map(|&i| gathered.events.get(i)) {
                sink.send_shared(&event.packet);
            }
        }
        self.frames.clear();
        self.events.clear();
        self.packets = 0;
    }
}
