//! What a `PLAYER_CHAT` handler puts in place of the chat line, one line for everybody or a
//! renderer (Paper's `ChatRenderer`), and what it adds around the line.

use std::ffi::c_void;

use soulshale_abi::events as ev;
use soulshale_abi::{self as abi, Status, Uuid, status};

use super::{Event as _, PlayerTextEvent};
use crate::ctx::Ctx;
use crate::entry::guard;
use crate::error::{Result, check};
use crate::text::{Component, Text};

/// Renders a chat message for one viewer: the whole line it sees, `None` for the server's.
pub type ChatRenderFn = fn(&Ctx<'_>, &ChatRender<'_>) -> Option<Text>;

/// A chat message to render for one viewer ([`PlayerTextEvent::set_renderer`]).
#[derive(Debug)]
pub struct ChatRender<'a> {
    raw: &'a ev::ChatRenderRequest,
    lent: super::Lent,
}

impl<'a> ChatRender<'a> {
    /// The player who sees the line; `None` for the server console.
    pub fn viewer(&self) -> Option<Uuid> {
        (self.raw.viewer.to_u128() != 0).then_some(self.raw.viewer)
    }

    /// The player who sent the message.
    pub fn player(&self) -> Uuid {
        self.raw.player
    }

    /// Its name.
    pub fn name(&self) -> &'a str {
        self.lent.str(self.raw.name)
    }

    /// Its name as chat shows it (a JSON text component).
    pub fn display_name(&self) -> &'a str {
        self.lent.str(self.raw.display_name)
    }

    /// The message (a JSON text component).
    pub fn message(&self) -> &'a str {
        self.lent.str(self.raw.message)
    }
}

impl PlayerTextEvent<'_> {
    /// Chat only (nothing for a command): replaces the whole line every player and the console
    /// see, name and all, where [`PlayerTextEvent::set_text`] replaces only the message. The message
    /// stays signed. The last line or text set wins; with a renderer
    /// ([`PlayerTextEvent::set_renderer`]) the line becomes the message it gets.
    pub fn set_line(&mut self, line: &Text) {
        if self.event_kind() != ev::event::PLAYER_CHAT {
            return;
        }
        let plain;
        let json = if line.is_json() {
            line.as_str()
        } else {
            plain = Component::text(line.as_str()).to_json();
            &plain
        };
        // SAFETY: the record is lent to the handler: `text_out` is null or the host's record,
        // valid for the call; its function takes its own state and the text for the call.
        unsafe {
            if let Some(out) = self.raw().text_out.as_ref() {
                (out.set)(out.state, abi::Str::new(json), ev::chat_format::CHAT_LINE);
            }
        }
    }

    /// Chat only (needs events 1.36): renders the message once per player who sees it and once
    /// for the console, like Paper's `ChatRenderer`; the last renderer set wins. Each line goes
    /// to its viewer as the message's whole line, the message stays signed. `ctx` is the
    /// handler's.
    pub fn set_renderer(&mut self, ctx: &Ctx<'_>, render: ChatRenderFn) {
        let raw = self.raw();
        if (raw.header.size as usize)
            < std::mem::offset_of!(ev::PlayerTextEvent, renderer_out) + size_of::<usize>()
        {
            return;
        }
        // SAFETY: the record is lent to the handler: `renderer_out` is null or the host's
        // record, valid for the call; its function takes its own state.
        unsafe {
            if let Some(out) = raw.renderer_out.as_ref() {
                (out.set)(
                    out.state,
                    ctx.raw(),
                    Some(render_line),
                    render as *const () as *mut c_void,
                );
            }
        }
    }
}

