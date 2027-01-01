//! The adapter of one connection: chained steps, the connection state of each half and the
//! cache of translated shared packets.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::{Result, State, Version};
use soulshale_protocol::codec::{Reader, write_varint};
use soulshale_protocol::ids;
use soulshale_protocol::{Encoded, SharedPacket};

/// One step's clientbound side: newer packets → older packets.
pub(crate) trait ClientboundStep: Send + std::fmt::Debug {
    /// Rewrites one packet body (`id` + fields) of `state` into `out`. `false` drops it.
    fn translate(
        &mut self,
        state: State,
        body: &[u8],
        out: &mut Vec<u8>,
        ctx: &Ctx<'_>,
    ) -> Result<bool>;

    /// Whether the translation of packet `id` (newer version) depends on nothing but its body
    /// (and the entity types, the same for every client), so one translation serves every
    /// receiver of a shared packet.
    fn stateless(&self, state: State, id: i32) -> bool;

    /// The older id of play packet `id` (newer version) when that is all the step changes: no
    /// other byte, nothing kept, nothing sent besides. [`ClientboundHalf::run`] then leaves the
    /// step out.
    fn plain(&self, id: i32) -> Option<i32>;

    /// The older id of a newer entity type id.
    fn entity_type_older(&self, new: i32) -> Option<i32>;

    /// Packets the step held back to send once per write batch (recipe unlocks), in its older
    /// version, into `out`.
    fn flush(&mut self, _out: &mut Vec<Vec<u8>>) {}
}

/// Play packet ids a [`PlainIds`] covers.
const PLAIN_IDS: usize = 256;

/// [`ClientboundStep::plain`] of one step by newer id ([`table::NONE`](crate::table::NONE): the
/// step has to translate the packet).
type PlainIds = [u16; PLAIN_IDS];

/// The [`PlainIds`] of the step from version `protocol` up, made by its first client: the same
/// for every connection.
fn plain_ids(protocol: i32, step: &dyn ClientboundStep) -> &'static PlainIds {
    static IDS: [OnceLock<PlainIds>; crate::SUPPORTED.len()] =
        [const { OnceLock::new() }; crate::SUPPORTED.len()];
    static TRANSLATE_ALL: PlainIds = [crate::table::NONE; PLAIN_IDS];
    let version = crate::SUPPORTED.iter().position(|v| v.protocol == protocol);
    let Some(ids) = version.and_then(|i| IDS.get(i)) else {
        return &TRANSLATE_ALL;
    };
    ids.get_or_init(|| {
        std::array::from_fn(|id| {
            i32::try_from(id)
                .ok()
                .and_then(|id| step.plain(id))
                .and_then(|old| u16::try_from(old).ok())
                .unwrap_or(crate::table::NONE)
        })
    })
}

/// Gives the packet in `body` the id `id`; `spare` is the other buffer.
fn set_packet_id(body: &mut Vec<u8>, spare: &mut Vec<u8>, id: i32) -> Result<()> {
    let mut r = Reader::new(body);
    r.varint()?;
    let fields = r.rest();
    let old_len = body.len().saturating_sub(fields.len());
    spare.clear();
    write_varint(spare, id);
    if spare.len() == old_len {
        if let Some(head) = body.get_mut(..old_len) {
            head.copy_from_slice(spare);
        }
    } else {
        spare.extend_from_slice(fields);
        std::mem::swap(body, spare);
    }
    Ok(())
}

/// Most entities a connection keeps the type of (more than any client sees at once).
const MAX_ENTITIES: usize = 1 << 15;

/// What a step may ask about the connection.
pub(crate) struct Ctx<'a> {
    /// Entity id → entity type id of the server's version.
    entities: &'a HashMap<i32, i32>,
    /// The steps between the server and this step (oldest first).
    newer: &'a [Box<dyn ClientboundStep>],
    /// Packets the step sends after the translated one, in its older version.
    extra: &'a std::cell::RefCell<Vec<Vec<u8>>>,
    /// Serverbound packets the step answers in the client's place, in its newer version.
    replies: &'a std::cell::RefCell<Vec<Vec<u8>>>,
}

