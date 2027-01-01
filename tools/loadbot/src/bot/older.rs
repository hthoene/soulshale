//! Bots of an older Minecraft version (`--versions`): the server's multi-version layer translates
//! for them. They speak their version as far as a bot needs it: the login, the configuration,
//! movement and what the server waits for.

use std::sync::Arc;

use soulshale_multiversion::{Accepted, packet_ids};
use soulshale_protocol::codec::{Encode, Reader, write_varint};
use soulshale_protocol::packets::configuration::serverbound::ClientInformation;
use soulshale_protocol::packets::handshake::{Intent, Intention};
use soulshale_protocol::packets::play::clientbound::{PlayerPosition, PositionMoveRotation};
use soulshale_protocol::types::{Uuid, Vec3};
use soulshale_protocol::{State, ids};

use super::{BotResult, Conn, Ground};

/// 1.20.2: a configuration phase.
const V1_20_2: i32 = 764;
/// 1.21.2: the particle status of a client, teleports with a velocity.
const V1_21_2: i32 = 768;
/// 1.21.5: heightmaps as a list instead of NBT.
const V1_21_5: i32 = 770;
/// 26.2: the last version that answers a teleport with its id only and has the old login.
const V26_2: i32 = 776;
/// 26.3: the last version with the old login.
const V26_3: i32 = 777;

/// The `login` packets before 26.4, by id.
mod login {
    pub(super) const DISCONNECT: i32 = 0;
    pub(super) const ENCRYPTION: i32 = 1;
    pub(super) const FINISHED: i32 = 2;
    pub(super) const COMPRESSION: i32 = 3;
    pub(super) const HELLO: i32 = 0;
    pub(super) const ACKNOWLEDGED: i32 = 3;
}

/// What a bot of one older version does differently.
#[derive(Debug)]
pub struct Older {
    protocol: i32,
    /// Ids of the newest version by this version's id (clientbound).
    configuration_in: Vec<Option<i32>>,
    play_in: Vec<Option<i32>>,
    /// Ids of this version by the newest version's id.
    play_ids: Vec<Option<i32>>,
    configuration_out: Vec<Option<i32>>,
    play_out: Vec<Option<i32>>,
}

/// The versions of `--versions`, in the order the bots take them (`None`: the newest).
pub(crate) fn parse(names: &str) -> Result<Vec<Option<Arc<Older>>>, String> {
    names
        .split(',')
        .map(|name| {
            if name == soulshale_protocol::VERSION_ID {
                return Ok(None);
            }
            let accepted = Accepted::parse(name)?;
            let protocol = accepted.protocols().next().filter(|p| *p <= V26_3);
            let protocol = protocol.ok_or_else(|| format!("no bots of version {name:?}"))?;
            Ok(Some(Arc::new(Older::new(protocol))))
        })
        .collect()
}

/// The newest version's ids by the older version's.
fn inverse(ids: &[Option<i32>]) -> Vec<Option<i32>> {
    let mut out = vec![None; 256];
    for (newest, old) in ids.iter().enumerate() {
        let slot = old.and_then(|o| out.get_mut(usize::try_from(o).ok()?));
        if let Some(slot @ None) = slot {
            *slot = i32::try_from(newest).ok();
        }
    }
    out
}

fn look_up(ids: &[Option<i32>], id: i32) -> Option<i32> {
    *ids.get(usize::try_from(id).ok()?)?
}

impl Older {
    fn new(protocol: i32) -> Self {
        let play_ids = packet_ids(protocol, State::Play, true);
        Self {
            protocol,
            configuration_in: inverse(&packet_ids(protocol, State::Configuration, true)),
            play_in: inverse(&play_ids),
            play_ids,
            configuration_out: packet_ids(protocol, State::Configuration, false),
            play_out: packet_ids(protocol, State::Play, false),
        }
    }

    /// The newest version's id of play packet `id`.
    pub(super) fn newest_play(&self, id: i32) -> Option<i32> {
        look_up(&self.play_in, id)
    }

    /// This version's id of the newest version's play packet `id`.
    pub(super) fn play_id(&self, id: i32) -> Option<i32> {
        look_up(&self.play_ids, id)
    }

    /// A configuration packet with the newest version's id.
    pub(super) fn configuration(&self, frame: &[u8]) -> Option<Vec<u8>> {
        let mut r = Reader::new(frame);
        let id = look_up(&self.configuration_in, r.varint().ok()?)?;
        let mut body = super::body(id);
        body.extend_from_slice(r.take_rest());
        Some(body)
    }

