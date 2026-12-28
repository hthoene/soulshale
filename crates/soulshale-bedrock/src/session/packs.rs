//! Bedrock resource pack handshake, per-connection chunk limits, and transfer timeouts.

use super::{Phase, Session};
use crate::budget::Budget;
use crate::packets::{self as bp, id};
use rustc_hash::FxHashSet;
use soulshale_platform::time::{Duration, Instant};

/// Absolute upper bound on how long a client may stay in `Phase::Packs` downloading packs.
const PACK_MAX_DURATION: Duration = Duration::from_secs(600);
/// Per-connection chunk download rate limit: 16 MiB burst, 16 MiB/s sustained.
const PACK_CHUNK_BUDGET: (usize, usize) = (16 << 20, 16 << 20);

/// Per-connection resource pack handshake state (freed once the player enters `Phase::Joining`).
#[derive(Debug)]
pub(super) struct Transfer {
    entered_at: Instant,
    last_progress: Instant,
    send_packs_received: bool,
    stack_sent: bool,
    requested: FxHashSet<u128>,
    chunks_sent: FxHashSet<(u128, u32)>,
    budget: Budget,
}

impl Transfer {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            entered_at: now,
            last_progress: now,
            send_packs_received: false,
            stack_sent: false,
            requested: FxHashSet::default(),
            chunks_sent: FxHashSet::default(),
            budget: Budget::new(PACK_CHUNK_BUDGET, now),
        }
    }

    pub(super) fn enter(&mut self, now: Instant) {
        self.entered_at = now;
        self.last_progress = now;
    }

    pub(super) fn clear(&mut self, now: Instant) {
        self.last_progress = now;
        self.requested = FxHashSet::default();
        self.chunks_sent = FxHashSet::default();
    }

    fn timed_out(&self, now: Instant, login_timeout: Duration) -> bool {
        if now.saturating_duration_since(self.last_progress) > login_timeout {
            return true;
        }
        now.saturating_duration_since(self.entered_at) > PACK_MAX_DURATION
    }
}

impl Session {
    /// Transitions into `Phase::Packs` and advertises configured packs.
    pub(super) fn enter_packs(&mut self, now: Instant) {
        self.send(
            id::RESOURCE_PACKS_INFO,
            &bp::resource_packs_info(
                &self.shared.packs,
                self.shared.config.require_resource_packs,
            ),
        );
        self.packs.enter(now);
        self.phase = Phase::Packs;
    }

    /// Whether the session has exceeded its login or resource-pack download timeout.
    pub(super) fn login_timed_out(&self, now: Instant) -> bool {
        let timeout = self.shared.config.login_timeout;
        match self.phase {
            Phase::Playing => false,
            Phase::NetworkSettings | Phase::Login | Phase::Handshake => {
                now.saturating_duration_since(self.started) > timeout
            }
            Phase::Packs => self.packs.timed_out(now, timeout),
            Phase::Joining => now.saturating_duration_since(self.packs.last_progress) > timeout,
        }
    }

