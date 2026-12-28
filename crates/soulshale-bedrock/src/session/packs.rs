//! The resource pack handshake: which packs the server has, their download, their order.
//!
//! One pack is announced at a time, and its chunks go out as fast as the client confirms them,
//! whether it asks for them one by one or for all at once: a request only marks a chunk as due.

use std::collections::VecDeque;
use std::sync::Arc;

use soulshale_platform::time::{Duration, Instant};

use super::{Phase, Session};
use crate::budget::Budget;
use crate::packets::{self as bp, PackResponse, id};
use crate::packs::Pack;

/// Time the player has to answer whether to download the packs, the client to begin and to go on
/// after its last chunk, and to load the packs. Each is given once, not for every pack.
const PATIENCE: Duration = Duration::from_secs(120);
/// Bytes per second a download must reach on average, or it uses up [`PATIENCE`].
const MIN_RATE: u32 = 128 << 10;
/// Pack data sent to one player, at once and per second.
const UPLOAD: (usize, usize) = (1 << 20, 2 << 20);

/// The packs offered to one player and their download (`None` in the session without packs and
/// once the client is done with them).
#[derive(Debug)]
pub(super) struct Transfer {
    offered: Vec<Arc<Pack>>,
    /// The packs the client asked for, each once.
    wanted: Vec<Arc<Pack>>,
    /// How many of `wanted` were announced; the client downloads the last of these.
    announced: usize,
    /// The chunks of that pack the client asked for, ...
    asked: Vec<bool>,
    /// ... those of them still to send, ...
    due: VecDeque<u32>,
    /// ... and how many are not sent yet, asked for or not.
    left: usize,
    stack_sent: bool,
    upload: Budget,
    /// When chunks were last sent or held back.
    last: Instant,
}

impl Transfer {
    fn current(&self) -> Option<&Arc<Pack>> {
        self.wanted.get(self.announced.checked_sub(1)?)
    }

    /// Takes `bytes` from what this player and all players together may get now.
    fn take_upload(&mut self, packs: &crate::packs::Packs, bytes: usize, now: Instant) -> bool {
        self.upload.refill(now);
        if !self.upload.take(bytes) {
            return false;
        }
        let taken = packs.take_upload(bytes, now);
        if !taken {
            self.upload.add(bytes);
        }
        taken
    }
}

fn after(now: Instant, wait: Duration) -> Instant {
    now.checked_add(wait).unwrap_or(now)
}

impl Session {
    /// Tells the client which packs the server has.
    pub(super) fn offer_packs(&mut self, now: Instant) {
        let offered = soulshale_net::off_worker(|| self.shared.packs.intact());
        if !offered.is_empty() {
            // The place among the logins is free again.
            self.pending = self.shared.packs.places.admit(self.peer.ip());
            if self.pending.is_none() {
                self.kick("Too many players are loading resource packs. Please try again soon");
                return;
            }
            self.login_deadline = after(now, PATIENCE);
        }
        let require = self.shared.config.require_resource_packs;
        self.send(
            id::RESOURCE_PACKS_INFO,
            &bp::resource_packs_info(&offered, require),
        );
        self.phase = Phase::Packs;
        self.packs = (!offered.is_empty()).then(|| {
            Box::new(Transfer {
                offered,
                wanted: Vec::new(),
                announced: 0,
                asked: Vec::new(),
                due: VecDeque::new(),
                left: 0,
                stack_sent: false,
                upload: Budget::new(UPLOAD, now),
                last: now,
            })
        });
    }

    pub(super) fn pack_response(&mut self, body: &[u8], now: Instant) -> crate::io::Result<()> {
        let Some(response) = bp::read_pack_response(body)? else {
            return Ok(());
        };
        let Some(t) = &mut self.packs else {
            match response {
                PackResponse::Refused => self.kick("Resource packs refused"),
                PackResponse::Download(_) | PackResponse::HaveAll => self.send_pack_stack(&[]),
                PackResponse::Done => self.connect_java(),
            }
            return Ok(());
        };
        match response {
            PackResponse::Refused => {
                if t.stack_sent || self.shared.config.require_resource_packs {
                    self.kick("Resource packs refused");
                } else {
                    self.finish_downloads(now);
                    self.send_pack_stack(&[]);
                }
            }
            PackResponse::Download(names) => {
                if t.stack_sent {
                    self.kick("Resource packs asked for too late");
                    return Ok(());
                }
                if names.len() > t.offered.len() {
                    self.kick("Too many resource packs asked for");
                    return Ok(());
                }
                if !t.wanted.is_empty() {
                    // The client names all packs it needs at once; again is a repetition.
                    return Ok(());
                }
                for name in names {
                    let Some(pack) = t.offered.iter().find(|p| p.is(name)) else {
                        self.kick("Unknown resource pack");
                        return Ok(());
                    };
                    if !t.wanted.iter().any(|p| Arc::ptr_eq(p, pack)) {
                        t.wanted.push(Arc::clone(pack));
                    }
                }
                self.announce_pack(now);
            }
            PackResponse::HaveAll => {
                if !t.stack_sent {
                    let offered = t.offered.clone();
                    self.finish_downloads(now);
                    self.send_pack_stack(&offered);
                }
            }
            PackResponse::Done => {
                if !t.stack_sent {
                    self.kick("Resource packs were not loaded");
                    return Ok(());
                }
                self.packs = None;
                self.login_deadline = after(now, self.shared.config.login_timeout);
                self.connect_java();
            }
        }
        Ok(())
    }