impl Ctx<'_> {
    /// Sends `body` (in the step's older version) after the packet being translated.
    pub(crate) fn emit(&self, body: Vec<u8>) {
        self.extra.borrow_mut().push(body);
    }

    /// Sends `body` (serverbound, in the step's newer version) to the server as if the client
    /// had: for packets the server waits for that the older client never sends.
    pub(crate) fn reply(&self, body: Vec<u8>) {
        self.replies.borrow_mut().push(body);
    }

    /// The type of an entity the client knows, in the numbering of the step's newer version.
    pub(crate) fn entity_type(&self, entity: i32) -> Option<i32> {
        let mut t = *self.entities.get(&entity)?;
        for step in self.newer.iter().rev() {
            t = step.entity_type_older(t)?;
        }
        Some(t)
    }
}

/// One step's serverbound side: older packets → newer packets.
pub(crate) trait ServerboundStep: Send + std::fmt::Debug {
    /// Rewrites one packet body of `state` into `out`. `false` drops it. Packets the newer
    /// version expects in addition (after this one) go to `extra`, in the newer version.
    fn translate(
        &mut self,
        state: State,
        body: &[u8],
        out: &mut Vec<u8>,
        extra: &mut Vec<Vec<u8>>,
    ) -> Result<bool>;
}

/// Serverbound packets the clientbound half made in the client's place: the index of the step
/// that made each (it is in that step's newer version) and the body. The serverbound half sends
/// them on; `wake` tells the reader that some are waiting.
#[derive(Default)]
struct Replies {
    queue: Mutex<VecDeque<(usize, Vec<u8>)>>,
    wake: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl std::fmt::Debug for Replies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Replies").finish_non_exhaustive()
    }
}

/// The known packs of the configuration, shared by both halves.
#[derive(Debug, Default)]
struct KnownPacks {
    /// The packs the server offered last (fields of its `select_known_packs`), if all of them
    /// are Vanilla's.
    offered: Option<Vec<u8>>,
    /// The client did not confirm its version's core pack: it needs every entry with its data.
    unconfirmed: bool,
}

/// Most replies that may wait (each answers a server packet; the server sends few of them).
const MAX_REPLIES: usize = 256;

/// Both halves of a new connection's adapter.
#[derive(Debug)]
pub struct Adapter {
    pub serverbound: ServerboundHalf,
    pub clientbound: ClientboundHalf,
}

impl Adapter {
    /// Steps from `version` up to the current version, starting in `state`.
    /// `blocks`: the block state table of the step 26.4 → 26.3 with the server owner's
    /// stand-ins, if any apply to the version. `texts`: the texts its client lacks.
    pub(crate) fn new(
        version: Version,
        state: State,
        blocks: Option<Arc<[u16]>>,
        texts: crate::language::Texts,
    ) -> Self {
        let mut cbs: Vec<Box<dyn ClientboundStep>> = Vec::new();
        let mut sbs = Vec::new();
        for t in crate::LEGACY_STEPS.iter().chain(crate::STEPS) {
            if t.protocol >= version.protocol {
                let (cb, sb) = crate::step::open(t);
                cbs.push(cb);
                sbs.push(sb);
            }
        }
        // The newest step keeps every item component for its own clients; below it only the
        // ones the older steps translate survive.
        if version.protocol <= crate::generated::v26_2::PROTOCOL {
            let (cb, sb) = crate::v26_2::open(!cbs.is_empty());
            cbs.push(cb);
            sbs.push(sb);
        }
        if version.protocol <= crate::generated::v26_3::PROTOCOL {
            let (cb, sb) = crate::v26_3::open(version.protocol, blocks);
            cbs.push(cb);
            sbs.push(sb);
        }
        let (cb, sb) = crate::v26_4::open();
        cbs.push(cb);
        sbs.push(sb);
        // One step per supported version from the client's on, oldest first.
        let first = crate::SUPPORTED.iter().rev();
        let plain = first
            .filter(|v| v.protocol >= version.protocol)
            .zip(&cbs)
            .map(|(v, step)| plain_ids(v.protocol, step.as_ref()))
            .collect();
        let replies = Arc::new(Replies::default());
        let packs = Arc::new(Mutex::new(KnownPacks::default()));
        Self {
            serverbound: ServerboundHalf {
                version,
                state,
                replies: Arc::clone(&replies),
                packs: Arc::clone(&packs),
                steps: sbs,
                bufs: [Vec::new(), Vec::new()],
                last: 0,
                held: Vec::new(),
                deferred: Vec::new(),
                extra: Vec::new(),
                pending: std::collections::VecDeque::new(),
            },
            clientbound: ClientboundHalf {
                version,
                texts,
                state,
                steps: cbs,
                plain,
                bufs: [Vec::new(), Vec::new()],
                entities: HashMap::new(),
                extra: std::cell::RefCell::new(Vec::new()),
                replies,
                packs,
                replied: std::cell::RefCell::new(Vec::new()),
                pending: std::collections::VecDeque::new(),
                held: Vec::new(),
            },
        }
    }

