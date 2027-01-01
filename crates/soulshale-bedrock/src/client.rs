//! A headless Bedrock client for tests and tools: RakNet handshake, offline login, encryption,
//! resource pack handshake, then raw packets. It speaks only what the frontend needs.

use p384::elliptic_curve::Generate;
use sha2::Digest;
use soulshale_platform::time::Duration;
use std::collections::VecDeque;
use std::net::SocketAddr;

use soulshale_platform::net::UdpSocket;

use crate::batch::{self, Codec};
use crate::io::{self, Reader};
use crate::login;
use crate::packets::{self as bp, id};
use crate::raknet::{self, RakConn, Reliability};
use crate::version::Version;

pub use crate::packets::AuthInput;
pub use crate::packets::id as packet_id;
pub use crate::packets::input as input_flag;

/// A client trusts the server it chose, and the game's own client has no such limits: lost
/// datagrams leave many split messages open at once.
const LIMITS: raknet::Limits = raknet::Limits {
    max_message: 64 << 20,
    max_split_parts: 1 << 16,
    max_concurrent_splits: 1 << 16,
    max_out_of_order: 1 << 16,
    max_buffered: 256 << 20,
    max_datagrams_per_second: u32::MAX,
    reliable_window: 1 << 16,
    max_send_queue: 32 << 20,
};

/// A connected client.
#[derive(Debug)]
pub struct Client {
    socket: UdpSocket,
    server: SocketAddr,
    rak: RakConn,
    codec: Codec,
    version: &'static Version,
    inbox: VecDeque<(u32, Vec<u8>)>,
    bytes: (u64, u64),
    /// The resource packs of the server, downloaded during the login.
    pub packs: Vec<Vec<u8>>,
}

fn err<T>(e: impl std::fmt::Display) -> Result<T, String> {
    Err(e.to_string())
}

impl Client {
    /// Connects with the newest supported version (see [`Client::connect_as`]).
    pub async fn connect(server: SocketAddr, xuid: &str, gamertag: &str) -> Result<Self, String> {
        Self::connect_as(server, xuid, gamertag, Version::latest()).await
    }

    /// Connects as a client of `version` and logs in offline as `gamertag` with `xuid`; returns
    /// after the resource pack handshake, before `start_game`.
    pub async fn connect_as(
        server: SocketAddr,
        xuid: &str,
        gamertag: &str,
        version: &'static Version,
    ) -> Result<Self, String> {
        let any = SocketAddr::from(([0, 0, 0, 0], 0));
        Self::connect_from(any, server, xuid, gamertag, version).await
    }

