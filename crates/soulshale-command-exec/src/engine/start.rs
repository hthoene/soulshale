//! Executions that start behind the first modifiers of a line.

use std::sync::Arc;

use super::{Action, Build, Callback, Engine, Entry, Line, Mods};
use crate::source::CommandSource;
use crate::{Env, asked, functions, turns};

impl Engine {
    /// [`Self::queue_command`] of a line whose first modifiers gave `sources` already: it goes on
    /// with its stage `stage`.
    pub fn queue_sources(
        &mut self,
        line: Line,
        stage: usize,
        original: CommandSource,
        sources: Vec<CommandSource>,
    ) {
        let forked = line.parsed.stages.iter().take(stage).any(|s| s.forks);
        let frame = self.top_frame(Callback::Empty);
        self.queue_next(Entry {
            frame,
            action: Action::Build(Build {
                line,
                stage,
                original: Box::new(original),
                sources,
                later: None,
                mods: Mods {
                    forked,
                    ..Mods::default()
                },
            }),
        });
    }
}

/// Goes on with `line` from `stage` for `source` in an execution of its own, in the world of
/// `env`, which is the source's. One that another execution waits for (`hold`) is part of that.
pub(crate) fn go_on(
    line: Line,
    stage: usize,
    mods: Mods,
    source: CommandSource,
    hold: Option<Arc<asked::Waiting>>,
    env: &mut Env<'_>,
) {
    let in_turn = hold.is_none();
    let start = move |env: &mut Env<'_>, waited| {
        let changing = crate::Changing::of(&line, &source, env);
        let mut engine = functions::new_engine(env.global, env.world);
        let frame = engine.top_frame(Callback::Empty);
        engine.queue_next(Entry {
            frame,
            action: Action::Build(Build {
                line,
                stage,
                original: Box::new(source.clone()),
                sources: vec![source],
                later: None,
                mods,
            }),
        });
        engine.run_then(env, waited, move |env, _| {
            if let Some(changing) = changing {
                changing.publish(env);
            }
            drop(hold);
        })
    };
    if in_turn {
        turns::in_turn(env, start);
    } else {
        start(env, true);
    }
}