    /// Splits into the halves for the reader and the writer.
    pub fn split(self) -> (ServerboundHalf, ClientboundHalf) {
        (self.serverbound, self.clientbound)
    }
}

fn packet_id(body: &[u8]) -> Result<i32> {
    Reader::new(body).varint()
}

/// Translates what the client sends.
#[derive(Debug)]
pub struct ServerboundHalf {
    version: Version,
    state: State,
    /// What the clientbound half answered in the client's place.
    replies: Arc<Replies>,
    packs: Arc<Mutex<KnownPacks>>,
    /// Oldest step first.
    steps: Vec<Box<dyn ServerboundStep>>,
    bufs: [Vec<u8>; 2],
    /// Which buffer holds the last translation (`HELD`: `held`).
    last: usize,
    held: Vec<u8>,
    /// Packets steps added: the step to continue at and the body.
    deferred: Vec<(usize, Vec<u8>)>,
    extra: Vec<Vec<u8>>,
    /// Added packets, translated, waiting to be read.
    pending: std::collections::VecDeque<Vec<u8>>,
}

impl ServerboundHalf {
    /// The client's version.
    pub fn version(&self) -> Version {
        self.version
    }

    /// Translates one packet body from the client into the server's version. `None` drops it.
    /// Packets the translation adds come from [`pending`](Self::pending) afterwards.
    pub fn translate<'s>(&'s mut self, body: &[u8]) -> Result<Option<&'s [u8]>> {
        let configuration = self.state == State::Configuration;
        let ok = self.run(0, body)?;
        if configuration && ok {
            self.known_packs(body)?;
        }
        if self.deferred.is_empty() {
            return Ok(ok.then(|| self.translated()));
        }
        // Rare: a step added packets. They follow the translated one.
        let main = ok.then(|| self.translated().to_vec());
        while let Some((from, extra)) = self.deferred.pop() {
            if self.run(from, &extra)? {
                let t = self.translated().to_vec();
                self.pending.push_back(t);
            }
        }
        match main {
            Some(main) => {
                self.held = main;
                self.last = HELD;
                Ok(Some(self.translated()))
            }
            None => Ok(self.pending()),
        }
    }

    /// Follows the client's answer `body` to `select_known_packs`: a client that does not
    /// confirm its version's core pack gets the data of its built-in entries from the clientbound
    /// half ([`crate::builtin`]).
    fn known_packs(&mut self, body: &[u8]) -> Result<()> {
        use ids::configuration::serverbound::SELECT_KNOWN_PACKS;
        if packet_id(self.translated())? != SELECT_KNOWN_PACKS {
            return Ok(());
        }
        let mut r = Reader::new(body);
        r.varint()?;
        let names = self.version.names;
        let confirmed = crate::common::packs(&mut r)?
            .iter()
            .any(|p| p.0 == "minecraft" && p.1 == "core" && names.contains(&p.2));
        self.packs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unconfirmed = !confirmed;
        self.confirm_offered()
    }

    /// Makes a translated answer to `select_known_packs` confirm every pack the server offered.
    /// An older client never confirms them all: it does not know the feature packs
    /// (`trade_rebalance`, ...) of the server's version. The server would then send every entry
    /// with the contents of its own version, which the client cannot read.
    fn confirm_offered(&mut self) -> Result<()> {
        use ids::configuration::serverbound::SELECT_KNOWN_PACKS;
        if packet_id(self.translated())? != SELECT_KNOWN_PACKS {
            return Ok(());
        }
        let packs = self.packs.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(offered) = &packs.offered {
            self.held.clear();
            soulshale_protocol::codec::write_varint(&mut self.held, SELECT_KNOWN_PACKS);
            self.held.extend_from_slice(offered);
            self.last = HELD;
        }
        Ok(())
    }

    /// The next packet a translation added or the clientbound half answered in the client's
    /// place, if any. Call before reading the next packet.
    pub fn pending(&mut self) -> Option<&[u8]> {
        if let Some(p) = self.pending.pop_front() {
            self.held = p;
            self.last = HELD;
            return Some(self.translated());
        }
        loop {
            let (step, body) = self
                .replies
                .queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front()?;
            let configuration = self.state == State::Configuration;
            match self.run(step.saturating_add(1), &body) {
                Ok(true) => {
                    let main = self.translated().to_vec();
                    // Packets the translation added follow the reply.
                    while let Some((from, extra)) = self.deferred.pop() {
                        if self.run(from, &extra).unwrap_or(false) {
                            let t = self.translated().to_vec();
                            self.pending.push_back(t);
                        }
                    }
                    self.held = main;
                    self.last = HELD;
                    if configuration && let Err(e) = self.confirm_offered() {
                        log::debug!("multiversion: known packs: {e}");
                    }
                    return Some(self.translated());
                }
                Ok(false) => {}
                Err(e) => log::debug!("multiversion: dropped an untranslatable reply: {e}"),
            }
        }
    }

    /// Calls `wake` whenever the clientbound half answered a server packet in the client's
    /// place: the reader then takes the answer from [`pending`](Self::pending). The reader
    /// must be woken for it, because the client sends nothing the answer could follow.
    pub fn on_reply(&self, wake: impl Fn() + Send + 'static) {
        *self
            .replies
            .wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Box::new(wake));
    }

    /// Runs `body` through the steps from `from`; the result is [`translated`](Self::translated).
    fn run(&mut self, from: usize, body: &[u8]) -> Result<bool> {
        let [a, b] = &mut self.bufs;
        let (mut input, mut output) = (a, b);
        input.clear();
        input.extend_from_slice(body);
        let mut in_a = true;
        for (k, step) in self.steps.iter_mut().enumerate().skip(from) {
            output.clear();
            let keep = step.translate(self.state, input, output, &mut self.extra)?;
            for e in self.extra.drain(..).rev() {
                self.deferred.push((k.saturating_add(1), e));
            }
            if !keep {
                return Ok(false);
            }
            (input, output) = (output, input);
            in_a = !in_a;
        }
        let id = packet_id(input)?;
        self.state = match (self.state, id) {
            (State::Login, ids::login::serverbound::LOGIN_ACKNOWLEDGED)
            | (State::Play, ids::play::serverbound::CONFIGURATION_ACKNOWLEDGED) => {
                State::Configuration
            }
            (State::Configuration, ids::configuration::serverbound::FINISH_CONFIGURATION) => {
                State::Play
            }
            (s, _) => s,
        };
        self.last = usize::from(!in_a);
        Ok(true)
    }

    /// The result of the last successful [`translate`](Self::translate).
    pub fn translated(&self) -> &[u8] {
        match self.last {
            HELD => &self.held,
            i => self.bufs.get(i).map_or(&[], Vec::as_slice),
        }
    }
}

