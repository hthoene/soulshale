//! A stop that a plugin's `disable` holds up ([`HeldUp`]): the server's thread is inside the
//! plugin, so another one saves the worlds and, in the end, ends the process.
//!
//! It takes every world for itself first ([`soulshale_handover::Slot::call`]): the ones the
//! server's thread has, which are open while the plugin runs its own code, and the ones on their
//! own threads. So the save is one point in time, as an autosave is, and an item that moves
//! between two worlds is in it once. After the last save it keeps them: nothing the plugin still
//! does changes a world.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};

use soulshale_handover::Refused;
use soulshale_platform::time::Duration;
use soulshale_plugin_host::{HeldUp, StopLimits};
use soulshale_storage::player_data::PlayerDataStore;
use soulshale_world::chunks::SaveFence;

use super::super::{Server, save::tell_unsaved};
use super::{tell_end, write_the_rest};
use crate::frame::Frame;
use crate::global::Global;
use crate::world::WorldId;

/// When a stop saves and ends without a plugin.
#[cfg(not(test))]
pub(super) const LIMITS: StopLimits = StopLimits {
    tell: Duration::from_secs(10),
    save: Duration::from_secs(30),
    end: Duration::from_mins(2),
};
#[cfg(test)]
pub(super) const LIMITS: StopLimits = StopLimits {
    tell: Duration::from_millis(200),
    save: Duration::from_millis(500),
    end: Duration::from_secs(3),
};

/// How long the save waits for the worlds: the plugin may be in a call into the server that has
/// them and does not return.
const WORLDS_WAIT: Duration = Duration::from_secs(10);

/// What the thread that saves tells.
enum Step {
    /// It waits for a world.
    Waits,
    /// It has that world.
    Holds,
    /// The save ended: whether everything is in it.
    Saved(bool),
}

/// What a save needs of the server, whose thread is stuck.
#[derive(Clone)]
struct Saver {
    global: Arc<Global>,
    frame: Arc<Frame>,
    players: PlayerDataStore,
    fence: Arc<SaveFence>,
    /// After a crash no world is saved.
    crashed: bool,
}

/// What `server` does while a plugin holds up its stop.
pub(super) fn held_up(server: &Server) -> impl FnMut(HeldUp) + Send + use<> {
    let saver = Saver {
        global: Arc::clone(&server.global),
        frame: Arc::clone(&server.frame),
        players: server.player_store.clone(),
        fence: Arc::clone(&server.factory.save_fence),
        crashed: !server.crashed.is_empty(),
    };
    move |stage| match stage {
        HeldUp::Save if saver.crashed => {}
        HeldUp::Save => {
            if saver.save(false) {
                log::info!("Players and worlds are saved as they are now");
            } else {
                log::warn!("Not everything could be saved now");
            }
        }
        HeldUp::End => saver.end(),
    }
}

impl Saver {
    /// The end of the stop without the server's thread.
    fn end(&self) {
        let message = crate::operator::restart::kick_message(&self.frame).unwrap_or_else(|| {
            soulshale_protocol::text::Component::translatable(
                "multiplayer.disconnect.server_shutdown",
                vec![],
            )
        });
        for player in self.global.roster.players.snapshot() {
            player.sink.kick(message.clone());
        }
        let saved = !self.crashed && self.save(true);
        tell_end(&self.global, saved, &[]);
        let restart = &self.frame.operator.restart;
        let code = restart.exit_code();
        restart.end(if saved { code } else { code.max(1) });
    }

    /// Saves every world and player on a thread of its own; whether everything is saved. `last`:
    /// for good, and that thread keeps the worlds.
    fn save(&self, last: bool) -> bool {
        let (tell, told) = mpsc::channel();
        let late = Arc::new(AtomicBool::new(false));
        let (saver, given_up) = (self.clone(), Arc::clone(&late));
        let thread = soulshale_platform::thread::named("Stop save".to_owned()).spawn(move || {
            let ids: Vec<WorldId> = saver.global.world.dimensions.worlds().collect();
            saver.save_from(&ids, true, last, &given_up, &tell);
        });
        if let Err(e) = thread {
            log::error!("Cannot start the thread that saves: {e}");
            return false;
        }
        loop {
            let step = match told.recv() {
                Ok(Step::Waits) => told.recv_timeout(WORLDS_WAIT),
                step => step.map_err(Into::into),
            };
            match step {
                Ok(Step::Waits | Step::Holds) => {}
                Ok(Step::Saved(saved)) => return saved,
                Err(_) => break,
            }
        }
        late.store(true, Ordering::Relaxed);
        log::error!(
            "A call of the plugin into the server that does not return uses a world: all of them \
             keep their last save"
        );
        false
    }

    /// Takes the worlds `ids`, one inside the other, and saves each; then the rest, with all of
    /// them held. `complete`: the ones around are saved.
    fn save_from(
        &self,
        ids: &[WorldId],
        complete: bool,
        last: bool,
        given_up: &AtomicBool,
        tell: &Sender<Step>,
    ) {
        let Some((&id, rest)) = ids.split_first() else {
            let saved = self.save_rest(complete, last);
            let _ = tell.send(Step::Saved(saved));
            if last {
                // Until the process ends.
                loop {
                    soulshale_platform::thread::sleep(Duration::from_mins(1));
                }
            }
            return;
        };
        let Some(slot) = crate::plugins::world_slot(&self.global, id) else {
            return self.save_from(rest, false, last, given_up, tell);
        };
        // Once: each refused try would start the wait anew.
        let _ = tell.send(Step::Waits);
        loop {
            let taken = slot.handover.call(true, |world, _| {
                if given_up.load(Ordering::Relaxed) {
                    return;
                }
                let _ = tell.send(Step::Holds);
                let complete = world.save_held(last) && complete;
                self.save_from(rest, complete, last, given_up, tell);
            });
            match taken {
                // The plugin's code kept the world from this thread for long.
                Err(Refused::Kept) if !given_up.load(Ordering::Relaxed) => {}
                Err(Refused::Closed) => {
                    return self.save_from(rest, complete, last, given_up, tell);
                }
                Ok(()) | Err(_) => return,
            }
        }
    }

    /// What is saved once per server, after the worlds.
    fn save_rest(&self, complete: bool, last: bool) -> bool {
        let level = &self.global.world.level;
        self.global.systems.game.save(level);
        level.save();
        let writer = level.writer();
        writer.flush();
        tell_unsaved(&self.global, &self.fence);
        if last {
            let saved = write_the_rest(&self.global, &self.players, complete);
            self.players.close();
            return saved;
        }
        let published = match writer.journal() {
            Some(journal) => complete && !journal.in_transit() && writer.publish_now(),
            None => complete,
        };
        published && writer.health().unwritten() == 0
    }
}

impl Server {
    /// What ends the process, with its exit code, when the server's thread cannot return from
    /// [`Server::run`]: a plugin's `disable` never does. Called on another thread, once the
    /// worlds are saved. Default: the process exits.
    pub fn end_with(&self, end: impl FnOnce(u8) + Send + 'static) {
        self.frame.operator.restart.set_end(Box::new(end));
    }
}
