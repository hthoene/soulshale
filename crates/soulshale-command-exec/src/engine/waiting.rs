//! How an execution stops before a line that needs a world not at hand, and goes on after it.

use std::sync::Arc;

use soulshale_command::Parsed;

use super::{Engine, Line, Mods, handle_error};
use crate::functions::Instantiated;
use crate::source::CommandSource;
use crate::syntax::CommandId;
use crate::{Env, waits};

impl Engine {
    /// Leaves the rest of the execution to the server; this one is empty then.
    pub(super) fn set_aside(&mut self, env: &Env<'_>) {
        self.waits = false;
        self.home = env.world;
        let empty = Engine::new(self.command_limit, 0);
        env.frame.set_aside(std::mem::replace(self, empty));
    }

    /// Goes on after the wait, with every world at hand.
    pub(crate) fn go_on(mut self, env: &mut Env<'_>) {
        self.waited = true;
        self.run(env);
    }

    /// Whether one of `sources` needs a world not at hand before `stage` of the line, or before
    /// any part of it. The outermost function remembers it ([`functions::Crossed`]), also from an
    /// execution that waited before and has all worlds now.
    pub(super) fn needs_world(
        &mut self,
        line: &Line,
        stage: Option<usize>,
        sources: &[CommandSource],
        env: &Env<'_>,
    ) -> bool {
        // Nearly every line of a function: it reaches nothing beyond this world.
        let here = |source: &CommandSource| {
            source.world == env.world && source.entity.as_ref().is_none_or(|e| e.world == env.world)
        };
        if line.own_worlds && !self.waited && sources.iter().all(here) {
            return false;
        }
        self.reaches_out(&line.parsed, stage, sources, env)
    }

    fn reaches_out(
        &mut self,
        parsed: &Parsed<CommandId>,
        stage: Option<usize>,
        sources: &[CommandSource],
        env: &Env<'_>,
    ) -> bool {
        if self.waited && (self.crossed || self.outer.is_none()) {
            return false;
        }
        let reach = waits::Reach {
            env,
            home: self.waited.then_some(self.home),
        };
        let needs = sources.iter().any(|source| match stage {
            Some(stage) => reach.ends_before(parsed, stage, source),
            None => reach.ends_in(parsed, source),
        });
        if needs {
            self.crossed = true;
            if let Some(outer) = &self.outer {
                outer.note(env.global.world.level.game_time());
            }
        }
        needs && !self.waited
    }

    /// Whether the execution waits before the first line of `function`, its outermost one.
    pub(super) fn waits_at_call(&mut self, function: &Instantiated, env: &Env<'_>) -> bool {
        if self.outer.is_some() {
            return false;
        }
        self.outer = Some(Arc::clone(&function.crossed));
        !self.waited
            && env.others.world_count() == 0
            && function.crossed.lately(env.global.world.level.game_time())
    }

    /// After a wait: the sources with their entities as they are now, without those whose world
    /// is not there any more, for which the line fails.
    pub(super) fn settle(&self, sources: &mut Vec<CommandSource>, mods: Mods, env: &mut Env<'_>) {
        if !self.waited {
            return;
        }
        sources.retain_mut(|source| {
            waits::find_again(source, env);
            if env.has(source.world) {
                return true;
            }
            handle_error(source, env, &crate::blocks_cmd::not_loaded(), mods.forked);
            source.callback.fire(env, false, 0);
            false
        });
    }
}
