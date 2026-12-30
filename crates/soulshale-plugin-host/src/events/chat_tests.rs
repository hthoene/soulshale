//! Several plugins add to one chat line: `PlayerTextEvent::pieces_out`.

#![allow(clippy::expect_used, reason = "a test: a failed step fails it")]

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use soulshale_abi::events::{PlayerTextEvent, SubscribeSpec, chat_side, event, subscribe_flag};
use soulshale_abi::{Ctx, EventHeader, Status, Str, priority, size_of, status, text_format};

use super::{ChatPieces, ChatSignature, EventWorlds, NewText, TextDecision};
use crate::api::events::EventsHost as _;
use crate::api::route::tests::plugin_named;
use crate::children::tests::Hosted;
use crate::{PluginHost, Settings};

const PLAIN: u32 = text_format::PLAIN;

/// One call of `add`: side, order, text, format, and what the host answers.
type Add = (u32, i32, &'static str, u32, Status);

const ALPHA: [Add; 4] = [
    (chat_side::BEFORE, 0, "a1", PLAIN, status::OK),
    (chat_side::AFTER, 0, "a2", text_format::JSON, status::OK),
    (chat_side::BEFORE, 0, "a3", PLAIN, status::OK),
    (chat_side::BEFORE, 9, "a4", PLAIN, status::OK),
];
const BETA: [Add; 5] = [
    (chat_side::BEFORE, 0, "b1", PLAIN, status::OK),
    (chat_side::AFTER, -1, "b2", PLAIN, status::OK),
    (chat_side::BEFORE, -5, "b3", PLAIN, status::OK),
    (2, 0, "no side", PLAIN, status::INVALID_ARGUMENT),
    (
        chat_side::AFTER,
        0,
        "no format",
        7,
        status::INVALID_ARGUMENT,
    ),
];

/// Makes the calls `user` points to; for a command there is nothing to add to.
#[allow(
    clippy::cast_ptr_alignment,
    reason = "the header is the start of a whole record of the kind"
)]
extern "C" fn adds(user: *mut c_void, ctx: Ctx, header: *mut EventHeader) -> Status {
    // SAFETY: the test keeps the calls, and the host lends the record with what it points to.
    let (calls, e, out) = unsafe {
        let e = &*header.cast::<PlayerTextEvent>();
        (&*user.cast::<&[Add]>(), e, e.pieces_out.as_ref())
    };
    assert_eq!(out.is_none(), e.header.kind == event::PLAYER_COMMAND);
    let Some(out) = out else {
        return status::OK;
    };
    let add = |ctx, side, order, text: &str, format| {
        // SAFETY: the record is lent and the text lives during the call.
        unsafe { (out.add)(out.state, ctx, side, order, Str::new(text), format) }
    };
    for &(side, order, text, format, answer) in *calls {
        assert_eq!(add(ctx, side, order, text, format), answer, "{text}");
    }
    let nobody = add(std::ptr::null_mut(), 0, 0, "x", PLAIN);
    assert_eq!(nobody, status::INVALID_ARGUMENT);
    status::OK
}

fn listen(hosted: &Hosted, id: &'static str, calls: &&[Add]) {
    let plugin = plugin_named(&hosted.host, id, None);
    for kind in [event::PLAYER_CHAT, event::PLAYER_COMMAND] {
        let spec = SubscribeSpec {
            size: size_of::<SubscribeSpec>(),
            kind,
            priority: priority::NORMAL,
            flags: 0,
            run: adds,
            drop: None,
            user: std::ptr::from_ref(calls).cast_mut().cast(),
        };
        let added = hosted.call(&plugin).subscribe(&spec);
        added.map_err(|e| e.code).expect("the handler is added");
    }
}

fn said(host: &PluginHost) -> TextDecision {
    let none = ChatSignature::default();
    host.player_chat(EventWorlds::Own(None), 1, "Alex", "hi", none, &[1])
}

#[test]
fn additions_stand_by_order_and_plugin_whoever_came_first() {
    let plain = |texts: &[&str]| {
        let texts = texts.iter().map(|&t| NewText::Plain(t.to_owned()));
        texts.collect::<Vec<_>>()
    };
    let expected = ChatPieces {
        before: plain(&["b3", "a1", "a3", "b1", "a4"]),
        after: vec![
            NewText::Plain("b2".to_owned()),
            NewText::Json("a2".to_owned()),
        ],
    };
    let (alpha, beta): (&[Add], &[Add]) = (&ALPHA, &BETA);
    for (name, first) in [("chat-ab", true), ("chat-ba", false)] {
        let hosted = Hosted::with(name, Settings::default());
        let plugins = [("alpha", &alpha), ("beta", &beta)];
        let (one, two) = if first { (0, 1) } else { (1, 0) };
        listen(&hosted, plugins[one].0, plugins[one].1);
        listen(&hosted, plugins[two].0, plugins[two].1);
        let decision = said(&hosted.host);
        assert_eq!(decision.pieces, expected, "{name}");
        assert_eq!((decision.text, decision.cancelled), (None, false));
        let run = (hosted.host).player_command(EventWorlds::Own(None), 1, "Alex", "spawn");
        assert_eq!(run, TextDecision::default());
    }
}

