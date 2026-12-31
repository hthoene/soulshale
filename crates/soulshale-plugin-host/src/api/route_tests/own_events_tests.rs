//! The spawn event of an entity a handler spawned, which joins the world after the handler: it
//! names the plugin, whose `SKIP_OWN` handler does not get it.

use soulshale_abi::events::subscribe_flag::SKIP_OWN;
use soulshale_abi::events::{EntitySpawnEvent, SubscribeSpec, event};
use soulshale_abi::{priority, size_of};

use super::edits::{Listener, listener};
use super::*;
use crate::GameEvent;
use crate::api::events::EventsHost as _;
use crate::api::{HostCall, LaterCall};

/// The names in the spawn events a handler got, as address and length: a name is the plugin's own
/// text, not a copy. `None` for no name.
type Heard = CheckedMutex<Vec<Option<(usize, usize)>>>;

type Hears<'a> = Listener<'a, EntitySpawnEvent>;

fn listen(host: &PluginHost, plugin: &Arc<Plugin>, flags: u32, hears: &&Hears<'_>) {
    let spec = SubscribeSpec {
        size: size_of::<SubscribeSpec>(),
        kind: event::ENTITY_SPAWN,
        priority: priority::NORMAL,
        flags,
        run: listener::<EntitySpawnEvent>,
        drop: None,
        user: std::ptr::from_ref(hears).cast_mut().cast(),
    };
    let inner = &host.inner;
    assert!(HostCall { inner, plugin }.subscribe(&spec).is_ok());
}

/// Notes the plugin of `event`.
fn note(heard: &Heard, event: &EntitySpawnEvent) {
    let name = event.plugin;
    let name = (name.len != 0).then(|| (name.ptr.addr(), name.len));
    heard.lock().expect("heard").push(name);
}

fn spawned(host: &PluginHost, world: &mut dyn World) {
    let mut spawn = GameEvent {
        kind: event::ENTITY_SPAWN,
        world: OTHER.index,
        ..GameEvent::default()
    };
    host.game_event(Some(world), &mut spawn);
}

#[test]
fn a_spawn_that_waited_is_its_plugins_own() {
    let (host, gate, _server) = host();
    let other = plugin_named(&host, "other", None);
    let list = || -> Heard { CheckedMutex::new("test.heard", Vec::new()) };
    let (skips, hears, others) = (list(), list(), list());
    let to_skips: &Hears<'_> = &|_, e| note(&skips, e);
    let to_hears: &Hears<'_> = &|_, e| note(&hears, e);
    let to_others: &Hears<'_> = &|_, e| note(&others, e);
    listen(&host, &gate, SKIP_OWN, &to_skips);
    listen(&host, &gate, 0, &to_hears);
    listen(&host, &other, SKIP_OWN, &to_others);
    let host = Arc::new(host);
    let behind = WriteBehind::new(Arc::new(AtomicBool::new(false)));
    let mut step = Step {
        handle: OTHER,
        behind: &behind,
    };
    let later = Arc::new(CheckedMutex::new("test.later", None));
    {
        let mut ctx = CallCtx::new(Some(&mut step), &gate);
        let (host, later) = (Arc::clone(&host), Arc::clone(&later));
        let answer = api::write_or_queue(
            ctx.as_raw(),
            Subject::World(OTHER),
            port_write,
            |_, _| {
                let write: QueuedWrite = Box::new(move |world| {
                    spawned(&host, world);
                    *later.lock().expect("later") = LaterCall::of_now();
                    Ok(())
                });
                Ok(((), (None, Vec::new(), write)))
            },
            Ok,
        );
        assert!(answer.is_ok());
    }
    // What the three handlers got since the last time.
    let got =
        || [&skips, &hears, &others].map(|list| std::mem::take(&mut *list.lock().expect("heard")));
    let name = Some((gate.tag.id.as_ptr().addr(), gate.tag.id.len()));
    let own = [vec![], vec![name], vec![name]];
    behind.apply(&mut step, true, None);
    assert_eq!(got(), own);

    // A part of the same call that goes on in another world.
    let call = later.lock().expect("later").take().expect("a call");
    call.run(|| spawned(&host, &mut step));
    assert_eq!(got(), own);

    // The game's own spawn is nobody's.
    spawned(&host, &mut step);
    assert_eq!(got(), [[None]; 3]);
}