    /// [`Client::connect_as`] from the local address `local`.
    pub async fn connect_from(
        local: SocketAddr,
        server: SocketAddr,
        xuid: &str,
        gamertag: &str,
        version: &'static Version,
    ) -> Result<Self, String> {
        let socket = soulshale_platform::net::bind_udp(local)
            .await
            .map_err(|e| e.to_string())?;
        let mtu: u16 = 1400;
        let guid: i64 = -12345;
        // Open connection request 1, padded to the MTU.
        let mut req1 = vec![raknet::id::OPEN_CONNECTION_REQUEST_1];
        req1.extend_from_slice(&raknet::MAGIC);
        req1.push(raknet::PROTOCOL);
        req1.resize(usize::from(mtu).saturating_sub(raknet::UDP_OVERHEAD), 0);
        let reply1 = ask(&socket, server, &req1, raknet::id::OPEN_CONNECTION_REPLY_1).await?;
        let mut r = Reader::new(reply1.get(1..).unwrap_or_default());
        r.take(16 + 8).map_err(|e| e.to_string())?;
        let security = r.bool().map_err(|e| e.to_string())?;
        let cookie = if security {
            r.u32().map_err(|e| e.to_string())?.swap_bytes()
        } else {
            0
        };
        let mtu = u16::from_be_bytes(r.array().map_err(|e| e.to_string())?);
        // Request 2 with the cookie.
        let mut req2 = vec![raknet::id::OPEN_CONNECTION_REQUEST_2];
        req2.extend_from_slice(&raknet::MAGIC);
        req2.extend_from_slice(&cookie.to_be_bytes());
        req2.push(0);
        raknet::write_address(&mut req2, server);
        req2.extend_from_slice(&mtu.to_be_bytes());
        req2.extend_from_slice(&guid.to_be_bytes());
        ask(&socket, server, &req2, raknet::id::OPEN_CONNECTION_REPLY_2).await?;

        let now = soulshale_platform::time::now();
        let mut rak = RakConn::new(server, mtu, LIMITS, now);
        let mut request = vec![raknet::id::CONNECTION_REQUEST];
        request.extend_from_slice(&guid.to_be_bytes());
        request.extend_from_slice(&0i64.to_be_bytes());
        request.push(0);
        rak.send(request, Reliability::ReliableOrdered);
        let mut incoming = vec![raknet::id::NEW_INCOMING_CONNECTION];
        raknet::write_address(&mut incoming, server);
        for _ in 0..20 {
            raknet::write_address(&mut incoming, SocketAddr::from(([0, 0, 0, 0], 0)));
        }
        incoming.extend_from_slice(&[0; 16]);
        rak.send(incoming, Reliability::ReliableOrdered);

        let mut client = Self {
            socket,
            server,
            rak,
            codec: Codec::new(0, 6, 8 << 20, 4096),
            version,
            inbox: VecDeque::new(),
            bytes: (0, 0),
            packs: Vec::new(),
        };
        client
            .send(
                id::REQUEST_NETWORK_SETTINGS,
                &version.protocol.to_be_bytes(),
            )
            .await?;
        client.recv(id::NETWORK_SETTINGS).await?;
        client.codec.enable_compression();

        let secret = <p384::SecretKey as Generate>::generate();
        let mut login = version.protocol.to_be_bytes().to_vec();
        io::write_bytes(&mut login, &login::offline_request(&secret, xuid, gamertag));
        client.send(id::LOGIN, &login).await?;
        let hs = client.recv(id::SERVER_TO_CLIENT_HANDSHAKE).await?;
        let jwt = Reader::new(&hs)
            .string("jwt", 1 << 16)
            .map_err(|e| e.to_string())?
            .to_owned();
        let key = login::client_key_from_handshake(&jwt, &secret).map_err(|e| e.0)?;
        client.codec.enable_encryption(key);
        client.send(id::CLIENT_TO_SERVER_HANDSHAKE, &[]).await?;
        let status = client.recv(id::PLAY_STATUS).await?;
        if status != bp::play_status(bp::status::LOGIN_SUCCESS) {
            return err("login failed");
        }
        client.rak.logged_in();
        let info = client.recv(id::RESOURCE_PACKS_INFO).await?;
        let offered = read_offered_packs(&info).map_err(|e| e.to_string())?;
        if !offered.is_empty() {
            client.download_packs(&offered).await?;
        }
        client
            .send(id::RESOURCE_PACK_CLIENT_RESPONSE, &pack_response(2))
            .await?;
        client.recv(id::RESOURCE_PACK_STACK).await?;
        client
            .send(id::RESOURCE_PACK_CLIENT_RESPONSE, &pack_response(3))
            .await?;
        Ok(client)
    }