#[test]
fn a_plugin_adds_at_most_16_texts_of_8_kib() {
    let long: &'static str = Box::leak("x".repeat(8 * 1024 + 1).into_boxed_str());
    let mut many = vec![(chat_side::AFTER, 0, long, PLAIN, status::LIMIT)];
    many.push((chat_side::AFTER, 0, &long[1..], PLAIN, status::OK));
    many.extend([(chat_side::BEFORE, 0, "x", PLAIN, status::OK); 15]);
    many.push((chat_side::BEFORE, 0, "x", PLAIN, status::LIMIT));
    let (many, one): (&[Add], &[Add]) = (&many, &ALPHA[..1]);
    let hosted = Hosted::with("chat-limits", Settings::default());
    listen(&hosted, "many", &many);
    // Another plugin's limit is its own.
    listen(&hosted, "one", &one);
    let pieces = said(&hosted.host).pieces;
    assert_eq!((pieces.before.len(), pieces.after.len()), (16, 1));
}

/// Counts its calls, those beside the ticks as thousands.
#[allow(
    clippy::cast_ptr_alignment,
    reason = "the header is the start of a whole record of the kind"
)]
extern "C" fn beside(user: *mut c_void, _: Ctx, header: *mut EventHeader) -> Status {
    // SAFETY: the test keeps the counter, and the host lends the whole record.
    let (calls, e) = unsafe {
        (
            &*user.cast::<AtomicU32>(),
            &*header.cast::<PlayerTextEvent>(),
        )
    };
    let add = if e.beside == 0 { 1 } else { 1000 };
    calls.fetch_add(add, Ordering::SeqCst);
    status::OK
}

/// Chat leaves the ticks only while every handler of it says so, one of a serialized plugin only
/// if it needs no lock.
#[test]
fn chat_runs_beside_the_ticks_when_every_handler_allows_it() {
    const BESIDE: u32 = subscribe_flag::BESIDE_TICKS;
    let hosted = Hosted::with("chat-beside", Settings::default());
    let host = &hosted.host;
    let calls = AtomicU32::new(0);
    let subscribe = |plugin: &std::sync::Arc<crate::Plugin>, flags| {
        let spec = SubscribeSpec {
            size: size_of::<SubscribeSpec>(),
            kind: event::PLAYER_CHAT,
            priority: priority::NORMAL,
            flags,
            run: beside,
            drop: None,
            user: std::ptr::from_ref(&calls).cast_mut().cast(),
        };
        let added = hosted.call(plugin).subscribe(&spec);
        added.map_err(|e| e.code).expect("the handler is added")
    };
    let said_beside = || {
        let none = ChatSignature::default();
        let said = host.player_chat_beside(1, "Alex", "hi", none, &[1]);
        (said.is_some(), calls.swap(0, Ordering::SeqCst))
    };
    assert!(!host.chat_runs_beside(), "nobody listens");
    let free = plugin_named(host, "free", None);
    subscribe(&free, BESIDE);
    assert!(host.chat_runs_beside());
    assert!(free.threads.load(Ordering::Relaxed));
    assert_eq!(said_beside(), (true, 1000));

    let locked = plugin_named(host, "locked", Some(crate::SerialLock::default()));
    let concurrent = subscribe(&locked, BESIDE | subscribe_flag::CONCURRENT);
    assert_eq!(said_beside(), (true, 2000));
    let needs_lock = subscribe(&locked, BESIDE);
    assert!(!host.chat_runs_beside());
    assert_eq!(said_beside(), (false, 0), "no handler ran");
    said(host);
    assert_eq!(calls.swap(0, Ordering::SeqCst), 3, "in the tick as before");
    hosted.call(&locked).unsubscribe(needs_lock).ok();
    assert_eq!(said_beside(), (true, 2000));
    hosted.call(&locked).unsubscribe(concurrent).ok();

    // Its `disable` began: no handler begins any more.
    host.inner.begin_disable(&free);
    assert_eq!(said_beside(), (true, 0));
    assert_eq!(free.beside.load(Ordering::SeqCst), 0);
}
