//! `BLOCK_PHYSICS` in batches ([`On::batched`]): the server hands the events of one block change
//! over in one call, and the handler gets each of them as before.

use std::ffi::c_void;

use soulshale_abi::events::{PhysicsBatchEvent, PhysicsEntry, SubscribeSpec, event};
use soulshale_abi::events::{PhysicsEvent as RawEvent, subscribe_flag as flag};
use soulshale_abi::{self as abi, EventHeader, Status, priority, status};

use super::{BlockPhysics, Event as _, Lent, PhysicsEvent};
use crate::ctx::Ctx;
use crate::entry::{Handover, Mode, drop_box, guard, report};
use crate::error::Result;
use crate::load::{On, Subscription, run_event};
use crate::raw;

impl<'l, P: Send + 'static, M: Mode<P>> On<'l, P, M, BlockPhysics> {
    /// Takes the events of one block change's neighbours in one call of the server instead of one
    /// call each. The handler stays the same and still runs once per event, in the same order.
    ///
    /// The server batches only while every handler of the kind takes batches and all are of one
    /// plugin; otherwise the events come one by one. With several handlers in the plugin each gets
    /// a whole batch in turn. After a handler changed the world the server asks again for the
    /// events that were left, so an earlier handler can get those twice.
    ///
    /// A server before events 1.69 refuses such a handler.
    pub fn batched(self) -> Batched<'l, P, M> {
        Batched { on: self }
    }
}

/// A subscription to batches being built ([`On::batched`]).
#[derive(Debug)]
#[must_use = "a subscription does nothing until `handle` registers it"]
pub struct Batched<'l, P, M> {
    on: On<'l, P, M, BlockPhysics>,
}

/// A handler and what the server decides for single events, but not for the entries of a batch.
struct Entries<F> {
    handler: F,
    ignore_cancelled: bool,
    monitor: bool,
}

impl<P: Send + 'static, M: Mode<P>> Batched<'_, P, M> {
    /// [`On::handle`]: an error of the handler is logged, a panic cancels the event it was about.
    pub fn handle<F>(self, handler: F) -> Result<Subscription>
    where
        F: Fn(M::This<'_>, &Ctx<'_>, &mut PhysicsEvent<'_>) -> Result<()> + Send + Sync + 'static,
    {
        let On {
            priority, flags, ..
        } = self.on;
        let user = Handover::new(Entries {
            handler,
            ignore_cancelled: flags & flag::IGNORE_CANCELLED != 0,
            monitor: priority >= priority::MONITOR,
        });
        let spec = SubscribeSpec {
            size: abi::size_of::<SubscribeSpec>(),
            kind: event::BLOCK_PHYSICS,
            priority,
            flags: flags | flag::BATCH | flag::BATCH_STOPS | flag::BATCH_OWN,
            run: run::<P, M, F>,
            drop: Some(drop_box::<Entries<F>>),
            user: user.user(),
        };
        // SAFETY: the functions match `user`, which stays valid until the host drops it.
        user.settle(unsafe { raw::events::subscribe(&spec) })
            .map(Subscription)
    }
}

unsafe extern "C" fn run<P, M, F>(
    user: *mut c_void,
    ctx: abi::Ctx,
    header: *mut EventHeader,
) -> Status
where
    P: Send + 'static,
    M: Mode<P>,
    F: Fn(M::This<'_>, &Ctx<'_>, &mut PhysicsEvent<'_>) -> Result<()> + Send + Sync + 'static,
{
    // SAFETY: the host passes the header of its record, valid for the call; `user` is the handler
    // leaked in `handle`.
    let (entries, head) = unsafe { (&*user.cast::<Entries<F>>(), header.as_ref()) };
    let Some((kind, size)) = head.map(|h| (h.kind, h.size)) else {
        return status::INVALID_ARGUMENT;
    };
    if kind != event::BLOCK_PHYSICS_BATCH {
        let handler = (&raw const entries.handler).cast_mut().cast();
        // SAFETY: a single event: its record and context are the host's, the handler lives on.
        return unsafe { run_event::<P, M, BlockPhysics, F>(handler, ctx, header) };
    }
    if (size as usize) < size_of::<PhysicsBatchEvent>() {
        return status::INVALID_ARGUMENT;
    }
    // SAFETY: checked: a whole batch record, exclusive for the call; the host lends what it
    // points to.
    let (batch, mut lent) = unsafe {
        (
            &mut *header.cast::<c_void>().cast::<PhysicsBatchEvent>(),
            Lent::new(),
        )
    };
    let ctx = Ctx::new(ctx);
    entries.deliver(batch, &mut lent, |raw| {
        // SAFETY: the record is made of the batch's, which the host lends.
        let mut event = PhysicsEvent::wrap(raw, unsafe { Lent::new() });
        guard(|| {
            report(
                "an event handler",
                M::with(|this| (entries.handler)(this, &ctx, &mut event)),
            )
        })
    })
}

impl<F> Entries<F> {
    /// Hands each entry of a batch to `call` as the event it stands for.
    fn deliver(
        &self,
        batch: &mut PhysicsBatchEvent,
        lent: &mut Lent,
        mut call: impl FnMut(&mut RawEvent) -> Status,
    ) -> Status {
        let entries: &mut [PhysicsEntry] = lent.items_mut(batch.entries);
        // Where an earlier handler of the plugin ended the batch: the rest comes anew.
        let ended = usize::try_from(batch.fired).unwrap_or(usize::MAX);
        let count = if ended == 0 { entries.len() } else { ended };
        let own = (!batch.own.is_null()).then(|| entries.len().saturating_sub(1));
        let mut outcome = status::OK;
        for (i, entry) in entries.iter_mut().take(count).enumerate() {
            if entry.cancelled != 0 && self.ignore_cancelled {
                continue;
            }
            if own == Some(i) {
                lent.set_number(batch.own, 1);
            }
            let mut raw = RawEvent {
                header: EventHeader {
                    size: abi::size_of::<RawEvent>(),
                    kind: event::BLOCK_PHYSICS,
                    cancelled: entry.cancelled,
                },
                world: batch.world,
                pos: entry.pos,
                state: entry.state,
                source: entry.source,
                source_state: if own == Some(i) {
                    entry.state
                } else {
                    batch.source_state
                },
            };
            let status = call(&mut raw);
            if !self.monitor {
                entry.cancelled = if status == status::PANICKED {
                    1
                } else {
                    raw.header.cancelled
                };
            }
            if status != status::OK {
                outcome = status;
            }
            if ended == 0 && lent.number(batch.changed) != 0 {
                batch.fired = u32::try_from(i + 1).unwrap_or(0);
                break;
            }
        }
        outcome
    }
}
