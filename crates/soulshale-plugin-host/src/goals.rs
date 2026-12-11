//! Plugin goals ([`abi::GoalSpec`] of `soulshale.ai`): an adapter the server's goal selector
//! calls like its own goals. Calls run on the mob's owner during its AI tick, contained like
//! every plugin call.

use std::sync::Arc;

use soulshale_abi::status;
use soulshale_abi::{Uuid, ai as abi};

use crate::api;

use crate::Plugin;

/// The functions of a goal: without or with a context.
#[derive(Clone, Copy)]
enum Fns {
    Plain(abi::GoalSpec),
    Context(abi::ContextGoalSpec),
}

/// A goal a plugin added to one mob. Dropping it frees the plugin's data.
pub struct PluginGoal {
    plugin: Arc<Plugin>,
    fns: Fns,
    priority: i32,
    flags: u32,
    target: bool,
    user: *mut std::ffi::c_void,
    drop: Option<soulshale_abi::DropFn>,
}

// SAFETY: the plugin's goal functions and user data are called on the mob's owner only, one
// call at a time, under the plugin's call discipline (`Plugin::call`).
unsafe impl Send for PluginGoal {}
// SAFETY: as above.
unsafe impl Sync for PluginGoal {}

impl std::fmt::Debug for PluginGoal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginGoal")
            .field("plugin", &self.plugin.id())
            .field("priority", &self.priority)
            .field("flags", &self.flags)
            .finish_non_exhaustive()
    }
}

/// The goal flags a spec may name.
const FLAGS: u32 =
    abi::goal_flag::MOVE | abi::goal_flag::LOOK | abi::goal_flag::JUMP | abi::goal_flag::TARGET;

impl PluginGoal {
    /// A goal of the plugin whose owner-bound call runs now. Refuses a spec that is too small
    /// or names unknown flags; its `drop` runs then.
    pub fn of_caller(spec: &abi::GoalSpec) -> api::Result<PluginGoal> {
        let ok = (spec.size as usize) >= size_of::<abi::GoalSpec>();
        Self::new(Fns::Plain(*spec), ok, spec.drop, spec.user)
    }

    /// A goal with a context ([`abi::ContextGoalSpec`]) of the plugin whose owner-bound call
    /// runs now; refused as [`PluginGoal::of_caller`] refuses.
    pub fn of_caller_with_context(spec: &abi::ContextGoalSpec) -> api::Result<PluginGoal> {
        let ok = (spec.size as usize) >= size_of::<abi::ContextGoalSpec>();
        Self::new(Fns::Context(*spec), ok, spec.drop, spec.user)
    }

    fn new(
        fns: Fns,
        size_ok: bool,
        drop: Option<soulshale_abi::DropFn>,
        user: *mut std::ffi::c_void,
    ) -> api::Result<PluginGoal> {
        let drop_user = || {
            if let Some(drop) = drop {
                // SAFETY: the plugin's drop function for its own user data.
                unsafe { drop(user) };
            }
        };
        let (priority, flags, target) = match &fns {
            Fns::Plain(s) => (s.priority, s.flags, s.target != 0),
            Fns::Context(s) => (s.priority, s.flags, s.target != 0),
        };
        if !size_ok || flags & !FLAGS != 0 {
            drop_user();
            return Err(api::Error::invalid(
                "the goal spec is too small or has unknown flags",
            ));
        }
        let Some((_, plugin)) = crate::context::calling_plugin().and_then(crate::Inner::resolve)
        else {
            drop_user();
            return Err(api::Error::wrong_phase());
        };
        // From here the goal owns the user data: dropping it frees them.
        Ok(PluginGoal {
            plugin,
            fns,
            priority,
            flags,
            target,
            user,
            drop,
        })
    }

    /// The goal's priority (lower runs first).
    pub fn priority(&self) -> i32 {
        self.priority
    }

    /// The [`abi::goal_flag`] bits it controls.
    pub fn flags(&self) -> u32 {
        self.flags
    }

    /// Whether it belongs to the target selector.
    pub fn is_target(&self) -> bool {
        self.target
    }