    /// Ends the downloads: only the stack and the client's answer to it are left.
    fn finish_downloads(&mut self, now: Instant) {
        self.login_deadline = after(now, PATIENCE);
        if let Some(t) = &mut self.packs {
            t.stack_sent = true;
            t.wanted.clear();
            t.due.clear();
            (t.announced, t.left) = (0, 0);
        }
    }

    fn send_pack_stack(&mut self, packs: &[Arc<Pack>]) {
        let require = self.shared.config.require_resource_packs;
        self.send(
            id::RESOURCE_PACK_STACK,
            &bp::resource_pack_stack(packs, require),
        );
    }

    /// Announces the next pack the client asked for once the one before is sent.
    fn announce_pack(&mut self, now: Instant) {
        let Some(t) = &mut self.packs else {
            return;
        };
        if t.left > 0 {
            return;
        }
        let Some(pack) = t.wanted.get(t.announced) else {
            return;
        };
        if t.announced == 0 {
            self.login_deadline = after(now, PATIENCE);
        }
        t.announced = t.announced.saturating_add(1);
        t.left = usize::try_from(pack.chunks()).unwrap_or(0);
        t.asked = vec![false; t.left];
        let info = bp::resource_pack_data_info(pack);
        self.send(id::RESOURCE_PACK_DATA_INFO, &info);
    }

    pub(super) fn pack_chunk_request(&mut self, body: &[u8]) -> crate::io::Result<()> {
        let (name, index) = bp::read_pack_chunk_request(body)?;
        let Some(t) = &mut self.packs else {
            return Ok(());
        };
        let announced = t.wanted.get(..t.announced).unwrap_or_default();
        let Some(position) = announced.iter().position(|p| p.is(name)) else {
            self.kick("Resource pack data asked for that was not offered");
            return Ok(());
        };
        if position.saturating_add(1) < t.announced {
            // Of an earlier pack: all of it was sent.
            return Ok(());
        }
        match usize::try_from(index).ok().and_then(|i| t.asked.get_mut(i)) {
            Some(asked) => {
                // Each chunk goes out once, however often the client asks for it.
                if !std::mem::replace(asked, true) {
                    t.due.push_back(index);
                }
            }
            None => self.kick("Resource pack data asked for that does not exist"),
        }
        Ok(())
    }

