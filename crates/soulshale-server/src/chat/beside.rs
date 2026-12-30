//! Chat messages whose plugin handlers run beside the ticks.
//!
//! While every plugin that listens to chat allows it
//! ([`BESIDE_TICKS`](soulshale_abi::events::subscribe_flag::BESIDE_TICKS)), a message goes from
//! the player's world into the player's chain, and a chat thread runs its event and sends it. A
//! handler that waits holds up only the chain it is in: one player's messages stay in order,
//! different players have none among each other.
//!
//! A chain exists while something of its player waits or runs. Everything of that player whose
//! order the clients check goes behind it then: the messages of its commands (`/msg`, `/say`) and
//! a new chat session, as in Vanilla's `FutureChain`. Without a chain nothing here is used.
//!
//! A chat thread holds no world and no lock around a handler, so nothing of the server waits for
//! it, but for a plugin's `disable` ([`soulshale_plugin_host::beside`]) and the stop
//! (`Server::end_chat`). Both lend their worlds and give up after a while. A message that finds
//! a handler that needs the server goes back to it: the chain rests until the next joint input
//! phase, which runs all of it ([`ChatChains::next_for_server`]).

use std::collections::{HashMap, VecDeque};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};

use soulshale_abi::events::kick_cause;
use soulshale_game::player::{ChatMessage, PacketSink};
use soulshale_platform::time::Duration;
use soulshale_protocol::text::Component;

use crate::global::Global;
use crate::plugins::asked_kicks::AskedKick;

/// What of one player may wait. A player over it is kicked as one that spams: operators and
/// servers without a spam limit have no other bound.
const WAITING: usize = 100;

/// The most chat threads: as many players' slow messages run at once.
const THREADS: usize = 64;

/// How long a chat thread without work stays.
const IDLE: Duration = Duration::from_mins(1);

/// One thing of a player that waits for its turn.
pub(crate) enum Link {
    /// A message of the player.
    Chat(Said),
    /// Sends something that has to come behind the player's messages.
    Send(Box<dyn FnOnce(&Global) + Send>),
    /// The player spammed with the message before.
    Kick(AskedKick),
}

/// A chat message on its way to the plugins.
pub(crate) struct Said {
    pub(crate) name: String,
    pub(crate) message: ChatMessage,
    /// The connection it came from: the message of one that is gone is no longer the player's
    /// for the clients.
    pub(crate) sink: Arc<dyn PacketSink>,
}

/// Where a chain is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// In [`State::ready`].
    Ready,
    /// A chat thread runs its first link.
    Runs,
    /// Its first link needs the server.
    ForServer,
}

struct Chain {
    /// Tells it from an earlier chain of its player.
    number: u64,
    waiting: VecDeque<Link>,
    stage: Stage,
    /// A kick waits: what the player says after it is dropped.
    kick: bool,
}

#[derive(Default)]
struct State {
    /// By player.
    chains: HashMap<u128, Chain>,
    /// The chains a thread may take, the oldest first. One that ended meanwhile may still be here.
    ready: VecDeque<u128>,
    threads: usize,
    /// How many chains there were.
    chains_made: u64,
    /// Messages that still run though their player left ([`ChatChains::close`]).
    left: usize,
    /// Threads that wait for work.
    idle: usize,
    /// How many threads were started, for their names.
    started: usize,
    stopped: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    work: Condvar,
    /// How many chains and messages without one ([`State::left`]) there are, to ask without the
    /// lock.
    chains: AtomicUsize,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn count(&self, state: &State) {
        let all = state.chains.len() + state.left;
        self.chains.store(all, Ordering::Release);
    }
}

/// The chat chains of the players. Owner: the player handling, which fills them; the chat threads
/// run them.
#[derive(Default)]
pub(crate) struct ChatChains(Arc<Shared>);

