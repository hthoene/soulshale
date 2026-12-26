//! Packets: listeners that observe, cancel or rewrite packets, sending packets, plugin channels
//! and transactions (a ping the client answers in order with its other packets).
//!
//! Bodies are raw (the id as a `VarInt`, then the fields) in the server's protocol version;
//! clients of other versions are translated behind the listeners. [`decode`] and [`encode`]
//! turn bodies into values with field names that stay the same across Minecraft versions, and
//! [`packets`] builds the common packets.

use std::ffi::c_void;

use soulshale_abi::network::{
    PacketEvent, PacketSpec, TransactionEvent, TransactionSpec, packet_direction, packet_place,
};
use soulshale_abi::{self as abi, Status, Uuid, status};

use crate::ctx::Ctx;
use crate::entry::{Handover, drop_box, guard, report};
use crate::error::Result;
use crate::nbt::Compound;
use crate::raw;

/// A packet a listener sees.
#[derive(Debug)]
pub struct Packet<'a> {
    raw: &'a mut PacketEvent,
}

impl Packet<'_> {
    /// Whether it goes to the client.
    pub fn is_clientbound(&self) -> bool {
        self.raw.direction == packet_direction::CLIENTBOUND
    }

    /// Its id.
    pub fn id(&self) -> i32 {
        self.raw.id
    }

    /// The player it goes to or comes from (nil before login and in a broadcast call).
    pub fn player(&self) -> Uuid {
        self.raw.player
    }

    /// The connection, unique in this server run (0 in a broadcast call).
    pub fn connection(&self) -> u64 {
        self.raw.connection
    }

    /// Whether this is one call for a packet sent to many players.
    pub fn is_broadcast(&self) -> bool {
        self.raw.flags & abi::network::packet_event::BROADCAST != 0
    }

    /// The body: the id as a `VarInt`, then the fields.
    pub fn body(&self) -> &[u8] {
        // SAFETY: the host's body is valid during the listener.
        unsafe { self.raw.body.as_slice() }
    }

    /// Whether it is cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.raw.cancelled != 0
    }

    /// Cancels it: a clientbound packet is not sent, a serverbound one not handled.
    pub fn cancel(&mut self) {
        self.raw.cancelled = 1;
    }

    fn out(&self) -> Result<&abi::network::PacketOut> {
        // SAFETY: the host's out record is valid during the listener, or null.
        unsafe { self.raw.out.as_ref() }.ok_or_else(|| {
            crate::Error::new(
                crate::ErrorCode::Unsupported,
                "this packet cannot be changed",
            )
        })
    }

    /// Replaces the body (not in monitors).
    pub fn set_body(&mut self, body: &[u8]) -> Result<()> {
        let out = self.out()?;
        // SAFETY: the function takes its own state and the bytes for the call.
        crate::error::check(unsafe { (out.set)(out.state, abi::Bytes::new(body)) })
    }

    /// Sends another packet to the same connection before or after this one.
    pub fn insert(&mut self, after: bool, body: &[u8]) -> Result<()> {
        let out = self.out()?;
        let place = if after {
            packet_place::AFTER
        } else {
            packet_place::BEFORE
        };
        // SAFETY: as above.
        crate::error::check(unsafe { (out.insert)(out.state, place, abi::Bytes::new(body)) })
    }

    /// The body as its value ([`decode`]).
    pub fn value(&self) -> Result<Compound> {
        decode(self.raw.state, self.is_clientbound(), self.body())
    }

    /// Replaces the body with a packet of the same id from its value ([`encode`]).
    pub fn set_value(&mut self, value: &Compound) -> Result<()> {
        let body = raw::network::encode(
            self.raw.state,
            self.raw.direction,
            self.raw.id,
            &value.to_bytes(),
            0,
        )?;
        self.set_body(&body)
    }

    /// Puts a transaction before or after this packet; its id.
    pub fn transaction(&mut self, after: bool) -> Result<i32> {
        let out = self.out()?;
        let place = if after {
            packet_place::AFTER
        } else {
            packet_place::BEFORE
        };
        let mut id = 0;
        // SAFETY: as above.
        crate::error::check(unsafe { (out.transaction)(out.state, place, &raw mut id) })?;
        Ok(id)
    }
}

/// A packet listener being built.
#[derive(Debug)]
#[must_use = "a listener does nothing until `handle` registers it"]
pub struct Listen {
    spec_direction: u32,
    state: u32,
    id: i32,
    priority: i32,
    flags: u32,
    filter: Vec<u8>,
}

