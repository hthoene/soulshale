//! What `PLAYER_CHAT` handlers do with the line beyond its text: renderers (Paper's
//! `ChatRenderer`), called once per viewer of the message, and additions around the line.

use std::ffi::c_void;
use std::panic::{self, AssertUnwindSafe};

use soulshale_abi::events as ev;
use soulshale_abi::{self as abi, Status, status};

use super::{NewText, TextSlot};
use crate::beside::Keeps;
use crate::context::CallCtx;
use crate::held::Held;
use crate::{PluginHost, Shared};

/// The renderer of a chat message: a function of the plugin whose handler set it.
#[derive(Clone, Debug)]
pub struct ChatRenderer {
    plugin: u32,
    render: ev::ChatRenderFn,
    user: Shared<*mut c_void>,
    /// Of a message handled beside the ticks: the plugin is not disabled before its lines are
    /// rendered, so `user` stays valid.
    _keeps: Option<Keeps>,
}

impl PartialEq for ChatRenderer {
    fn eq(&self, other: &Self) -> bool {
        self.plugin == other.plugin
            && std::ptr::fn_addr_eq(self.render, other.render)
            && self.user.0 == other.user.0
    }
}

impl Eq for ChatRenderer {}

/// What a chat message's renderer is rendered for.
#[derive(Clone, Copy, Debug)]
pub struct ChatLine<'a> {
    /// The player who sees the line; `None` for the console.
    pub viewer: Option<u128>,
    /// The player who sent the message.
    pub player: u128,
    /// Its name.
    pub name: &'a str,
    /// Its name as chat shows it, a JSON text component.
    pub display_name: &'a str,
    /// The message, a JSON text component.
    pub message: &'a str,
}

/// The signature of a chat message; the default (no bytes) for an unsigned one.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChatSignature<'a> {
    /// The 256 bytes, empty for an unsigned message.
    pub bytes: &'a [u8],
    /// When the client signed the message, epoch milliseconds.
    pub timestamp: i64,
    /// The client's salt.
    pub salt: i64,
}

/// The renderer set during one dispatch.
pub(super) struct RendererSlot {
    record: ev::ChatRendererOut,
    set: Held<SetRenderer>,
}

/// What [`set_renderer`] writes.
struct SetRenderer {
    renderer: Option<ChatRenderer>,
    /// The handlers run beside the ticks.
    beside: bool,
}

impl RendererSlot {
    pub(super) fn new(beside: bool) -> Self {
        let set = Held::new(SetRenderer {
            renderer: None,
            beside,
        });
        let state = set.as_ptr().cast();
        RendererSlot {
            record: ev::ChatRendererOut {
                size: abi::size_of::<ev::ChatRendererOut>(),
                state,
                set: set_renderer,
            },
            set,
        }
    }

    /// The record handlers set the renderer through.
    pub(super) fn out(&self) -> *const ev::ChatRendererOut {
        &raw const self.record
    }

    pub(super) fn take(self) -> Option<ChatRenderer> {
        self.set.into_inner().renderer
    }
}

/// The set function of a [`RendererSlot`].
unsafe extern "C" fn set_renderer(
    state: *mut c_void,
    ctx: abi::Ctx,
    render: Option<ev::ChatRenderFn>,
    user: *mut c_void,
) {
    let _ = panic::catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the host passes its own slot as state for the dispatch.
        let Some(slot) = (unsafe { state.cast::<SetRenderer>().as_mut() }) else {
            return;
        };
        // SAFETY: a handler passes its own context, live during its call; anything else is
        // refused.
        let Some(ctx) = (unsafe { crate::context::ctx(ctx) }) else {
            return;
        };
        let beside = slot.beside;
        slot.renderer = render.map(|render| ChatRenderer {
            plugin: ctx.plugin.local,
            render,
            user: Shared(user),
            _keeps: beside.then(|| Keeps::of(&ctx.plugin)).flatten(),
        });
    }));
}

/// The most additions of one plugin to one message.
const MAX_PIECES: usize = 16;

/// The longest addition in bytes.
const MAX_PIECE: usize = 8 * 1024;

/// What the plugins add around a chat line, each side from left to right.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatPieces {
    /// In front of the line.
    pub before: Vec<NewText>,
    /// Behind it.
    pub after: Vec<NewText>,
}