/// [`ServerboundHalf::last`]: the translation is in `held`.
const HELD: usize = 2;

/// Hands the replies step `k` made to the serverbound half and wakes its reader.
fn queue_replies(replied: &std::cell::RefCell<Vec<Vec<u8>>>, replies: &Replies, k: usize) {
    let mut replied = replied.borrow_mut();
    if replied.is_empty() {
        return;
    }
    {
        let mut queue = replies.queue.lock().unwrap_or_else(PoisonError::into_inner);
        for body in replied.drain(..) {
            if queue.len() < MAX_REPLIES {
                queue.push_back((k, body));
            }
        }
    }
    if let Some(wake) = replies
        .wake
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        wake();
    }
}

/// Translates what the server sends.
#[derive(Debug)]
pub struct ClientboundHalf {
    version: Version,
    texts: crate::language::Texts,
    state: State,
    /// Oldest step first; clientbound packets run through them newest first.
    steps: Vec<Box<dyn ClientboundStep>>,
    /// Per step the packets it only renumbers.
    plain: Vec<&'static PlainIds>,
    bufs: [Vec<u8>; 2],
    /// Entity id → type (server's version) of the entities the client was sent.
    entities: HashMap<i32, i32>,
    /// Packets steps sent in addition, with the index of the step that sent them.
    extra: std::cell::RefCell<Vec<Vec<u8>>>,
    /// Shared with the serverbound half.
    replies: Arc<Replies>,
    packs: Arc<Mutex<KnownPacks>>,
    /// Replies of the step being run.
    replied: std::cell::RefCell<Vec<Vec<u8>>>,
    /// Translated additional packets not yet taken ([`Self::pending`]).
    pending: std::collections::VecDeque<Vec<u8>>,
    /// The last packet [`Self::pending`] returned.
    held: Vec<u8>,
}