/// Listens to packets of one id (or every id with [`abi::network::packet_id::ANY`]) in one
/// direction and connection state ([`abi::network::packet_state`]).
pub fn listen(clientbound: bool, state: u32, id: i32) -> Listen {
    Listen {
        spec_direction: if clientbound {
            packet_direction::CLIENTBOUND
        } else {
            packet_direction::SERVERBOUND
        },
        state,
        id,
        priority: abi::priority::NORMAL,
        flags: 0,
        filter: Vec::new(),
    }
}

/// The id of a packet by its name in the server's protocol (`minecraft:system_chat`).
pub fn packet_id(state: u32, clientbound: bool, name: &str) -> Result<i32> {
    let direction = if clientbound {
        packet_direction::CLIENTBOUND
    } else {
        packet_direction::SERVERBOUND
    };
    raw::network::packet_id(state, direction, name)
}

fn direction(clientbound: bool) -> u32 {
    if clientbound {
        packet_direction::CLIENTBOUND
    } else {
        packet_direction::SERVERBOUND
    }
}

/// A packet body (`id` + fields) of a state ([`abi::network::packet_state`]) as its value: a
/// compound with one entry per field, named as in the server's protocol definition and the same
/// across Minecraft versions. Works anywhere, also in listeners; costs only when called.
pub fn decode(state: u32, clientbound: bool, body: &[u8]) -> Result<Compound> {
    let bytes = raw::network::decode(state, direction(clientbound), body, 0)?;
    Compound::from_bytes(&bytes)
}

/// The body of the packet `name` (`minecraft:set_title_text`) from its value, checked with the
/// server's own decoder.
pub fn encode(state: u32, clientbound: bool, name: &str, value: &Compound) -> Result<Vec<u8>> {
    let id = packet_id(state, clientbound, name)?;
    raw::network::encode(state, direction(clientbound), id, &value.to_bytes(), 0)
}