    /// Whether its functions get a context (a world to pass to them).
    pub fn has_context(&self) -> bool {
        matches!(self.fns, Fns::Context(_))
    }

    /// The key a goal with a context named; `None` for none.
    pub fn key(&self) -> Option<soulshale_abi::Key> {
        match self.fns {
            Fns::Context(s) if s.key != 0 => Some(s.key),
            _ => None,
        }
    }

    /// Calls one of its functions; `world` is the context's world for a goal with a context.
    fn call(&self, world: Option<&mut dyn api::World>, f: impl FnOnce(soulshale_abi::Ctx)) -> bool {
        let mut ctx = crate::context::CallCtx::new(world, &self.plugin);
        let s = self.plugin.call("a goal", || {
            f(ctx.as_raw());
            status::OK
        });
        s == status::OK
    }

    fn check(&self, world: Option<&mut dyn api::World>, mob: &abi::GoalMob, go_on: bool) -> bool {
        let mut yes = 0;
        let ok = self.call(world, |ctx| match self.fns {
            Fns::Plain(s) => {
                let f = if go_on {
                    s.can_continue.unwrap_or(s.can_use)
                } else {
                    s.can_use
                };
                // SAFETY: the plugin's goal functions and user data live until `drop`; the
                // record is valid for the call.
                yes = unsafe { f(self.user, mob) };
            }
            Fns::Context(s) => {
                let f = if go_on {
                    s.can_continue.unwrap_or(s.can_use)
                } else {
                    s.can_use
                };
                // SAFETY: as above; the context is valid for the call.
                yes = unsafe { f(self.user, ctx, mob) };
            }
        });
        ok && yes != 0
    }

    /// Whether it should start (`false` while the plugin is disabled).
    pub fn can_use(&self, world: Option<&mut dyn api::World>, mob: &abi::GoalMob) -> bool {
        self.check(world, mob, false)
    }

    /// Whether it should go on.
    pub fn can_continue(&self, world: Option<&mut dyn api::World>, mob: &abi::GoalMob) -> bool {
        self.check(world, mob, true)
    }

    fn notify(&self, world: Option<&mut dyn api::World>, mob: &abi::GoalMob, starts: bool) {
        self.call(world, |ctx| match self.fns {
            Fns::Plain(s) => {
                if let Some(f) = if starts { s.start } else { s.stop } {
                    // SAFETY: as in `check`.
                    unsafe { f(self.user, mob) };
                }
            }
            Fns::Context(s) => {
                if let Some(f) = if starts { s.start } else { s.stop } {
                    // SAFETY: as in `check`.
                    unsafe { f(self.user, ctx, mob) };
                }
            }
        });
    }

    /// It starts.
    pub fn start(&self, world: Option<&mut dyn api::World>, mob: &abi::GoalMob) {
        self.notify(world, mob, true);
    }

    /// It stops.
    pub fn stop(&self, world: Option<&mut dyn api::World>, mob: &abi::GoalMob) {
        self.notify(world, mob, false);
    }

    /// One tick: what the mob does (`actions` 0 when the call failed).
    pub fn tick(&self, world: Option<&mut dyn api::World>, mob: &abi::GoalMob) -> abi::GoalAction {
        let mut action = abi::GoalAction {
            size: soulshale_abi::size_of::<abi::GoalAction>(),
            actions: 0,
            move_to: mob.pos,
            speed: 1.0,
            look_at: mob.pos,
            target: Uuid::NIL,
        };
        let ok = self.call(world, |ctx| match self.fns {
            // SAFETY: as in `check`; the action record is valid for the call.
            Fns::Plain(s) => unsafe { (s.tick)(self.user, mob, &raw mut action) },
            // SAFETY: as above.
            Fns::Context(s) => unsafe { (s.tick)(self.user, ctx, mob, &raw mut action) },
        });
        if !ok {
            action.actions = 0;
        }
        action
    }
}

impl Drop for PluginGoal {
    fn drop(&mut self) {
        if let Some(drop) = self.drop {
            self.plugin.call_always("dropping a goal", || {
                // SAFETY: the plugin's drop function for its own user data, called once.
                unsafe { drop(self.user) };
                status::OK
            });
        }
    }
}