impl std::fmt::Debug for ChatChains {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatChains")
            .field("chains", &self.0.chains.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl Drop for ChatChains {
    fn drop(&mut self) {
        self.end();
    }
}

impl ChatChains {
    /// Whether something of `player` waits or runs. One atomic load while there are no chains.
    pub(crate) fn has(&self, player: u128) -> bool {
        self.0.chains.load(Ordering::Acquire) != 0 && self.0.lock().chains.contains_key(&player)
    }

    /// Takes a message of `player`; `spam`: the reason of the kick that comes after it. `false`,
    /// and the message is dropped, when too much of the player waits.
    pub(crate) fn say(
        &self,
        global: &Global,
        player: u128,
        said: Said,
        spam: Option<Component>,
    ) -> bool {
        let kick = spam.map(|reason| AskedKick {
            player,
            sink: Arc::clone(&said.sink),
            reason,
            cause: kick_cause::SPAM,
            certain: false,
        });
        let mut state = self.0.lock();
        if (state.chains.get(&player)).is_some_and(|chain| chain.kick) {
            return true;
        }
        let taken = self.push(global, &mut state, player, Link::Chat(said));
        if let Some(kick) = kick.filter(|_| taken) {
            // Not one more message, so not under the limit.
            if let Some(chain) = state.chains.get_mut(&player) {
                chain.kick = true;
                chain.waiting.push_back(Link::Kick(kick));
            }
        }
        taken
    }

    /// Runs `send` behind what of `player` waits; at once when nothing does.
    pub(crate) fn in_turn(
        &self,
        global: &Global,
        player: u128,
        send: impl FnOnce(&Global) + Send + 'static,
    ) {
        if self.has(player) {
            let mut state = self.0.lock();
            if state.chains.contains_key(&player) {
                if !self.push(global, &mut state, player, Link::Send(Box::new(send))) {
                    log::warn!(
                        "A chat message of a player was dropped: {WAITING} messages of it wait for \
                         a plugin already"
                    );
                }
                return;
            }
        }
        send(global);
    }

    /// Adds a link; `false`, and it is dropped, when too many wait.
    fn push(&self, global: &Global, state: &mut State, player: u128, link: Link) -> bool {
        if state.stopped {
            return true;
        }
        if let Some(chain) = state.chains.get_mut(&player) {
            let room = chain.waiting.len() < WAITING;
            if room {
                chain.waiting.push_back(link);
            }
            return room;
        }
        state.chains_made += 1;
        let chain = Chain {
            number: state.chains_made,
            waiting: VecDeque::from([link]),
            stage: Stage::Ready,
            kick: false,
        };
        state.chains.insert(player, chain);
        self.0.count(state);
        state.ready.push_back(player);
        if state.ready.len() > state.idle && state.threads < THREADS {
            self.start_thread(global, state);
        }
        if state.threads == 0 {
            // No thread to be had: the server runs it.
            state.ready.clear();
            for chain in state.chains.values_mut() {
                chain.stage = Stage::ForServer;
            }
            crate::world::wait_for_joint_input(global);
        } else {
            self.0.work.notify_one();
        }
        true
    }

    fn start_thread(&self, global: &Global, state: &mut State) {
        let (shared, global) = (Arc::clone(&self.0), Weak::clone(&global.this));
        let name = format!("soulshale-chat-{}", state.started);
        let spawned = soulshale_platform::thread::named(name).spawn(move || run(&shared, &global));
        match spawned {
            Ok(_) => {
                state.started += 1;
                state.threads += 1;
            }
            Err(e) => log::error!("Couldn't start a chat thread: {e}"),
        }
    }

    /// The player leaves: what waits is dropped, what runs is still sent, as on Paper. When the
    /// player comes back, its messages do not wait for that one.
    pub(crate) fn close(&self, player: u128) {
        if !self.has(player) {
            return;
        }
        let mut state = self.0.lock();
        let Some(dropped) = state.chains.remove(&player) else {
            return;
        };
        if dropped.stage == Stage::Runs {
            state.left += 1;
        }
        self.0.count(&state);
        drop(state);
        drop(dropped);
    }

    /// Whether the player is still the one whose chain `number` was.
    fn is_open(&self, player: u128, number: u64) -> bool {
        let state = self.0.lock();
        (state.chains.get(&player)).is_some_and(|chain| chain.number == number)
    }

    /// The players whose chains wait for the server.
    pub(crate) fn for_server(&self) -> Vec<u128> {
        if self.0.chains.load(Ordering::Acquire) == 0 {
            return Vec::new();
        }
        let state = self.0.lock();
        let waiting = (state.chains.iter()).filter(|(_, c)| c.stage == Stage::ForServer);
        waiting.map(|(player, _)| *player).collect()
    }

    /// The next link of a chain of [`Self::for_server`]; `None` ends the chain.
    pub(crate) fn next_for_server(&self, player: u128) -> Option<Link> {
        let mut state = self.0.lock();
        let chain = state.chains.get_mut(&player)?;
        if chain.stage != Stage::ForServer {
            return None;
        }
        let next = chain.waiting.pop_front();
        if next.is_none() {
            state.chains.remove(&player);
            self.0.count(&state);
        }
        next
    }

    /// Whether no message runs or waits.
    pub(crate) fn is_over(&self) -> bool {
        self.0.chains.load(Ordering::Acquire) == 0
    }

    /// The server stops: nothing new is taken, and what waits is dropped.
    pub(crate) fn end(&self) {
        let mut state = self.0.lock();
        state.stopped = true;
        state.ready.clear();
        let mut dropped = Vec::new();
        state.chains.retain(|_, chain| {
            dropped.push(std::mem::take(&mut chain.waiting));
            chain.stage == Stage::Runs
        });
        self.0.count(&state);
        drop(state);
        self.0.work.notify_all();
    }
}

/// A chat thread.
fn run(shared: &Shared, global: &Weak<Global>) {
    let mut state = shared.lock();
    loop {
        let Some(player) = state.ready.pop_front() else {
            if state.stopped {
                break;
            }
            state.idle += 1;
            let (now, waited) =
                (shared.work.wait_timeout(state, IDLE)).unwrap_or_else(PoisonError::into_inner);
            state = now;
            state.idle -= 1;
            if waited.timed_out() && state.ready.is_empty() {
                break;
            }
            continue;
        };
        let chain = state.chains.get_mut(&player);
        let Some(chain) = chain.filter(|chain| chain.stage == Stage::Ready) else {
            continue;
        };
        let Some(link) = chain.waiting.pop_front() else {
            continue;
        };
        chain.stage = Stage::Runs;
        let (kick, number) = (matches!(link, Link::Kick(_)), chain.number);
        drop(state);
        // Kept until the lock is free again: the last one to drop it ends the chains.
        let server = global.upgrade();
        let back = server.as_ref().and_then(|global| {
            // A panic of ours costs the message, not the thread.
            let run = || run_link(global, (player, number), link);
            panic::catch_unwind(AssertUnwindSafe(run)).ok()?
        });
        state = shared.lock();
        let stopped = state.stopped;
        let chain = state.chains.get_mut(&player);
        let Some(chain) = chain.filter(|chain| chain.number == number) else {
            state.left -= 1;
            shared.count(&state);
            drop(state);
            drop(server);
            state = shared.lock();
            continue;
        };
        if kick {
            chain.kick = false;
        }
        match back.filter(|_| !stopped) {
            Some(link) => {
                chain.waiting.push_front(link);
                chain.stage = Stage::ForServer;
                if let Some(global) = &server {
                    crate::world::wait_for_joint_input(global);
                }
            }
            None if chain.waiting.is_empty() => {
                state.chains.remove(&player);
                shared.count(&state);
            }
            None => {
                chain.stage = Stage::Ready;
                state.ready.push_back(player);
            }
        }
        drop(state);
        drop(server);
        state = shared.lock();
    }
    state.threads -= 1;
}

/// Runs a link on a chat thread; the message again when one of its handlers needs the server.
fn run_link(global: &Global, (player, number): (u128, u64), link: Link) -> Option<Link> {
    match link {
        Link::Chat(said) => {
            let open = || global.chats.is_open(player, number);
            super::deliver_beside(global, player, said, open).map(Link::Chat)
        }
        Link::Send(send) => {
            send(global);
            None
        }
        Link::Kick(kick) => {
            crate::players::kick_asking(global, kick);
            None
        }
    }
}