type Listener = dyn Fn(&mut Packet<'_>) -> Result<()> + Send + Sync;

unsafe extern "C" fn run_listener(
    user: *mut c_void,
    _ctx: abi::Ctx,
    event: *mut PacketEvent,
) -> Status {
    guard(|| {
        // SAFETY: `user` is the listener; the event is valid and exclusive for the call.
        let (f, event) = unsafe { (&*user.cast::<Box<Listener>>(), event.as_mut()) };
        let Some(raw) = event else {
            return status::INVALID_ARGUMENT;
        };
        report("a packet listener", Some(f(&mut Packet { raw })))
    })
}

impl Listen {
    /// Sets the priority.
    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Receives a packet sent to many players once, before it is encoded per player.
    pub fn broadcast(mut self) -> Self {
        self.flags |= abi::network::packet_listen::BROADCAST;
        self
    }

    /// Skips cancelled packets.
    pub fn ignore_cancelled(mut self) -> Self {
        self.flags |= abi::network::packet_listen::IGNORE_CANCELLED;
        self
    }

    /// Only sees packets whose body contains `bytes` (as the listener would see it: after the
    /// replacements of earlier listeners), e.g. a string tag named `translate`; the server tests
    /// that before it calls the plugin, so other packets cost the plugin nothing. At most
    /// [`abi::network::network_limits::MAX_FILTER`] bytes (`soulshale.network` 1.6).
    pub fn filter(mut self, bytes: &[u8]) -> Self {
        self.filter = bytes.to_vec();
        self
    }

    /// Registers the listener. It runs on the connection's network thread, without the
    /// plugin's state and without a world; keep it short.
    pub fn handle(
        self,
        f: impl Fn(&mut Packet<'_>) -> Result<()> + Send + Sync + 'static,
    ) -> Result<u64> {
        let user: Handover<Box<Listener>> = Handover::new(Box::new(f));
        let spec = PacketSpec {
            size: soulshale_abi::size_of::<PacketSpec>(),
            direction: self.spec_direction,
            state: self.state,
            id: self.id,
            priority: self.priority,
            flags: self.flags | abi::network::packet_listen::CONCURRENT,
            run: run_listener,
            drop: Some(drop_box::<Box<Listener>>),
            user: user.user(),
            filter: abi::Bytes::new(&self.filter),
        };
        // SAFETY: the functions match `user`, which stays valid until the host drops it.
        user.settle(unsafe { raw::network::subscribe(&spec) })
    }
}

/// Sends a packet body to a player (`flags` from [`abi::network::packet_send`]).
pub fn send(player: Uuid, body: &[u8], flags: u32) -> Result<()> {
    raw::network::send(player, body, flags)
}

/// Handles a packet body as if the player had sent it.
pub fn receive(player: Uuid, body: &[u8], flags: u32) -> Result<()> {
    raw::network::receive(player, body, flags)
}

/// The server's protocol version.
pub fn protocol_version() -> Result<i32> {
    raw::network::protocol_version()
}

type TransactionHandler = dyn Fn(&Ctx<'_>, &TransactionEvent) -> Result<()> + Send + Sync;

unsafe extern "C" fn run_transaction(
    user: *mut c_void,
    ctx: abi::Ctx,
    event: *const TransactionEvent,
) -> Status {
    guard(|| {
        // SAFETY: `user` is the handler; the event is valid for the call.
        let (f, event) = unsafe { (&*user.cast::<Box<TransactionHandler>>(), event.as_ref()) };
        let Some(event) = event else {
            return status::INVALID_ARGUMENT;
        };
        let ctx = Ctx::new(ctx);
        report("a transaction handler", Some(f(&ctx, event)))
    })
}

/// Registers a handler for answered transactions; it runs on the network thread that reads
/// the answer, in order with the client's other packets.
pub fn on_transaction(
    f: impl Fn(&Ctx<'_>, &TransactionEvent) -> Result<()> + Send + Sync + 'static,
) -> Result<u64> {
    let user: Handover<Box<TransactionHandler>> = Handover::new(Box::new(f));
    let spec = TransactionSpec {
        size: soulshale_abi::size_of::<TransactionSpec>(),
        run: run_transaction,
        drop: Some(drop_box::<Box<TransactionHandler>>),
        user: user.user(),
    };
    // SAFETY: the functions match `user`, which stays valid until the host drops it.
    user.settle(unsafe { raw::network::subscribe_transactions(&spec) })
}

/// A connection to the game port a handler took ([`on_http`]), usable from any thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HttpConnection(pub u64);

impl HttpConnection {
    /// Sends bytes, in the order of the calls. Fails with
    /// [`ErrorCode::Limit`](crate::ErrorCode::Limit) while too much is buffered
    /// ([`abi::network::http_limits::MAX_BUFFERED`]; `WRITABLE` follows) and with
    /// [`ErrorCode::NotFound`](crate::ErrorCode::NotFound) once it is closed.
    pub fn write(self, data: &[u8]) -> Result<()> {
        raw::network::http_write(self.0, data)
    }

    /// Closes it once everything written is sent.
    pub fn close(self) -> Result<()> {
        raw::network::http_close(self.0)
    }
}

/// What an HTTP handler sees ([`on_http`]).
#[derive(Clone, Copy, Debug)]
pub struct HttpEvent<'a> {
    kind: u32,
    connection: u64,
    address: abi::Str,
    data: abi::Bytes,
    flags: u32,
    _call: std::marker::PhantomData<&'a abi::network::HttpEvent>,
}

impl HttpEvent<'_> {
    /// Copies the record of a call. A server before `soulshale.network` 1.8 gives a shorter one,
    /// so no reference to the whole record is made.
    ///
    /// # Safety
    ///
    /// `raw` points to a record as long as its `size` says that is valid for `'_`.
    unsafe fn read(raw: *const abi::network::HttpEvent) -> Self {
        const FLAGS_END: usize = std::mem::offset_of!(abi::network::HttpEvent, flags) + 4;
        // SAFETY: the caller's; every server has the fields before `flags`, and `flags` is only
        // read when the record is long enough.
        unsafe {
            let known = usize::try_from((*raw).size).is_ok_and(|size| size >= FLAGS_END);
            Self {
                kind: (*raw).kind,
                connection: (*raw).connection,
                address: (*raw).address,
                data: (*raw).data,
                flags: if known { (*raw).flags } else { 0 },
                _call: std::marker::PhantomData,
            }
        }
    }

    /// What happened ([`abi::network::http_event`]).
    pub fn kind(&self) -> u32 {
        self.kind
    }

    /// The connection.
    pub fn connection(&self) -> HttpConnection {
        HttpConnection(self.connection)
    }

    /// The remote address.
    pub fn address(&self) -> &str {
        // SAFETY: the host's string is valid during the handler.
        unsafe { crate::text::str(self.address) }
    }

    /// `REQUEST`: the head (request line and headers with the empty line); `DATA`: the bytes;
    /// else empty.
    pub fn data(&self) -> &[u8] {
        // SAFETY: the host's bytes are valid during the handler.
        unsafe { self.data.as_slice() }
    }

    /// Whether the connection is encrypted (HTTPS); always `false` on a server before
    /// `soulshale.network` 1.8, which has none.
    pub fn is_tls(&self) -> bool {
        self.flags & abi::network::http_event_flag::TLS != 0
    }
}

type HttpHandler = dyn Fn(&HttpEvent<'_>) -> Result<bool> + Send + Sync;

unsafe extern "C" fn run_http(
    user: *mut c_void,
    _ctx: abi::Ctx,
    event: *const abi::network::HttpEvent,
) -> Status {
    guard(|| {
        if event.is_null() {
            return status::INVALID_ARGUMENT;
        }
        // SAFETY: `user` is the handler; the event is valid for the call.
        let (f, event) = unsafe { (&*user.cast::<Box<HttpHandler>>(), HttpEvent::read(event)) };
        match f(&event) {
            Ok(true) => status::OK,
            Ok(false) => status::DENIED,
            Err(e) => {
                report("an HTTP handler", Some(Err(e)));
                status::ERROR
            }
        }
    })
}

/// Answers HTTP requests on the game port (a plugin that serves its resource pack there); the
/// handler's number, for [`raw::network::unsubscribe_http`]. For a `REQUEST`, `Ok(true)` takes
/// the connection; `Ok(false)` or an error leaves it to the next handler. The answer to the other
/// events is not used. It runs on network threads, for several connections at once and without the
/// plugin's state, and may block.
///
/// ```no_run
/// # use soulshale_plugin::{abi::network::http_event, network, prelude::*};
/// # fn f() -> Result<()> {
/// network::on_http(|e| {
///     if e.kind() != http_event::REQUEST || !e.data().starts_with(b"GET /hello ") {
///         return Ok(false);
///     }
///     e.connection().write(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nHi")?;
///     e.connection().close()?;
///     Ok(true)
/// })?;
/// # Ok(()) }
/// ```
pub fn on_http(f: impl Fn(&HttpEvent<'_>) -> Result<bool> + Send + Sync + 'static) -> Result<u64> {
    let user: Handover<Box<HttpHandler>> = Handover::new(Box::new(f));
    let spec = abi::network::HttpSpec {
        size: soulshale_abi::size_of::<abi::network::HttpSpec>(),
        run: run_http,
        drop: Some(drop_box::<Box<HttpHandler>>),
        user: user.user(),
    };
    // SAFETY: the functions match `user`, which stays valid until the host drops it.
    user.settle(unsafe { raw::network::subscribe_http(&spec) })
}

/// Sends a player a transaction now; its id.
pub fn send_transaction(player: Uuid) -> Result<i32> {
    raw::network::send_transaction(player)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_without_flags_is_not_read_past_its_end() {
        const FLAGS: usize = std::mem::offset_of!(abi::network::HttpEvent, flags);
        let event = |size: usize| abi::network::HttpEvent {
            size: u32::try_from(size).unwrap(),
            kind: abi::network::http_event::REQUEST,
            connection: 7,
            address: abi::Str::new("192.0.2.1:5"),
            data: abi::Bytes::new(b"GET /"),
            flags: abi::network::http_event_flag::TLS,
        };
        let new = event(std::mem::size_of::<abi::network::HttpEvent>());
        // What a server before 1.8 gives: the record ends before `flags`.
        let short = event(FLAGS);
        let mut old = Box::new([0u64; FLAGS / 8]);
        // SAFETY: `new` is a whole record; `short` and `old` are at least `FLAGS` bytes long and
        // aligned to 8, and `old` says that it is no longer.
        let (new, old) = unsafe {
            let from = (&raw const short).cast::<u64>();
            std::ptr::copy_nonoverlapping(from, old.as_mut_ptr(), FLAGS / 8);
            (
                HttpEvent::read(&raw const new),
                HttpEvent::read(old.as_ptr().cast()),
            )
        };
        assert!(new.is_tls());
        assert!(!old.is_tls());
        assert_eq!((old.kind(), old.connection().0), (0, 7));
        assert_eq!((old.address(), old.data()), ("192.0.2.1:5", &b"GET /"[..]));
    }
}
