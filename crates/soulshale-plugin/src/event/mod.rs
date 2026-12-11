//! Events: one marker type per event kind ([`EventKind`], e.g. [`PlayerJoin`]) and one typed
//! view per event record ([`Event`], e.g. [`PlayerJoinEvent`]), both generated from the ABI's
//! definition. Subscribe in `load` with [`Load::on`](crate::Load::on):
//!
//! ```no_run
//! # use soulshale_plugin::prelude::*;
//! # struct P;
//! # impl Plugin for P { fn load(load: &mut Load<Self>) -> Result<Self> {
//! load.on::<event::BlockBreak>()
//!     .priority(Priority::HIGH)
//!     .ignore_cancelled()
//!     .handle(|_, _ctx, e| {
//!         if e.pos().y < 0 {
//!             e.cancel();
//!         }
//!         Ok(())
//!     })?;
//! # Ok(P) } }
//! ```
//!
//! A handler runs on the owner of the event's subject; its context owns that subject
//! (read-only for events fired while the world ticks, which the kind's documentation says).
//! Fields a handler may change have setters; the host applies a change only where the field's
//! documentation says it is changeable.

use std::marker::PhantomData;

use soulshale_abi::{self as abi, EventHeader};

#[rustfmt::skip]
mod kinds;
#[rustfmt::skip]
mod kinds_world;
#[rustfmt::skip]
mod records;

pub use kinds::*;
pub use kinds_world::*;
pub use records::*;

/// An event kind: its number and the view of its record.
pub trait EventKind: 'static {
    /// The kind ([`abi::events::event`]).
    const KIND: u32;
    /// The view handlers get.
    type Event<'a>: Event<'a>;
}

/// The typed view of an event record during its handler.
pub trait Event<'a>: Sized {
    /// The record of the ABI.
    type Raw: 'static;

    /// The view of a record the host passed.
    #[doc(hidden)]
    fn wrap(raw: &'a mut Self::Raw) -> Self;

    /// The record's header.
    fn header(&self) -> &EventHeader;

    /// The record's header, writable.
    fn header_mut(&mut self) -> &mut EventHeader;

    /// The event's kind (records shared by several kinds tell them apart by it).
    fn event_kind(&self) -> u32 {
        self.header().kind
    }

    /// Whether a handler (or the server) cancelled it.
    fn is_cancelled(&self) -> bool {
        self.header().cancelled != 0
    }

    /// Cancels it (where its kind is cancellable).
    fn cancel(&mut self) {
        self.set_cancelled(true);
    }

    /// Cancels it or lets it happen again.
    fn set_cancelled(&mut self, cancelled: bool) {
        self.header_mut().cancelled = u32::from(cancelled);
    }
}

/// Events plugins define and fire themselves ([`Load::on_custom`](crate::Load::on_custom)).
#[derive(Debug)]
pub enum Custom {}

impl EventKind for Custom {
    const KIND: u32 = abi::events::event::FIRST_CUSTOM;
    type Event<'a> = CustomEvent<'a>;
}

/// An item stack an event lends its handlers: valid during the handler. Copy it with
/// [`ItemRef::to_owned`] to keep it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct ItemRef<'a> {
    handle: abi::ItemStack,
    _event: PhantomData<&'a ()>,
}

impl ItemRef<'_> {
    /// A borrowed handle.
    pub(crate) fn new(handle: abi::ItemStack) -> Self {
        ItemRef {
            handle,
            _event: PhantomData,
        }
    }

    /// Its handle ([`abi::item_stack::EMPTY`] for no item).
    pub fn handle(&self) -> abi::ItemStack {
        self.handle
    }

    /// Whether there is no item.
    pub fn is_empty(&self) -> bool {
        self.handle == abi::item_stack::EMPTY
    }

    /// An owned copy to keep.
    pub fn to_owned(&self) -> crate::Result<crate::ItemStack> {
        crate::ItemStack::copy_of(self.handle)
    }

    /// Its item type.
    pub fn kind(&self) -> crate::Result<crate::Key> {
        crate::raw::items::kind(self.handle).map(crate::Key::from_raw)
    }

    /// Its count.
    pub fn count(&self) -> crate::Result<u32> {
        crate::raw::items::count(self.handle)
    }
}

/// Strings of a list a record lends.
///
/// # Safety
/// The strings are valid for `'a`.
pub(crate) unsafe fn strs<'a>(items: abi::Items<abi::Str>) -> Vec<&'a str> {
    // SAFETY: guaranteed by the caller.
    let items = unsafe { slice(items) };
    // SAFETY: as above.
    items
        .iter()
        .map(|s| unsafe { crate::text::str(*s) })
        .collect()
}

/// A list a record lends.
///
/// # Safety
/// `items` holds `len` valid elements for `'a` (or `len` is 0).
pub(crate) unsafe fn slice<'a, T>(items: abi::Items<T>) -> &'a [T] {
    if items.len == 0 || items.ptr.is_null() {
        return &[];
    }
    // SAFETY: guaranteed by the caller.
    unsafe { std::slice::from_raw_parts(items.ptr, items.len) }
}

/// A list a record lends for changes.
///
/// # Safety
/// `items` holds `len` valid elements for `'a` that nobody else uses (or `len` is 0).
pub(crate) unsafe fn slice_mut<'a, T>(items: abi::ItemsMut<T>) -> &'a mut [T] {
    if items.len == 0 || items.ptr.is_null() {
        return &mut [];
    }
    // SAFETY: guaranteed by the caller.
    unsafe { std::slice::from_raw_parts_mut(items.ptr, items.len) }
}

/// Replaces a text through a record's [`abi::TextOut`].
pub(crate) fn set_text(out: *const abi::TextOut, text: &crate::Text) {
    // SAFETY: the host's out record is valid during the handler, or null.
    if let Some(out) = unsafe { out.as_ref() } {
        let raw = text.raw();
        // SAFETY: the function takes its own state and the text for the call.
        unsafe { (out.set)(out.state, raw.text, raw.format) };
    }
}

/// Replaces a list of stacks through a record's [`abi::ItemsOut`].
pub(crate) fn set_items(out: *const abi::ItemsOut, items: &[abi::ItemStack]) {
    // SAFETY: the host's out record is valid during the handler, or null.
    if let Some(out) = unsafe { out.as_ref() } {
        // SAFETY: the function takes its own state and the handles for the call.
        unsafe { (out.set)(out.state, abi::Items::new(items)) };
    }
}

/// Bytes a record lends.
///
/// # Safety
/// The bytes are valid for `'a`.
pub(crate) unsafe fn slice_bytes<'a>(b: abi::Bytes) -> &'a [u8] {
    if b.len == 0 || b.ptr.is_null() {
        return &[];
    }
    // SAFETY: guaranteed by the caller.
    unsafe { std::slice::from_raw_parts(b.ptr, b.len) }
}