/// Additions around the line (need events 1.105): several plugins can add to one message.
impl PlayerTextEvent<'_> {
    /// Chat only: adds `text` in front of the whole line, the sender's name included
    /// ([`PlayerTextEvent::add_before_at`] with the order 0). `ctx` is the handler's.
    pub fn add_before(&mut self, ctx: &Ctx<'_>, text: &Text) -> Result<()> {
        self.add_before_at(ctx, 0, text)
    }

    /// Chat only: adds `text` behind the whole line ([`PlayerTextEvent::add_after_at`] with the
    /// order 0). `ctx` is the handler's.
    pub fn add_after(&mut self, ctx: &Ctx<'_>, text: &Text) -> Result<()> {
        self.add_after_at(ctx, 0, text)
    }

    /// Chat only: adds `text` in front of the whole line. The additions of all plugins stand from
    /// left to right by `order`, then by plugin id, then in the order of the calls. They stay
    /// around the line when a handler replaces it ([`PlayerTextEvent::set_line`],
    /// [`PlayerTextEvent::set_renderer`]), all viewers and the console see them, and the message
    /// stays signed. A plugin can add 16 texts of up to 8 KiB to a message; a server before events
    /// 1.105 answers `UNSUPPORTED`, and so does the event of a command.
    pub fn add_before_at(&mut self, ctx: &Ctx<'_>, order: i32, text: &Text) -> Result<()> {
        self.add_piece(ctx, ev::chat_side::BEFORE, order, text)
    }

    /// Chat only: adds `text` behind the whole line, with the rules of
    /// [`PlayerTextEvent::add_before_at`]: a lower `order` stands further left, next to the line.
    pub fn add_after_at(&mut self, ctx: &Ctx<'_>, order: i32, text: &Text) -> Result<()> {
        self.add_piece(ctx, ev::chat_side::AFTER, order, text)
    }

    fn add_piece(&mut self, ctx: &Ctx<'_>, side: u32, order: i32, text: &Text) -> Result<()> {
        let raw = self.raw();
        if (raw.header.size as usize)
            < std::mem::offset_of!(ev::PlayerTextEvent, pieces_out) + size_of::<usize>()
        {
            return check(status::UNSUPPORTED);
        }
        let text = text.raw();
        // SAFETY: the record is lent to the handler: `pieces_out` is null or the host's record,
        // valid for the call; its function takes its own state and copies the text.
        check(unsafe {
            raw.pieces_out.as_ref().map_or(status::UNSUPPORTED, |out| {
                (out.add)(out.state, ctx.raw(), side, order, text.text, text.format)
            })
        })
    }
}

/// Calls the [`ChatRenderFn`] passed as `user`.
unsafe extern "C" fn render_line(
    user: *mut c_void,
    ctx: abi::Ctx,
    request: *const ev::ChatRenderRequest,
    out: *const abi::TextOut,
) -> Status {
    guard(|| {
        // SAFETY: `user` is the `ChatRenderFn` `set_renderer` passed; the host's records and
        // their strings are valid for the call (lent to the renderer).
        let (render, request, lent) = unsafe {
            (
                std::mem::transmute::<*mut c_void, ChatRenderFn>(user),
                request.as_ref(),
                super::Lent::new(),
            )
        };
        let Some(raw) = request.filter(|_| !out.is_null()) else {
            return status::INVALID_ARGUMENT;
        };
        let request = ChatRender { raw, lent };
        if let Some(line) = render(&Ctx::new(ctx), &request) {
            request.lent.set_text(out, &line);
        }
        status::OK
    })
}

#[cfg(test)]
mod tests {
    use std::mem::offset_of;

    use super::*;
    use crate::error::ErrorCode;
    use crate::event::Lent;

    /// A server from before events 1.105 passes a shorter record.
    #[test]
    fn an_older_server_refuses_additions() {
        let mut raw = ev::PlayerTextEvent {
            header: abi::EventHeader {
                size: u32::try_from(offset_of!(ev::PlayerTextEvent, pieces_out))
                    .unwrap_or_default(),
                kind: ev::event::PLAYER_CHAT,
                cancelled: 0,
            },
            player: Uuid::NIL,
            name: abi::Str::EMPTY,
            text: abi::Str::EMPTY,
            text_out: std::ptr::null(),
            recipients: abi::Items::EMPTY,
            receives: abi::ItemsMut {
                ptr: std::ptr::null_mut(),
                len: 0,
            },
            renderer_out: std::ptr::null(),
            signature: abi::Bytes::EMPTY,
            timestamp: 0,
            salt: 0,
            unlogged: 0,
            // What lies behind a shorter record is not the host's: it must not be read.
            pieces_out: std::ptr::dangling(),
            beside: 0,
        };
        // SAFETY: the test's own record, whose strings and lists are empty.
        let mut e = PlayerTextEvent::wrap(&mut raw, unsafe { Lent::new() });
        let ctx = Ctx::new(std::ptr::null_mut());
        for added in [
            e.add_before(&ctx, &Text::plain("x")),
            e.add_after_at(&ctx, 3, &Text::plain("x")),
        ] {
            assert_eq!(added.map_err(|e| e.code()), Err(ErrorCode::Unsupported));
        }
    }
}