impl ChatPieces {
    /// Whether no plugin added anything.
    pub fn is_empty(&self) -> bool {
        self.before.is_empty() && self.after.is_empty()
    }
}

/// One addition as a handler made it.
struct Piece {
    side: u32,
    order: i32,
    plugin: String,
    text: NewText,
}

/// The additions made during one dispatch.
pub(super) struct PiecesSlot {
    record: ev::ChatPiecesOut,
    pieces: Held<Vec<Piece>>,
}

impl PiecesSlot {
    pub(super) fn new() -> Self {
        let pieces = Held::new(Vec::new());
        let state = pieces.as_ptr().cast();
        PiecesSlot {
            record: ev::ChatPiecesOut {
                size: abi::size_of::<ev::ChatPiecesOut>(),
                state,
                add: add_piece,
            },
            pieces,
        }
    }

    /// The record handlers add through.
    pub(super) fn out(&self) -> *const ev::ChatPiecesOut {
        &raw const self.record
    }

    pub(super) fn take(self) -> ChatPieces {
        let mut pieces = self.pieces.into_inner();
        // Stable: the additions of one plugin with the same order keep theirs.
        pieces.sort_by(|a, b| (a.order, &a.plugin).cmp(&(b.order, &b.plugin)));
        let (before, after): (Vec<_>, Vec<_>) = pieces
            .into_iter()
            .partition(|p| p.side == ev::chat_side::BEFORE);
        let texts = |pieces: Vec<Piece>| pieces.into_iter().map(|p| p.text).collect();
        ChatPieces {
            before: texts(before),
            after: texts(after),
        }
    }
}

/// The add function of a [`PiecesSlot`].
unsafe extern "C" fn add_piece(
    state: *mut c_void,
    ctx: abi::Ctx,
    side: u32,
    order: i32,
    text: abi::Str,
    format: u32,
) -> Status {
    panic::catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the host passes its own list as state for the dispatch; a handler passes its
        // own context, live during its call (anything else is refused), and a text valid for it.
        let (pieces, ctx, text) = unsafe {
            (
                state.cast::<Vec<Piece>>().as_mut(),
                crate::context::ctx(ctx),
                text.to_str(),
            )
        };
        let (Some(pieces), Some(ctx), Some(text)) = (pieces, ctx, text) else {
            return status::INVALID_ARGUMENT;
        };
        if !matches!(side, ev::chat_side::BEFORE | ev::chat_side::AFTER) {
            return status::INVALID_ARGUMENT;
        }
        let new = match format {
            abi::text_format::PLAIN => NewText::Plain,
            abi::text_format::JSON => NewText::Json,
            _ => return status::INVALID_ARGUMENT,
        };
        let plugin = ctx.plugin.id();
        if text.len() > MAX_PIECE
            || pieces.iter().filter(|p| p.plugin == plugin).count() >= MAX_PIECES
        {
            return status::LIMIT;
        }
        pieces.push(Piece {
            side,
            order,
            plugin: plugin.to_owned(),
            text: new(text.to_owned()),
        });
        status::OK
    }))
    .unwrap_or(status::PANICKED)
}

impl PluginHost {
    /// One line of a chat message rendered by its renderer: the line `line.viewer` sees,
    /// `None` when the renderer set none, failed or its plugin is disabled.
    pub fn render_chat(&self, renderer: &ChatRenderer, line: &ChatLine<'_>) -> Option<NewText> {
        let plugin = self.inner.plugin(renderer.plugin)?;
        let request = ev::ChatRenderRequest {
            size: abi::size_of::<ev::ChatRenderRequest>(),
            viewer: abi::Uuid::from_u128(line.viewer.unwrap_or(0)),
            player: abi::Uuid::from_u128(line.player),
            name: abi::Str::new(line.name),
            display_name: abi::Str::new(line.display_name),
            message: abi::Str::new(line.message),
        };
        let slot = TextSlot::display();
        let mut ctx = CallCtx::new(None, &plugin);
        let done = plugin.call("a chat renderer", || {
            // SAFETY: the plugin set the function and its user data for this (the user data
            // stays valid while it is enabled); the records are valid for the call.
            unsafe {
                (renderer.render)(
                    renderer.user.0,
                    ctx.as_raw(),
                    &raw const request,
                    slot.out(),
                )
            }
        });
        if done != status::OK {
            return None;
        }
        slot.take()
    }
}
