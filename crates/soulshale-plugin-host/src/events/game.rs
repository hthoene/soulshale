//! The events of the generic hook kinds: one Rust record ([`GameEvent`]) the server fills per
//! kind, fired as the typed record of the kind.

use super::bus;
use super::{NewText, TextSlot};
use crate::api::events::convert::Conv;
use crate::{Location, PluginHost};

/// An event of the generic hook kinds: the server fills what the kind documents, [`PluginHost::game_event`] writes back what the handlers changed (the
/// server applies what the kind allows).
#[derive(Clone, Debug, Default)]
pub struct GameEvent<'a> {
    /// One of [`soulshale_abi::events::event`].
    pub kind: u32,
    /// Cancelled (in: already cancelled by the server; out: the handlers' decision).
    pub cancelled: bool,
    /// The world.
    pub world: u32,
    /// The entity the event is about (0 for none).
    pub entity: u128,
    /// Its type.
    pub entity_type: &'a str,
    /// A second entity.
    pub other: u128,
    /// Its type.
    pub other_type: &'a str,
    /// A third entity.
    pub source: u128,
    /// The player behind it.
    pub player: u128,
    /// A code of the kind.
    pub cause: u32,
    /// An identifier of the kind.
    pub key: &'a str,
    /// The block state of the kinds that take one in `key`, in place of its text there.
    pub key_state: Option<u32>,
    /// A block.
    pub pos: [i32; 3],
    /// A block state as text.
    pub state: &'a str,
    /// The block state, in place of its text in `state`.
    pub block_state: Option<u32>,
    /// Where from.
    pub from: Location,
    /// Where to.
    pub to: Location,
    /// An item or a list of items as SNBT.
    pub item: &'a str,
    /// A second item as SNBT.
    pub other_item: &'a str,
    /// A text.
    pub text: &'a str,
    /// A number.
    pub amount: f64,
    /// An integer.
    pub value: i64,
    /// A second integer.
    pub extra: i64,
    /// Flags.
    pub flags: u32,
    /// Out: the item (SNBT) a handler put in place of `item`.
    pub item_out: Option<String>,
    /// Out: the text a handler put in place of `text`.
    pub text_out: Option<NewText>,
}

impl PluginHost {
    /// Fires an event of the generic hook kinds when a plugin listens; `world` is the event's
    /// world when the caller owns it (handlers may then touch it). Writes the handlers' changes
    /// back into `event`; returns whether it was fired.
    pub fn game_event(
        &self,
        world: Option<&mut dyn crate::api::World>,
        event: &mut GameEvent<'_>,
    ) -> bool {
        let kind = event.kind;
        if !self.inner.events.wants(kind) {
            return false;
        }
        let cancelled = event.cancelled;
        let mut text = TextSlot::new();
        let cancelled =
            self.inner.fire_kind(
                kind,
                world,
                cancelled,
                &mut |c: &mut bool, conv: &mut Conv, h: bus::Handlers<'_>| {
                    crate::api::events::game::fire(event, &mut text, c, conv, h);
                },
            );
        event.cancelled = cancelled;
        event.text_out = text.take();
        true
    }
}
