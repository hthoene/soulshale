//! Chat, commands and tab completion between the ticks, as in Vanilla (`tryHandleChat` runs them
//! with `server.execute`): a round is the start of the next tick's input, run earlier. The
//! packets stay in the players' queues; the network only tells whose queue holds one. What a round
//! has no time for, or may not take, the next tick finds there.

use std::sync::{Arc, Mutex, PoisonError};

use soulshale_platform::thread::mailbox::Sender;
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_protocol::InboundReceiver;

use super::{Server, ServerMsg, lent::LentWorlds};
use crate::player_list::Uuid;
use crate::watchdog::ServerPhase;
use crate::world::WorldId;

/// Least time from one round to the next, in nanoseconds: at most ten rounds per tick, however
/// many players type.
const GAP: u64 = 5_000_000;
/// No round starts this close to the next tick, in nanoseconds.
const MARGIN: u64 = 2_000_000;

/// The players whose chat or commands wait, and when the next round is due.
pub(super) struct InputRounds {
    /// Written by the network's threads. While it is not empty, one wake-up is on its way or
    /// noted in `due`, or the next tick takes the input.
    waiting: Arc<Mutex<Vec<u128>>>,
    wake: Arc<dyn Fn(u128) + Send + Sync>,
    /// Until when rounds may start; 0 outside the free time before a tick.
    until: u64,
    /// When the last round began.
    last: u64,
    due: Option<u64>,
}

impl InputRounds {
    pub(super) fn new(server: Sender<ServerMsg>) -> Self {
        let waiting = Arc::<Mutex<Vec<u128>>>::default();
        let players = Arc::clone(&waiting);
        InputRounds {
            waiting,
            wake: Arc::new(move |player| {
                let mut waiting = players.lock().unwrap_or_else(PoisonError::into_inner);
                waiting.push(player);
                if waiting.len() == 1 {
                    drop(waiting);
                    let _ = server.send(ServerMsg::Input);
                }
            }),
            until: 0,
            last: 0,
            due: None,
        }
    }

    /// Hears of the packets of `player` that are answered between the ticks.
    pub(super) fn listen(&self, player: u128, inbound: &InboundReceiver) {
        inbound.wake(player, Arc::clone(&self.wake));
    }

    /// The network woke the server.
    pub(super) fn woken(&mut self, now: u64) {
        self.due
            .get_or_insert(now.max(self.last.saturating_add(GAP)));
    }

    /// The wait for the tick at `next_tick` begins: input may have come during the last one.
    pub(super) fn open(&mut self, now: u64, next_tick: u64) {
        self.until = next_tick.saturating_sub(MARGIN);
        let waiting = self.waiting.lock();
        if !waiting.unwrap_or_else(PoisonError::into_inner).is_empty() {
            self.woken(now);
        }
    }

    /// A tick begins: it takes all input itself.
    pub(super) fn close(&mut self) {
        self.until = 0;
        self.due = None;
        self.take();
    }

    /// When the next round runs, if one is due before the next tick.
    pub(super) fn next(&self) -> Option<u64> {
        self.due.filter(|&due| due < self.until)
    }

    fn take(&self) -> Vec<u128> {
        let waiting = self.waiting.lock();
        std::mem::take(&mut *waiting.unwrap_or_else(PoisonError::into_inner))
    }
}

impl Server {
    /// Runs the round that is due at `now`, if there is one. Input that plugins listen to gets
    /// every world, as in the joint input phase of a tick; the rest runs on the owners of its
    /// worlds.
    pub(super) fn run_input_round(&mut self, now: u64) -> bool {
        if (self.input_rounds.next()).is_none_or(|due| due > now) || now >= self.input_rounds.until
        {
            return false;
        }
        self.input_rounds.due = None;
        self.input_rounds.last = now;
        let players = self.input_rounds.take();
        if !self.takes_input_between_ticks() {
            return true;
        }
        let heard = crate::world::heard_between_ticks(&self.global);
        let mut joint = false;
        let mut worlds: Vec<(WorldId, Vec<u128>)> = Vec::new();
        for &uuid in &players {
            let found = self.global.roster.players.with(Uuid(uuid), |entry| {
                joint |= entry.inbound.any(|packet| {
                    use soulshale_game::player::input_class::between_ticks_class;
                    between_ticks_class(packet) & heard != 0
                });
                entry.world
            });
            let Some(world) = found else { continue };
            match worlds.iter_mut().find(|(id, _)| *id == world) {
                Some((_, players)) => players.push(uuid),
                None => worlds.push((world, vec![uuid])),
            }
        }
        // The watchdog looks at a command that hangs here, as in a tick.
        self.heartbeat.enter(&self.global.ticking.clock);
        self.heartbeat.phase(ServerPhase::Commands);
        if joint {
            self.joint_input_round(&players);
        } else {
            for (world, players) in worlds {
                let global = Arc::clone(&self.global);
                let round = move |world: &mut crate::world::ServerWorld| {
                    world.input_round(&global, &players, heard);
                };
                self.run_in_world(world, Box::new(round));
            }
        }
        self.heartbeat.leave();
        true
    }

    /// Whether players may act between the ticks now: not while the plugins are off or the
    /// server stops, and not in a session recording, whose ticks have one input each.
    fn takes_input_between_ticks(&self) -> bool {
        let paused = &self.global.plugin.paused;
        self.running
            && self.crashed.is_empty()
            && self.plugin_reload.is_none()
            && !paused.load(std::sync::atomic::Ordering::Relaxed)
            && !self.global.diagnostics.session.is_on()
    }

    /// The round of `players` with every world lent ([`LentWorlds::input`]).
    fn joint_input_round(&mut self, players: &[u128]) {
        let (clock, until) = (self.global.ticking.clock, self.input_rounds.until);
        let global = Arc::clone(&self.global);
        let slots = self.new_outboxes().len();
        let mut worlds = LentWorlds::new(self);
        worlds.lend();
        for index in 0..slots {
            worlds.visit_world(index, |w| w.begin_round(&global));
        }
        for &uuid in players {
            if clock.now() >= until {
                break;
            }
            // Between two worlds: the tick takes its input once it has arrived.
            let Some(index) = worlds.world_holding(uuid) else {
                continue;
            };
            worlds.visit_world(index, |w| w.player_round(&global, uuid, 0, true));
            worlds.run_joint(index);
        }
        // The commands of a layer whose handlers may not use every world.
        global.plugin.plugins.run_between_ticks(&mut worlds);
        for index in 0..slots {
            worlds.visit_world(index, |w| w.end_round(&global));
        }
        global.roster.players.flush_answers();
    }
}