impl ClientboundHalf {
    /// The client's version.
    pub fn version(&self) -> Version {
        self.version
    }

    /// Translates one packet body from the server into the client's version. `None` drops it.
    /// Packets the client needs in addition follow from [`Self::pending`].
    pub fn translate<'s>(&'s mut self, body: &[u8]) -> Result<Option<&'s [u8]>> {
        self.track(body);
        self.run(body)
    }

    /// The next packet a translation produced in addition (after the translated one); call
    /// until `None` after each translation.
    pub fn pending(&mut self) -> Option<&[u8]> {
        self.held = self.pending.pop_front()?;
        Some(&self.held)
    }

    /// Packets the steps held back until the end of a write batch (one server tick): call
    /// before writing what was translated, then take them from [`Self::pending`].
    pub fn flush(&mut self) {
        let mut held = Vec::new();
        for k in (0..self.steps.len()).rev() {
            let mut bodies = Vec::new();
            if let Some(step) = self.steps.get_mut(k) {
                step.flush(&mut bodies);
            }
            held.extend(bodies.into_iter().map(|body| (k, body)));
        }
        if held.is_empty() {
            return;
        }
        // `run_extra` takes the queue from its end.
        let queue = held.into_iter().rev().collect();
        if let Err(e) = self.run_extra(self.state, queue) {
            log::debug!(
                "multiversion: dropped held packets for {}: {e}",
                self.version.id
            );
        }
    }

    /// Runs packets steps sent in addition through the steps below the one that sent them.
    fn run_extra(&mut self, state: State, mut queue: Vec<(usize, Vec<u8>)>) -> Result<()> {
        while let Some((from, body)) = queue.pop() {
            let mut input = body;
            let mut kept = true;
            for k in (0..from).rev() {
                let (lower, newer) = self.steps.split_at_mut(k.saturating_add(1));
                let Some(step) = lower.last_mut() else { break };
                let ctx = Ctx {
                    entities: &self.entities,
                    newer,
                    extra: &self.extra,
                    replies: &self.replied,
                };
                let mut output = Vec::with_capacity(input.len());
                kept = step.translate(state, &input, &mut output, &ctx)?;
                for e in self.extra.borrow_mut().drain(..).rev() {
                    queue.push((k, e));
                }
                queue_replies(&self.replied, &self.replies, k);
                if !kept {
                    break;
                }
                input = output;
            }
            if kept {
                self.pending.push_back(input);
            }
        }
        Ok(())
    }

    /// Follows the entity types the client knows.
    fn track(&mut self, body: &[u8]) {
        use ids::play::clientbound as cb;
        if self.state != State::Play {
            return;
        }
        let mut r = Reader::new(body);
        let Ok(id) = r.varint() else { return };
        let _ = (|| -> Result<()> {
            match id {
                cb::ADD_ENTITY => {
                    let entity = r.varint()?;
                    r.skip(16)?;
                    let kind = r.varint()?;
                    if self.entities.len() >= MAX_ENTITIES {
                        self.entities.clear();
                    }
                    self.entities.insert(entity, kind);
                }
                cb::REMOVE_ENTITIES => {
                    let n = r.len_prefix("entities", 1 << 16, 1)?;
                    for _ in 0..n {
                        self.entities.remove(&r.varint()?);
                    }
                }
                cb::LOGIN => {
                    let entity = r.i32()?;
                    self.entities.clear();
                    self.entities.insert(entity, crate::player_type());
                }
                _ => {}
            }
            Ok(())
        })();
    }

    fn run<'s>(&'s mut self, body: &[u8]) -> Result<Option<&'s [u8]>> {
        let state = self.state;
        // The client needs the data of the entries that come by name.
        let fill = state == State::Configuration && self.known_packs(body)?;
        if let Ok(id) = packet_id(body) {
            self.state = match (state, id) {
                (State::Login, ids::login::clientbound::LOGIN_FINISHED)
                | (State::Play, ids::play::clientbound::START_CONFIGURATION) => {
                    State::Configuration
                }
                (State::Configuration, ids::configuration::clientbound::FINISH_CONFIGURATION) => {
                    State::Play
                }
                (s, _) => s,
            };
        }
        self.pending.clear();
        let mut extra = Vec::new();
        let mut kept = true;
        // The translation is in `bufs[0]` after an even number of steps.
        let mut in_a = true;
        {
            let [a, b] = &mut self.bufs;
            let (mut input, mut output) = (a, b);
            input.clear();
            let known = self.texts.to_old(body);
            let body = known.as_deref().unwrap_or(body);
            crate::hover::to_old(self.version.protocol, body, input)?;
            // The packet's id in the newer version of step `k`, and the one in `input`: the
            // steps that only change the id are left out.
            let mut id = packet_id(input)?;
            let mut written = id;
            for k in (0..self.steps.len()).rev() {
                if state == State::Play
                    && let Some(older) = self
                        .plain
                        .get(k)
                        .and_then(|ids| crate::table::lookup(*ids, id))
                {
                    id = older;
                    continue;
                }
                if id != written {
                    set_packet_id(input, output, id)?;
                }
                let (lower, newer) = self.steps.split_at_mut(k.saturating_add(1));
                let Some(step) = lower.last_mut() else { break };
                let ctx = Ctx {
                    entities: &self.entities,
                    newer,
                    extra: &self.extra,
                    replies: &self.replied,
                };
                output.clear();
                kept = step.translate(state, input, output, &ctx)?;
                for e in self.extra.borrow_mut().drain(..).rev() {
                    extra.push((k, e));
                }
                queue_replies(&self.replied, &self.replies, k);
                if !kept {
                    break;
                }
                (input, output) = (output, input);
                in_a = !in_a;
                id = packet_id(input)?;
                written = id;
            }
            if kept && id != written {
                set_packet_id(input, output, id)?;
            }
        }
        if !extra.is_empty() {
            self.run_extra(state, extra)?;
        }
        let [a, b] = &mut self.bufs;
        let (out, spare) = if in_a { (a, b) } else { (b, a) };
        if fill && kept && crate::builtin::fill(self.version.protocol, out, spare)? {
            return Ok(Some(spare));
        }
        Ok(kept.then_some(out))
    }

    /// Follows the packs the server offers (`body`: a configuration packet). Returns whether it
    /// is the `registry_data` of a client that did not confirm its core pack.
    fn known_packs(&self, body: &[u8]) -> Result<bool> {
        use ids::configuration::clientbound as cb;
        let mut r = Reader::new(body);
        let id = r.varint()?;
        if id != cb::SELECT_KNOWN_PACKS && id != cb::REGISTRY_DATA {
            return Ok(false);
        }
        let mut packs = self.packs.lock().unwrap_or_else(PoisonError::into_inner);
        if id == cb::REGISTRY_DATA {
            return Ok(packs.unconfirmed);
        }
        let fields = r.rest().to_vec();
        let vanilla = crate::common::packs(&mut r)?
            .iter()
            .all(|p| p.0 == "minecraft");
        packs.offered = vanilla.then_some(fields);
        packs.unconfirmed = false;
        Ok(false)
    }

    /// Translates a shared packet: once for all receivers of this version when the translation
    /// is stateless, else for this connection. The shared one comes as the frame `frame` built
    /// when it reaches the compression `threshold`. Packets that fail to translate are dropped.
    pub fn translate_shared<'s>(
        &'s mut self,
        packet: &'s SharedPacket,
        threshold: Option<usize>,
        frame: impl FnOnce(&[u8]) -> Vec<u8>,
    ) -> Option<Encoded<'s>> {
        let id = packet.id();
        // The body of a cached chunk packet is not at hand: only asked for where it is read.
        if id.is_some_and(tracked) {
            self.track(packet.body());
        }
        let cacheable = self.state == State::Play
            && id.is_some_and(|id| self.steps.iter().all(|s| s.stateless(State::Play, id)));
        let version = self.version;
        let log = |e| {
            log::debug!(
                "multiversion: dropped an untranslatable packet {:#04x} for {}: {e}",
                id.unwrap_or(-1),
                version.id
            );
        };
        if cacheable {
            let translate = |body: &[u8]| match self.run(body) {
                Ok(out) => out.map(<[u8]>::to_vec),
                Err(e) => {
                    log(e);
                    None
                }
            };
            if let Some(cached) = packet.translated(version.protocol, threshold, translate, frame) {
                return cached;
            }
        }
        match self.run(packet.body()) {
            Ok(out) => out.map(Encoded::Body),
            Err(e) => {
                log(e);
                None
            }
        }
    }
}