    /// Downloads the packs `names`, asking for all chunks of a pack at once.
    async fn download_packs(&mut self, names: &[String]) -> Result<(), String> {
        let mut response = pack_response(1);
        io::write_len(&mut response, names.len());
        for name in names {
            io::write_str(&mut response, name);
        }
        self.send(id::RESOURCE_PACK_CLIENT_RESPONSE, &response)
            .await?;
        for _ in names {
            let info = self.recv(id::RESOURCE_PACK_DATA_INFO).await?;
            let (name, chunks, hash) = read_pack_data_info(&info).map_err(|e| e.to_string())?;
            for index in 0..chunks {
                let mut request = Vec::new();
                io::write_str(&mut request, &name);
                request.extend_from_slice(&index.to_le_bytes());
                self.send(id::RESOURCE_PACK_CHUNK_REQUEST, &request).await?;
            }
            let mut pack = Vec::new();
            for index in 0..chunks {
                let chunk = self.recv(id::RESOURCE_PACK_CHUNK_DATA).await?;
                let mut r = Reader::new(&chunk);
                let of = r.string("name", 256).map_err(|e| e.to_string())?;
                let at = r.u32().map_err(|e| e.to_string())?;
                let offset = r.array().map(u64::from_le_bytes);
                let offset = offset.map_err(|e| e.to_string())?;
                if of != name || at != index || usize::try_from(offset) != Ok(pack.len()) {
                    return err(format!("chunk {at} of {of} instead of {index} of {name}"));
                }
                pack.extend_from_slice(r.bytes("chunk", 8 << 20).map_err(|e| e.to_string())?);
            }
            if sha2::Sha256::digest(&pack)[..] != hash {
                return err(format!("{name} does not have the announced hash"));
            }
            self.packs.push(pack);
        }
        Ok(())
    }

    /// The version the client speaks.
    pub fn version(&self) -> &'static Version {
        self.version
    }

    /// Bytes of the datagrams received and sent since the RakNet handshake.
    pub fn bytes(&self) -> (u64, u64) {
        self.bytes
    }

    /// Sends one packet.
    #[allow(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "async like the rest of the client API, so callers stay the same when it awaits"
    )]
    pub async fn send(&mut self, packet: u32, body: &[u8]) -> Result<(), String> {
        let mut plain = Vec::new();
        batch::push_packet(&mut plain, packet, body);
        let payload = self.codec.encode(&plain);
        self.rak.send_game(&payload);
        self.flush();
        Ok(())
    }

    fn flush(&mut self) {
        let (socket, server, sent) = (&self.socket, self.server, &mut self.bytes.1);
        self.rak.flush(soulshale_platform::time::now(), |d| {
            *sent = sent.saturating_add(u64::try_from(d.len()).unwrap_or(0));
            let _ = socket.try_send_to(d, server);
        });
    }

    /// The next packet of any id (with a timeout).
    pub async fn next(&mut self, timeout: Duration) -> Result<(u32, Vec<u8>), String> {
        let deadline = soulshale_platform::time::now()
            .checked_add(timeout)
            .unwrap_or_else(soulshale_platform::time::now);
        let mut buf = vec![0u8; 2048];
        loop {
            if let Some(p) = self.inbox.pop_front() {
                return Ok(p);
            }
            let left = deadline.saturating_duration_since(soulshale_platform::time::now());
            if left.is_zero() {
                return err("timed out");
            }
            let wait = left.min(Duration::from_millis(10));
            match tokio::time::timeout(wait, self.socket.recv_from(&mut buf)).await {
                Ok(Ok((n, _))) => {
                    let got = u64::try_from(n).unwrap_or(0);
                    self.bytes.0 = self.bytes.0.saturating_add(got);
                    let received = self
                        .rak
                        .receive(
                            buf.get(..n).unwrap_or_default(),
                            soulshale_platform::time::now(),
                        )
                        .map_err(|e| e.to_string())?;
                    if received.disconnected {
                        return err("disconnected");
                    }
                    for game in received.game {
                        let mut packets = Vec::new();
                        self.codec
                            .decode(game, &mut packets, usize::MAX)
                            .map_err(|e| e.to_string())?;
                        for p in packets {
                            let (pid, body) = batch::split_packet(&p).map_err(|e| e.to_string())?;
                            if pid == id::DISCONNECT {
                                let mut r = Reader::new(body);
                                let _ = r.vari32();
                                let _ = r.varu32();
                                let msg = r.string("message", 4096).unwrap_or_default();
                                return Err(format!("disconnected: {msg}"));
                            }
                            self.inbox.push_back((pid, body.to_vec()));
                        }
                    }
                }
                Ok(Err(e)) => return err(e),
                Err(_) => {}
            }
            self.flush();
        }
    }

    /// Receives until a packet with id `packet` arrives; earlier packets are dropped.
    pub async fn recv(&mut self, packet: u32) -> Result<Vec<u8>, String> {
        loop {
            let (pid, body) = self.next(Duration::from_secs(20)).await?;
            if pid == packet {
                return Ok(body);
            }
        }
    }
}