    /// A serverbound packet of the newest version in this one; `None`: it has no such packet.
    pub(super) fn serverbound(&self, state: State, body: &[u8]) -> Option<Vec<u8>> {
        use ids::configuration::serverbound::CLIENT_INFORMATION;
        use ids::play::serverbound as play;
        let mut r = Reader::new(body);
        let id = r.varint().ok()?;
        let table = match state {
            State::Configuration => &self.configuration_out,
            _ => &self.play_out,
        };
        let mut out = super::body(look_up(table, id)?);
        let rest = r.take_rest();
        let kept = match (state, id) {
            (State::Configuration, CLIENT_INFORMATION) if self.protocol < V1_21_2 => {
                rest.len().saturating_sub(1)
            }
            (State::Play, play::ACCEPT_TELEPORTATION) if self.protocol <= V26_2 => {
                let mut id = Reader::new(rest);
                id.varint().ok()?;
                rest.len() - id.take_rest().len()
            }
            _ => rest.len(),
        };
        out.extend_from_slice(rest.get(..kept)?);
        Some(out)
    }

    /// `player_position` after its id.
    pub(super) fn position(
        &self,
        r: &mut Reader<'_>,
    ) -> Result<PlayerPosition, soulshale_protocol::Error> {
        use soulshale_protocol::codec::Decode;
        if self.protocol >= V1_21_2 {
            return PlayerPosition::decode(r);
        }
        let position = Vec3::decode(r)?;
        let (y_rot, x_rot) = (r.f32()?, r.f32()?);
        let relatives = i32::from(r.u8()?);
        Ok(PlayerPosition {
            teleport_id: r.varint()?,
            change: PositionMoveRotation {
                position,
                y_rot,
                x_rot,
                ..PositionMoveRotation::default()
            },
            relatives,
        })
    }

    /// The ground from the heightmaps of a chunk packet after its position.
    pub(super) fn ground(&self, r: &mut Reader<'_>) -> Option<Ground> {
        if self.protocol >= V1_21_5 {
            return super::read_ground(r);
        }
        // A long array (12) with this name; the longer names start with it, the length differs.
        const KEY: &[u8] = b"\x0c\x00\x0fMOTION_BLOCKING";
        let nbt = r.take_rest();
        let at = nbt.windows(KEY.len()).position(|w| w == KEY)?;
        let mut r = Reader::new(nbt.get(at + KEY.len()..)?);
        let longs = usize::try_from(r.i32().ok()?).ok()?;
        super::read_heights(&mut r, longs)
    }
}

impl Conn {
    /// Handshake, login and configuration of an older version; ends in the play state.
    pub(super) async fn login_older(
        &mut self,
        older: &Arc<Older>,
        name: &str,
        (host, port): (String, u16),
        view_distance: i8,
    ) -> BotResult<()> {
        self.queue(&Intention {
            protocol_version: older.protocol,
            host,
            port,
            intent: Intent::Login,
        })?;
        let mut hello = super::body(login::HELLO);
        name.to_owned().encode(&mut hello);
        if older.protocol < V1_20_2 {
            hello.push(1);
        }
        Uuid::offline(name).encode(&mut hello);
        self.queue_body(&hello)?;
        self.flush().await?;
        loop {
            let frame = self.next_frame().await?;
            let mut r = Reader::new(&frame);
            match r.varint().map_err(|e| format!("login: {e}"))? {
                login::COMPRESSION => {
                    let threshold = r.varint().map_err(|e| format!("login: {e}"))?;
                    self.encoder.set_compression(threshold);
                    self.decoder.set_compression(threshold);
                }
                login::FINISHED => break,
                login::DISCONNECT => {
                    let why = String::from_utf8_lossy(r.take_rest()).into_owned();
                    return Err(format!("login refused: {why}"));
                }
                login::ENCRYPTION => return Err("server is in online mode".into()),
                other => return Err(format!("login: packet {other}")),
            }
        }
        if older.protocol < V1_20_2 {
            // The settings answer the play state's login packet.
            let login = older.play_id(ids::play::clientbound::LOGIN);
            while Reader::new(&self.next_frame().await?).varint().ok() != login {}
            self.older = Some((Arc::clone(older), State::Play));
            let mut information = Vec::new();
            write_varint(&mut information, ids::play::serverbound::CLIENT_INFORMATION);
            super::client_info(view_distance).encode(&mut information);
            // The particle status is newer.
            information.pop();
            self.queue_body(&information)?;
            return self.flush().await;
        }
        let mut acknowledged = Vec::new();
        write_varint(&mut acknowledged, login::ACKNOWLEDGED);
        self.queue_body(&acknowledged)?;
        self.older = Some((Arc::clone(older), State::Configuration));
        // The server waits for the settings of an older client before it sends anything.
        self.queue(&ClientInformation(super::client_info(view_distance)))?;
        self.flush().await?;
        self.configure(None, None).await
    }
}