/// Whether [`Adapter::track`] reads the clientbound play packet `id`.
fn tracked(id: i32) -> bool {
    use ids::play::clientbound as cb;
    matches!(id, cb::ADD_ENTITY | cb::REMOVE_ENTITIES | cb::LOGIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A step left out for a packet would have changed nothing but the packet's id and would
    /// have sent nothing besides, whatever the packet's fields are.
    #[test]
    fn plain_packets_only_change_their_id() {
        let oldest = crate::SUPPORTED.last().unwrap();
        let texts = crate::language::Texts::new(oldest.protocol, None);
        let mut adapter = Adapter::new(*oldest, State::Play, None, texts).clientbound;
        assert_eq!(adapter.steps.len(), adapter.plain.len());
        let mut plain = 0;
        let mut seed = 7u64;
        for k in 0..adapter.steps.len() {
            let (lower, newer) = adapter.steps.split_at_mut(k + 1);
            let step = lower.last_mut().unwrap();
            let ids = *adapter.plain.get(k).unwrap();
            for id in 0..i32::try_from(PLAIN_IDS).unwrap() {
                let Some(older) = crate::table::lookup(ids, id) else {
                    continue;
                };
                plain += 1;
                for len in [0, 1, 9, 200] {
                    let fields: Vec<u8> = (0..len)
                        .map(|_| {
                            seed ^= seed << 13;
                            seed ^= seed >> 7;
                            seed ^= seed << 17;
                            seed.to_le_bytes()[0]
                        })
                        .collect();
                    let packet = |id| {
                        let mut body = Vec::new();
                        write_varint(&mut body, id);
                        body.extend_from_slice(&fields);
                        body
                    };
                    let ctx = Ctx {
                        entities: &adapter.entities,
                        newer,
                        extra: &adapter.extra,
                        replies: &adapter.replied,
                    };
                    let mut out = Vec::new();
                    let kept = step.translate(State::Play, &packet(id), &mut out, &ctx);
                    assert!(kept.is_ok_and(|kept| kept), "step {k}, packet {id:#x}");
                    assert_eq!(out, packet(older), "step {k}, packet {id:#x}");
                    assert!(
                        adapter.extra.borrow().is_empty() && adapter.replied.borrow().is_empty()
                    );
                }
            }
        }
        assert!(
            plain > 30 * adapter.steps.len(),
            "{plain} packets are left alone"
        );
    }
}