/// The names (`<uuid>_<version>`) of the packs in `resource_packs_info`.
fn read_offered_packs(info: &[u8]) -> io::Result<Vec<String>> {
    let uuid = |r: &mut Reader<'_>| -> io::Result<u128> {
        let [hi, lo] = [r.array()?, r.array()?].map(u64::from_le_bytes);
        Ok(u128::from(hi).wrapping_shl(64) | u128::from(lo))
    };
    let mut r = Reader::new(info);
    r.take(4)?;
    uuid(&mut r)?;
    r.string("world template", 256)?;
    (0..r.len("packs", 1024)?)
        .map(|_| {
            let id = soulshale_protocol::types::Uuid(uuid(&mut r)?);
            let name = format!("{id}_{}", r.string("version", 256)?);
            r.take(8)?;
            for _ in 0..3 {
                r.string("key, subpack, identity", 256)?;
            }
            r.take(3)?;
            r.string("download address", 1024)?;
            Ok(name)
        })
        .collect()
}

/// Name, number of chunks and SHA-256 of a `resource_pack_data_info`.
fn read_pack_data_info(info: &[u8]) -> io::Result<(String, u32, Vec<u8>)> {
    let mut r = Reader::new(info);
    let name = r.string("name", 256)?.to_owned();
    r.u32()?;
    let chunks = r.u32()?;
    r.take(8)?;
    Ok((name, chunks, r.bytes("hash", 64)?.to_vec()))
}

fn pack_response(code: u32) -> Vec<u8> {
    let mut out = Vec::new();
    io::write_varu32(&mut out, code);
    io::write_str(&mut out, "");
    out
}

/// Sends a handshake request until the answer `kind` comes, like the game: datagrams get lost.
async fn ask(
    socket: &UdpSocket,
    server: SocketAddr,
    request: &[u8],
    kind: u8,
) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; 2048];
    for _ in 0..10 {
        socket
            .send_to(request, server)
            .await
            .map_err(|e| e.to_string())?;
        let answer = async {
            loop {
                let (n, _) = socket.recv_from(&mut buf).await?;
                if buf.first() == Some(&kind) {
                    return std::io::Result::Ok(n);
                }
            }
        };
        if let Ok(n) = tokio::time::timeout(Duration::from_millis(500), answer).await {
            let n = n.map_err(|e| e.to_string())?;
            return Ok(buf.get(..n).unwrap_or_default().to_vec());
        }
    }
    err("RakNet handshake timed out")
}

/// Reads `start_game`'s leading fields: unique id and eye position.
pub fn read_start_game(body: &[u8]) -> Result<(i64, [f32; 3]), String> {
    let mut r = Reader::new(body);
    let unique = r.vari64().map_err(|e| e.to_string())?;
    r.varu64().map_err(|e| e.to_string())?;
    r.vari32().map_err(|e| e.to_string())?;
    Ok((unique, r.vec3().map_err(|e| e.to_string())?))
}

/// Encodes `player_auth_input`.
pub fn auth_input(i: &AuthInput, v: &Version) -> Vec<u8> {
    bp::write_auth_input(i, v, &[])
}

/// Encodes a chat `text`.
pub fn chat(source: &str, message: &str) -> Vec<u8> {
    let mut out = vec![0, 1, 1];
    io::write_str(&mut out, source);
    io::write_str(&mut out, message);
    io::write_str(&mut out, "");
    io::write_str(&mut out, "");
    out.push(0);
    out
}