    /// Sends the chunks due as far as the connection and the upload limits allow.
    pub(super) fn send_pack_chunks(&mut self, now: Instant) {
        let mut held_back = false;
        while self.closing.is_none() && !self.done && !self.backlogged() {
            let Some(t) = &mut self.packs else {
                return;
            };
            let (Some(pack), Some(&index)) = (t.current().cloned(), t.due.front()) else {
                break;
            };
            let (_, size) = pack.chunk(index);
            if !t.take_upload(&self.shared.packs, size, now) {
                held_back = true;
                break;
            }
            t.due.pop_front();
            t.left = t.left.saturating_sub(1);
            let sent_all = t.left == 0 && t.announced == t.wanted.len();
            // The disk may be slow: the other players of this thread do not wait for it.
            let Some(data) = soulshale_net::off_worker(|| pack.chunk_data(index)) else {
                self.kick("A resource pack of the server changed. Please join again");
                return;
            };
            self.send_stored(
                id::RESOURCE_PACK_CHUNK_DATA,
                &bp::resource_pack_chunk(&pack, index, &data),
            );
            let latest = after(now, PATIENCE);
            self.login_deadline = if sent_all {
                latest
            } else {
                let earned = Duration::from_secs(1)
                    .saturating_mul(u32::try_from(size).unwrap_or(0))
                    .checked_div(MIN_RATE)
                    .unwrap_or_default();
                after(self.login_deadline, earned).min(latest)
            };
            self.announce_pack(now);
        }
        if let Some(t) = &mut self.packs {
            let waited = now.saturating_duration_since(std::mem::replace(&mut t.last, now));
            if held_back {
                // The client cannot help that the server shares its upload.
                self.login_deadline = after(self.login_deadline, waited);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io;
    use crate::packs::tests::{Dir, IDS};
    use crate::packs::{CHUNK_SIZE, Packs};
    use crate::session::{Link, Shared, skins::tests::shared};
    use soulshale_platform::time::now;

    /// A session that was just told about the packs.
    fn session(packs: Packs, require: bool, now: Instant) -> Session {
        let mut shared = Arc::into_inner(shared()).unwrap();
        shared.config.require_resource_packs = require;
        shared.packs = packs;
        shared.connector = Arc::new(|_, _| {
            let (to_server, input) = tokio::sync::mpsc::channel(8);
            let (output, from_server) = soulshale_net::body_channel(8, 4096);
            // The server's ends stay open.
            std::mem::forget((input, output));
            soulshale_net::VirtualConnection {
                to_server,
                from_server,
            }
        });
        with(Arc::new(shared), now)
    }

    fn with(shared: Arc<Shared>, now: Instant) -> Session {
        let (peer, limits) = (shared.config.bind, shared.config.raknet);
        let link = crate::raknet::RakConn::new(peer, 1400, limits, now);
        let mut s = Session::new(shared, peer, Link::Rak(Box::new(link)), now);
        s.offer_packs(now);
        s
    }

    fn answer(s: &mut Session, status: u32, names: &[&str], now: Instant) {
        let mut body = Vec::new();
        io::write_varu32(&mut body, status);
        io::write_str(&mut body, "name");
        if status == 1 {
            io::write_len(&mut body, names.len());
            for name in names {
                io::write_str(&mut body, name);
            }
        }
        s.pack_response(&body, now).unwrap();
    }

    fn ask(s: &mut Session, name: &str, index: u32) {
        let mut body = Vec::new();
        io::write_str(&mut body, name);
        body.extend_from_slice(&index.to_le_bytes());
        s.pack_chunk_request(&body).unwrap();
    }

    fn joins(s: &Session) -> bool {
        s.closing.is_none() && s.phase == Phase::Joining && s.packs.is_none()
    }

    fn transfer(s: &Session) -> &Transfer {
        s.packs.as_ref().unwrap()
    }

    /// The client gets everything sent so far.
    fn confirm(s: &mut Session, now: Instant) {
        let (peer, limits) = (s.peer, s.shared.config.raknet);
        s.link = Link::Rak(Box::new(crate::raknet::RakConn::new(
            peer, 1400, limits, now,
        )));
    }

    #[test]
    fn without_packs_the_handshake_is_the_short_one() {
        for status in [1, 2, 3] {
            let now = now();
            let mut s = session(Packs::load("", crate::places(1, 1)), true, now);
            let deadline = s.login_deadline;
            assert!(s.packs.is_none());
            if status != 3 {
                answer(&mut s, status, &[], now);
            }
            answer(&mut s, 3, &[], now);
            assert!(joins(&s), "{status}");
            assert_eq!(s.login_deadline, deadline);
        }
    }

    #[test]
    fn a_client_with_the_packs_or_without_wanting_them_joins() {
        let dir = Dir::new("bedrock-packs-join");
        dir.pack("a.zip", IDS[0], 10);
        // Cached, refused though optional, refused though required.
        for (status, require, ok) in [(2, true, true), (0, false, true), (0, true, false)] {
            let now = now();
            let mut s = session(dir.load(), require, now);
            answer(&mut s, status, &[], now);
            if ok {
                answer(&mut s, 3, &[], now);
            }
            assert_eq!(joins(&s), ok);
            assert_eq!(s.closing.is_none(), ok);
        }
    }

    #[test]
    fn answers_out_of_order_and_wrong_requests_end_the_session() {
        let dir = Dir::new("bedrock-packs-wrong");
        dir.pack("a.zip", IDS[0], 10);
        dir.pack("b.zip", IDS[1], 10);
        let wrong: [fn(&mut Session, Instant); 8] = [
            |s, now| answer(s, 3, &[], now),
            |s, now| answer(s, 1, &["x"], now),
            |s, now| answer(s, 1, &[IDS[0]; 3], now),
            |s, _| ask(s, IDS[0], 0),
            |s, now| {
                answer(s, 1, &IDS, now);
                ask(s, IDS[1], 0);
            },
            |s, now| {
                answer(s, 1, &IDS, now);
                ask(s, IDS[0], 1);
            },
            |s, now| {
                answer(s, 1, &IDS, now);
                ask(s, IDS[0], u32::MAX);
            },
            |s, now| {
                answer(s, 2, &[], now);
                answer(s, 1, &IDS, now);
            },
        ];
        for (i, wrong) in wrong.iter().enumerate() {
            let now = now();
            let mut s = session(dir.load(), false, now);
            wrong(&mut s, now);
            assert!(s.closing.is_some(), "{i}");
        }
        assert!(bp::read_pack_response(&[1, 0, 0xff, 0xff, 0xff, 0xff, 0x0f]).is_err());
    }

    #[test]
    fn chunks_go_out_once_and_as_fast_as_the_client_and_the_limits_allow() {
        let dir = Dir::new("bedrock-packs-download");
        let chunk = usize::try_from(CHUNK_SIZE).unwrap();
        dir.pack("a.zip", IDS[0], 9 * chunk);
        dir.pack("b.zip", IDS[1], 10);
        let start = now();
        let mut s = session(dir.load(), false, start);
        // The client repeats itself: each pack is sent once.
        answer(&mut s, 1, &IDS, start);
        answer(&mut s, 1, &IDS, start);
        assert_eq!((transfer(&s).wanted.len(), transfer(&s).left), (2, 10));
        for index in (0..10).chain(0..10) {
            ask(&mut s, IDS[0], index);
        }
        assert_eq!(transfer(&s).due.len(), 10);
        // The client confirms nothing: what waits for it stays small.
        s.send_pack_chunks(start);
        s.send_pack_chunks(start);
        assert_eq!(transfer(&s).left, 8);
        // It confirms everything: the amount at once ends the sending.
        for _ in 0..4 {
            confirm(&mut s, start);
            s.send_pack_chunks(start);
        }
        assert_eq!(transfer(&s).left, 6);
        // Waiting for the server's limit does not count for the client.
        let deadline = s.login_deadline;
        let mut time = start;
        while transfer(&s).announced == 1 {
            time += Duration::from_millis(50);
            confirm(&mut s, time);
            s.send_pack_chunks(time);
        }
        assert!(s.login_deadline > deadline);
        assert!(s.closing.is_none());
        // The second pack is announced; asking for the first one again changes nothing.
        ask(&mut s, IDS[0], 0);
        assert_eq!((transfer(&s).announced, transfer(&s).due.len()), (2, 0));
        ask(&mut s, IDS[1], 0);
        s.send_pack_chunks(time + Duration::from_secs(1));
        assert_eq!(transfer(&s).left, 0);
        answer(&mut s, 2, &[], time);
        answer(&mut s, 3, &[], time);
        assert!(joins(&s));
    }

    #[test]
    fn an_idle_or_too_slow_download_ends() {
        let dir = Dir::new("bedrock-packs-slow");
        let chunk = usize::try_from(CHUNK_SIZE).unwrap();
        dir.pack("a.zip", IDS[0], 200 * chunk);
        let start = now();
        let mut s = session(dir.load(), false, start);
        answer(&mut s, 1, &[IDS[0]], start);
        assert!(s.check_link_limits(start + PATIENCE).is_some());
        // One chunk every ten seconds.
        let mut time = start;
        let mut sent = 0;
        while s.check_link_limits(time).is_some() {
            confirm(&mut s, time);
            ask(&mut s, IDS[0], sent);
            s.send_pack_chunks(time);
            sent += 1;
            time += Duration::from_secs(10);
        }
        assert!((12..20).contains(&sent), "{sent}");
    }

    #[test]
    fn many_small_packs_give_no_more_time_than_one() {
        let dir = Dir::new("bedrock-packs-many");
        let ids: Vec<_> = (10..30).map(|n| format!("{n}{}", &IDS[0][2..])).collect();
        for id in &ids {
            dir.pack(&format!("{id}.zip"), id, 10);
        }
        let names: Vec<_> = ids.iter().map(String::as_str).collect();
        let start = now();
        let mut s = session(dir.load(), false, start);
        answer(&mut s, 1, &names, start);
        // The chunk of each pack is asked for as late as one pack would allow.
        let mut time = start;
        for name in &names {
            time += PATIENCE.saturating_sub(Duration::from_secs(1));
            if s.check_link_limits(time).is_none() {
                break;
            }
            confirm(&mut s, time);
            ask(&mut s, name, 0);
            s.send_pack_chunks(time);
        }
        assert_eq!(transfer(&s).announced, 2);
        assert!(s.closing.is_some());
    }

    #[test]
    fn players_loading_packs_have_places_of_their_own() {
        let dir = Dir::new("bedrock-packs-places");
        dir.pack("a.zip", IDS[0], 10);
        let now = now();
        let first = session(dir.load(), false, now);
        let shared = Arc::clone(&first.shared);
        let second = with(Arc::clone(&shared), now);
        // Two places for one address.
        let mut third = with(Arc::clone(&shared), now);
        assert!(first.closing.is_none() && second.closing.is_none());
        assert!(third.closing.is_some());
        drop(first);
        third = with(shared, now);
        assert!(third.closing.is_none());
    }
}
