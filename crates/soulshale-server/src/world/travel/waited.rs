//! The commands that wait for other worlds, ended inside a world's tick with the others at hand
//! (`docs/architecture/travel.md`): the data pack functions, and with sequential dimensions the
//! players' commands and the command blocks. Everywhere else the server's thread ends them
//! ([`crate::server`]).

use super::step::{Pair, step};
use crate::global::Global;
use crate::plugins::holding;
use crate::world::idle::IdleWorlds;
use crate::world::{ServerWorld, TickContext};

impl ServerWorld {
    /// Ends the executions that wait, and those that wait behind them, before the tick goes on, as
    /// in Vanilla. Nothing where the other worlds are not at hand.
    pub(in crate::world) fn end_waiting_commands(&mut self, ctx: &TickContext<'_>) {
        let (global, Some(others)) = (ctx.global, ctx.others) else {
            return;
        };
        let held = &global.held_commands;
        while held.turns().waiting() {
            let Some((world, command)) = held.take_first() else {
                if self.send_held(global, others) {
                    continue;
                }
                return;
            };
            if world == self.id {
                command(self);
                self.apply_waiting_writes(global);
                continue;
            }
            let time = global.world.level.game_time();
            holding(global, self, || {
                others.with(world.index(), |w| {
                    w.level.set_game_time(time);
                    command(w);
                    w.apply_waiting_writes(global);
                })
            });
        }
    }

    /// The hand-over steps of the departures a command waits for: whether there were any. One
    /// whose world is gone goes, and its player stays.
    fn send_held(&mut self, global: &Global, others: &IdleWorlds<'_>) -> bool {
        let own = self.id.index();
        let mut any = false;
        for from in 0..others.len() {
            let departures = if from == own {
                self.take_departures(true)
            } else {
                let taken = others.with(from, |w| w.take_departures(true));
                taken.unwrap_or_default()
            };
            for departure in departures {
                any = true;
                let to = departure.target().index();
                let go = |source: &mut ServerWorld, target: &mut ServerWorld| {
                    step(global, Pair::Two { source, target }, departure);
                };
                if from == own {
                    others.with(to, |target| go(self, target));
                } else if to == own {
                    others.with(from, |source| go(source, self));
                } else {
                    holding(global, self, || {
                        others.with(from, |source| others.with(to, |target| go(source, target)))
                    });
                }
            }
        }
        any
    }
}