/// Reads the chunk position of a `level_chunk`.
pub fn read_level_chunk(body: &[u8]) -> Option<(i32, i32)> {
    let mut r = Reader::new(body);
    Some((r.vari32().ok()?, r.vari32().ok()?))
}

/// Encodes `request_chunk_radius`.
pub fn request_chunk_radius(radius: u8) -> Vec<u8> {
    let mut out = Vec::new();
    io::write_vari32(&mut out, i32::from(radius));
    out.push(radius);
    out
}

/// Encodes `set_local_player_as_initialized` of the player with this runtime id.
pub fn initialized(runtime: u64) -> Vec<u8> {
    let mut out = Vec::new();
    io::write_varu64(&mut out, runtime);
    out
}

/// Reads the message of a `text` packet of type raw.
pub fn read_text(body: &[u8]) -> Option<String> {
    let mut r = Reader::new(body);
    r.take(3).ok()?;
    Some(r.string("message", 1 << 16).ok()?.to_owned())
}

/// Reads `add_player`: UUID-less name and eye position.
pub fn read_add_player(body: &[u8]) -> Option<(String, [f32; 3])> {
    let mut r = Reader::new(body);
    r.take(16).ok()?;
    let name = r.string("name", 64).ok()?.to_owned();
    r.varu64().ok()?;
    r.string("chat id", 64).ok()?;
    Some((name, r.vec3().ok()?))
}

/// Reads `move_player`: runtime id and eye position.
pub fn read_move_player(body: &[u8]) -> Option<(u64, [f32; 3])> {
    let mut r = Reader::new(body);
    let rid = r.varu64().ok()?;
    Some((rid, r.vec3().ok()?))
}

pub use crate::packets::{action as block_action, container};

/// Encodes `player_auth_input` with block actions (action, position, face).
pub fn auth_input_with_blocks(
    i: &AuthInput,
    v: &Version,
    actions: &[(i32, [i32; 3], i32)],
) -> Vec<u8> {
    bp::write_auth_input(i, v, actions)
}

/// Encodes `player_auth_input` with block actions and the item interaction of a break: the
/// block at `pos` the client sees (`block`, a Bedrock runtime id) is broken.
pub fn auth_input_breaking(
    i: &AuthInput,
    v: &Version,
    actions: &[(i32, [i32; 3], i32)],
    pos: [i32; 3],
    block: u32,
) -> Vec<u8> {
    bp::write_auth_input_with(i, v, actions, Some((2, pos, 1, 0, [0.5; 3], block)))
}

/// Bedrock runtime id of a Java block state.
pub fn block_runtime_id(v: &Version, java_state: u16) -> u32 {
    u32::from(v.palette.blocks().entry(u32::from(java_state)) & !crate::data::WATERLOGGED)
}

/// The start of `inventory_transaction` of a kind (2: use item, 4: release item).
fn transaction(v: &Version, kind: u32) -> Vec<u8> {
    let mut out = Vec::new();
    io::write_vari32(&mut out, 0); // legacy request id
    out.push(0); // no legacy slots
    if v.before_26_50() {
        out.push(1);
    }
    io::write_varu32(&mut out, kind);
    if v.before_26_50() {
        out.push(1);
    }
    io::write_varu32(&mut out, 0); // no actions
    out
}

/// Encodes `inventory_transaction`: use the held item on a block face.
pub fn use_item_on(v: &Version, pos: [i32; 3], face: u8, hotbar: i32, click: [f32; 3]) -> Vec<u8> {
    let mut out = transaction(v, 2);
    bp::write_use_item(&mut out, v, (0, pos, face, hotbar, click, 0));
    out
}