    pub(super) fn pack_client_response(
        &mut self,
        body: &[u8],
        now: Instant,
    ) -> crate::io::Result<()> {
        let (status, ids) = bp::read_pack_response(body)?;
        self.packs.last_progress = now;
        match status {
            0 => {
                if self.packs.stack_sent
                    || self.shared.config.require_resource_packs
                    || self.shared.packs.all().is_empty()
                {
                    self.kick("Resource packs refused");
                } else {
                    self.packs.stack_sent = true;
                    self.send(
                        id::RESOURCE_PACK_STACK,
                        &bp::resource_pack_stack(&crate::packs::Packs::default(), false),
                    );
                }
            }
            1 => {
                if self.packs.send_packs_received || self.packs.stack_sent {
                    self.kick("Unexpected resource pack request");
                    return Ok(());
                }
                self.packs.send_packs_received = true;
                for id in ids {
                    let Some(pack) = self.shared.packs.find(&id) else {
                        self.kick("Unknown resource pack");
                        return Ok(());
                    };
                    if !self.packs.requested.insert(pack.uuid) {
                        self.kick("Duplicate resource pack request");
                        return Ok(());
                    }
                    let info = bp::resource_pack_data_info(&id, pack);
                    self.send(id::RESOURCE_PACK_DATA_INFO, &info);
                }
            }
            2 => {
                if self.packs.stack_sent {
                    self.kick("Duplicate resource pack stack request");
                    return Ok(());
                }
                self.packs.stack_sent = true;
                self.send(
                    id::RESOURCE_PACK_STACK,
                    &bp::resource_pack_stack(
                        &self.shared.packs,
                        self.shared.config.require_resource_packs,
                    ),
                );
            }
            3 => {
                if !self.packs.stack_sent {
                    self.kick("Resource pack handshake incomplete");
                    return Ok(());
                }
                self.packs.clear(now);
                self.connect_java();
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn pack_chunk_request(
        &mut self,
        body: &[u8],
        now: Instant,
    ) -> crate::io::Result<()> {
        if !self.packs.send_packs_received || self.packs.stack_sent {
            self.kick("Unexpected resource pack chunk request");
            return Ok(());
        }
        let (name, index) = bp::read_pack_chunk_request(body)?;
        let Some(pack) = self.shared.packs.find(&name) else {
            self.kick("Unknown resource pack");
            return Ok(());
        };
        if !self.packs.requested.contains(&pack.uuid) {
            self.kick("Unrequested resource pack chunk");
            return Ok(());
        }
        if !self.packs.chunks_sent.insert((pack.uuid, index)) {
            self.kick("Duplicate resource pack chunk request");
            return Ok(());
        }
        let Some(chunk) = bp::resource_pack_chunk(&name, pack, index) else {
            self.kick("Invalid resource pack chunk");
            return Ok(());
        };
        self.packs.budget.refill(now);
        if !self.packs.budget.take(chunk.len()) {
            self.kick("Resource pack download rate limit exceeded");
            return Ok(());
        }
        self.packs.last_progress = now;
        if !self.batch.is_empty()
            && self
                .batch
                .len()
                .saturating_add(chunk.len())
                .saturating_add(16)
                > self.shared.config.max_batch_size
        {
            self.flush_batch();
        }
        self.send(id::RESOURCE_PACK_CHUNK_DATA, &chunk);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io;
    use crate::packs::{CHUNK_SIZE, Pack, Packs};
    use crate::session::skins::tests::shared;
    use std::sync::Arc;

    const PACK_UUID: u128 = 0x1111_1111_2222_3333_4444_5555_5555_5555;
    const PACK_ID: &str = "11111111-2222-3333-4444-555555555555";
    const PACK_ID_VER: &str = "11111111-2222-3333-4444-555555555555_1.2.3";

    fn pack_response(status: u32, name: &str, ids: &[&str]) -> Vec<u8> {
        let mut body = Vec::new();
        io::write_varu32(&mut body, status);
        io::write_str(&mut body, name);
        if status == 1 {
            io::write_varu32(&mut body, u32::try_from(ids.len()).unwrap());
            for id in ids {
                io::write_str(&mut body, id);
            }
        }
        body
    }

    fn chunk_request(name: &str, index: u32) -> Vec<u8> {
        let mut body = Vec::new();
        io::write_str(&mut body, name);
        body.extend_from_slice(&index.to_le_bytes());
        body
    }

    fn pack_session(packs: Packs, require: bool, now: Instant) -> Session {
        let base = shared();
        let mut config = base.config.clone();
        config.require_resource_packs = require;
        let peer = config.bind;
        let link = super::super::Link::Rak(Box::new(crate::raknet::RakConn::new(
            peer,
            1400,
            config.raknet,
            now,
        )));
        let s = Arc::new(super::super::Shared {
            packs,
            cache: crate::chunk::ChunkCache::new(1),
            config,
            connector: {
                let keep = std::sync::Mutex::new(Vec::new());
                Arc::new(move |_, _| {
                    let (to_server, rx_s) = tokio::sync::mpsc::channel(8);
                    let (tx_c, from_server) = soulshale_net::body_channel(8, 4096);
                    if let Ok(mut k) = keep.lock() {
                        k.push((rx_s, tx_c));
                    }
                    soulshale_net::VirtualConnection {
                        to_server,
                        from_server,
                    }
                })
            },
            keys: Arc::default(),
            skins: std::sync::Mutex::default(),
            plain: Arc::clone(&base.plain),
            status: Arc::clone(&base.status),
            guid: 0,
            entity_types: FxHashSet::default(),
            java_skins: Arc::default(),
            forms: Arc::default(),
            tags: std::sync::Mutex::default(),
            names: crate::names::Names::default(),
            pending: crate::places(64, 8),
            offered: crate::places(16, 4),
            joins: std::sync::Mutex::default(),
            skin_bytes: std::sync::Mutex::new(crate::session::skin_budget()),
            restarting: std::sync::atomic::AtomicBool::new(false),
        });
        let mut session = Session::new(s, peer, link, now);
        session.enter_packs(now);
        session
    }

    fn sample_pack(len: usize) -> Packs {
        Packs::from_packs(vec![Pack {
            uuid: PACK_UUID,
            id: PACK_ID.into(),
            version: "1.2.3".into(),
            bytes: vec![0xAB; len],
            hash: [0xCD; 32],
            ray_tracing: false,
        }])
    }

    #[test]
    fn cached_client_completes_without_downloading() {
        let now = soulshale_platform::time::now();
        let mut s = pack_session(sample_pack(128), true, now);
        s.pack_client_response(&pack_response(2, "have_all_packs", &[]), now)
            .unwrap();
        assert!(s.closing.is_none());
        assert!(s.packs.stack_sent);

        s.pack_client_response(&pack_response(3, "completed", &[]), now)
            .unwrap();
        assert!(s.closing.is_none());
        assert_eq!(s.phase, Phase::Joining);
    }

    #[test]
    fn full_download_serves_partial_last_chunk_and_clears_state() {
        let now = soulshale_platform::time::now();
        let mut s = pack_session(sample_pack(CHUNK_SIZE + 10), false, now);
        s.pack_client_response(&pack_response(1, "send_packs", &[PACK_ID_VER]), now)
            .unwrap();
        assert!(s.closing.is_none());

        s.pack_chunk_request(&chunk_request(PACK_ID_VER, 0), now)
            .unwrap();
        s.pack_chunk_request(&chunk_request(PACK_ID_VER, 1), now)
            .unwrap();
        assert!(s.closing.is_none());

        s.pack_client_response(&pack_response(2, "have_all_packs", &[]), now)
            .unwrap();
        s.pack_client_response(&pack_response(3, "completed", &[]), now)
            .unwrap();
        assert!(s.closing.is_none());
        assert_eq!(s.phase, Phase::Joining);
        assert!(s.packs.requested.is_empty());
        assert!(s.packs.chunks_sent.is_empty());
    }

    #[test]
    fn premature_completed_is_rejected() {
        let now = soulshale_platform::time::now();
        let mut s = pack_session(sample_pack(64), true, now);
        s.pack_client_response(&pack_response(3, "completed", &[]), now)
            .unwrap();
        assert!(s.closing.is_some());
    }

    #[test]
    fn optional_vs_required_refusal() {
        let now = soulshale_platform::time::now();
        let mut required = pack_session(sample_pack(64), true, now);
        required
            .pack_client_response(&pack_response(0, "refused", &[]), now)
            .unwrap();
        assert!(required.closing.is_some());

        let mut optional = pack_session(sample_pack(64), false, now);
        optional
            .pack_client_response(&pack_response(0, "refused", &[]), now)
            .unwrap();
        assert!(optional.closing.is_none());
        assert!(optional.packs.stack_sent);
    }

    #[test]
    fn duplicate_unknown_and_out_of_bounds_requests_kick() {
        let now = soulshale_platform::time::now();
        // Chunk before SendPacks
        let mut s = pack_session(sample_pack(64), false, now);
        s.pack_chunk_request(&chunk_request(PACK_ID_VER, 0), now)
            .unwrap();
        assert!(s.closing.is_some());

        // Unknown pack in SendPacks
        let mut s = pack_session(sample_pack(64), false, now);
        s.pack_client_response(&pack_response(1, "send_packs", &["unknown_1.0.0"]), now)
            .unwrap();
        assert!(s.closing.is_some());

        // Duplicate SendPacks
        let mut s = pack_session(sample_pack(64), false, now);
        s.pack_client_response(&pack_response(1, "send_packs", &[PACK_ID_VER]), now)
            .unwrap();
        s.pack_client_response(&pack_response(1, "send_packs", &[PACK_ID_VER]), now)
            .unwrap();
        assert!(s.closing.is_some());

        // Duplicate chunk request
        let mut s = pack_session(sample_pack(64), false, now);
        s.pack_client_response(&pack_response(1, "send_packs", &[PACK_ID_VER]), now)
            .unwrap();
        s.pack_chunk_request(&chunk_request(PACK_ID_VER, 0), now)
            .unwrap();
        assert!(s.closing.is_none());
        s.pack_chunk_request(&chunk_request(PACK_ID_VER, 0), now)
            .unwrap();
        assert!(s.closing.is_some());

        // Out-of-bounds chunk index
        let mut s = pack_session(sample_pack(64), false, now);
        s.pack_client_response(&pack_response(1, "send_packs", &[PACK_ID_VER]), now)
            .unwrap();
        s.pack_chunk_request(&chunk_request(PACK_ID_VER, 1), now)
            .unwrap();
        assert!(s.closing.is_some());
    }

    #[test]
    fn budget_and_progress_timeout_are_enforced() {
        let now = soulshale_platform::time::now();
        // 20 MiB pack exceeds 16 MiB instant burst when requested in 0ms
        let mut s = pack_session(sample_pack(20 << 20), false, now);
        s.pack_client_response(&pack_response(1, "send_packs", &[PACK_ID_VER]), now)
            .unwrap();
        for idx in 0..160u32 {
            s.pack_chunk_request(&chunk_request(PACK_ID_VER, idx), now)
                .unwrap();
            if s.closing.is_some() {
                break;
            }
        }
        assert!(s.closing.is_some());

        // Active download past 30s stays alive; idle past 30s or total > 600s times out.
        let mut t = pack_session(sample_pack(CHUNK_SIZE * 4), false, now);
        t.pack_client_response(&pack_response(1, "send_packs", &[PACK_ID_VER]), now)
            .unwrap();
        let t20 = now + Duration::from_secs(20);
        t.pack_chunk_request(&chunk_request(PACK_ID_VER, 0), t20)
            .unwrap();
        let t45 = now + Duration::from_secs(45);
        assert!(!t.login_timed_out(t45));
        let t55 = now + Duration::from_secs(55);
        assert!(t.login_timed_out(t55));
        let t601 = now + Duration::from_secs(601);
        t.packs.last_progress = t601;
        assert!(t.login_timed_out(t601));
    }
}