/// Encodes `inventory_transaction`: use the held item in the air, with a click or because the
/// button is still held (`repeat`); `loaded`: the client sees a loaded crossbow in its hand.
pub fn use_item(v: &Version, hotbar: i32, repeat: bool, loaded: bool) -> Vec<u8> {
    let mut held = vec![1, 0, 1, 0]; // some item, one of it
    held.extend_from_slice(&[0, 0, 0]); // metadata, no stack id, no block
    let user: &[u8] = if loaded { b"chargedItem" } else { b"" };
    io::write_bytes(&mut held, user);
    let mut out = transaction(v, 2);
    bp::write_use_item_with(
        &mut out,
        v,
        (1, [0; 3], 255, hotbar, [0.0; 3], 0),
        if repeat { 2 } else { 1 },
        &held,
    );
    out
}

/// An item stack request action of the test client: (container, slot) pairs.
#[derive(Debug, Clone, Copy)]
pub enum RequestAction {
    CraftCreative(u32),
    Take(u8, (u8, u8), (u8, u8)),
    Place(u8, (u8, u8), (u8, u8)),
    Drop(u8, (u8, u8)),
}

fn write_slot(out: &mut Vec<u8>, (container, slot): (u8, u8)) {
    out.push(container);
    out.push(0);
    out.push(slot);
    out.extend_from_slice(&0i32.to_le_bytes());
}

/// Encodes `item_stack_request` with one request.
pub fn stack_request(request: i32, actions: &[RequestAction]) -> Vec<u8> {
    let mut out = Vec::new();
    io::write_varu32(&mut out, 1);
    io::write_vari32(&mut out, request);
    io::write_len(&mut out, actions.len());
    for a in actions {
        match *a {
            RequestAction::CraftCreative(net) => {
                out.extend_from_slice(&[12, 14]);
                io::write_varu32(&mut out, net);
                out.push(1);
            }
            RequestAction::Take(n, src, dst) | RequestAction::Place(n, src, dst) => {
                let kind = u8::from(!matches!(a, RequestAction::Take(..)));
                out.extend_from_slice(&[kind, kind, n]);
                write_slot(&mut out, src);
                write_slot(&mut out, dst);
            }
            RequestAction::Drop(n, src) => {
                out.extend_from_slice(&[3, 3, n]);
                write_slot(&mut out, src);
                out.push(0);
            }
        }
    }
    io::write_varu32(&mut out, 0);
    out.extend_from_slice(&0i32.to_le_bytes());
    out
}

/// Reads the first response of `item_stack_response`: request id and whether it succeeded.
pub fn read_stack_response(body: &[u8]) -> Option<(i32, bool)> {
    let mut r = Reader::new(body);
    if r.len("responses", 64).ok()? == 0 {
        return None;
    }
    let status = r.u8().ok()?;
    Some((r.vari32().ok()?, status == 0))
}

/// Reads `update_block`: position, runtime id and layer.
pub fn read_update_block(body: &[u8]) -> Option<([i32; 3], u32, u32)> {
    let mut r = Reader::new(body);
    let pos = [r.vari32().ok()?, r.vari32().ok()?, r.vari32().ok()?];
    let rid = r.varu32().ok()?;
    r.varu32().ok()?;
    Some((pos, rid, r.varu32().ok()?))
}

/// Reads `level_event`: the event, the block of its position and its data.
pub fn read_level_event(body: &[u8]) -> Option<(i32, [i32; 3], i32)> {
    let mut r = Reader::new(body);
    let event = r.vari32().ok()?;
    let pos = r.vec3().ok()?.map(|v| crate::num::floor_i32(f64::from(v)));
    Some((event, pos, r.vari32().ok()?))
}

/// Bedrock runtime id of air.
pub fn air_runtime_id(v: &Version) -> u32 {
    v.palette.blocks().air
}

/// The creative item network id of a Java item.
pub fn creative_net_id(v: &Version, java_item: &str) -> Option<u32> {
    let item = soulshale_data::item::ItemId::by_name(java_item)?.0;
    let items = v.palette.items();
    let none = crate::items::Enchantments::default();
    (1..4096u32).find(|&n| items.creative(n, &none).is_some_and(|s| s.item == item))
}
