//! Chat handlers beside the ticks: a handler that waits holds up only its player's messages, and
//! nothing of the server hangs on it when the plugin or the server ends.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use rsa::pkcs8::EncodePublicKey as _;
use rsa::{Pkcs1v15Sign, PrivateKey, PublicKey};
use sha2::{Digest as _, Sha256};
use soulshale_game::player::{ChatSession, ServicesKeys, now_millis};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, ConcurrentPlugin, Owner, abi, event, scheduler};
use soulshale_protocol::chat::{
    ArgumentSignature, ChatSessionData, LastSeenUpdate, MessageSignature,
};
use soulshale_protocol::packets::play::clientbound::PlayerChat;
use soulshale_protocol::packets::play::serverbound::{
    Chat, ChatCommand, ChatCommandSigned, DigAction, PlayerActionPacket, PlayerLoaded,
};
use soulshale_protocol::sets::{ClientboundPlay, ServerboundPlay};
use soulshale_protocol::{Inbound, InboundSender};

use super::*;

const ALEX: u128 = 0x2909;
const BEA: u128 = 0x290A;
/// How long a test waits for what takes no work: a hang ends in a message of its own.
const LIMIT: Duration = Duration::from_secs(60);

/// Handlers of "wait ..." messages return once this is set.
static GO: AtomicBool = AtomicBool::new(false);
static WAITING: AtomicU32 = AtomicU32::new(0);
/// The messages whose handler ended, with the name of its thread.
static HANDLED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
/// A lock the chat handler shares with a task and the handlers of the tick.
static SHARED: Mutex<u32> = Mutex::new(0);
/// How often a handler of the tick got that lock.
static LOCKED: AtomicU32 = AtomicU32::new(0);
/// How often a chat handler read a slot twice in a short time, and how often it changed meanwhile.
static LOOKS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// The thread that ran the task a chat handler waited for.
static TASK_RAN: AtomicBool = AtomicBool::new(false);

fn chat(ctx: &Ctx<'_>, e: &event::PlayerTextEvent<'_>) -> soulshale_plugin::Result<()> {
    let (text, player) = (e.text().to_owned(), ctx.player(e.player()));
    if text.starts_with("wait") {
        WAITING.fetch_add(1, Ordering::SeqCst);
        while !GO.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        // Answered by the world, wherever that is now.
        player.slot("container.0")?;
    }
    if text.starts_with("give") {
        for _ in 0..20 {
            player.give(&ItemStack::of("minecraft:diamond", 1)?)?;
        }
    }
    if text.starts_with("look") {
        // More often when a busy machine put the thread aside each time.
        let until = Instant::now() + LIMIT / 4;
        let mut looks = 0;
        while looks < 100 || LOOKS[0].load(Ordering::SeqCst) == 0 && Instant::now() < until {
            looks += 1;
            // Before the first call: the time the world stays for may run from its end.
            let asked = Instant::now();
            let stack = player.slot("weapon.mainhand")?;
            let start = Instant::now();
            // What a plugin does before it sets the slot.
            while start.elapsed() < Duration::from_micros(40) {}
            let now = player.slot("weapon.mainhand")?;
            // The world stays with the handler that long. A busy machine may put it aside.
            if asked.elapsed() < Duration::from_micros(200) {
                LOOKS[0].fetch_add(1, Ordering::SeqCst);
                if stack.count()? != now.count()? {
                    LOOKS[1].fetch_add(1, Ordering::SeqCst);
                }
            }
            std::thread::sleep(Duration::from_micros(300));
        }
    }
    if text.starts_with("sync") {
        WAITING.fetch_add(1, Ordering::SeqCst);
        while !GO.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
        between_ticks()?;
        while !TASK_RAN.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    if text.starts_with("lock") {
        let mut shared = SHARED.lock().unwrap();
        // With the lock that a world's thread may wait for.
        player.slot("container.0")?;
        std::thread::sleep(Duration::from_millis(2));
        player.slot("container.0")?;
        *shared += 1;
    }
    let thread = std::thread::current().name().unwrap_or("").to_owned();
    HANDLED.lock().unwrap().push((text, thread));
    Ok(())
}

/// A task for the server's thread as soon as it is between ticks, as Bukkit's synchronous chat
/// events use it.
fn between_ticks() -> soulshale_plugin::Result<()> {
    extern "C" fn run(_: *mut std::ffi::c_void, _: abi::Ctx) -> abi::Status {
        TASK_RAN.store(true, Ordering::SeqCst);
        abi::status::OK
    }
    let spec = abi::scheduler::TaskSpec {
        size: abi::size_of::<abi::scheduler::TaskSpec>(),
        owner: abi::Owner {
            kind: abi::owner::GLOBAL,
            world: abi::WorldHandle::NONE,
            entity: abi::Uuid::from_u128(0),
            pos: abi::BlockPos { x: 0, y: 0, z: 0 },
        },
        delay_ticks: 0,
        period_ticks: 0,
        run,
        drop: None,
        user: std::ptr::null_mut(),
        retired: None,
        flags: abi::scheduler::task_flag::BETWEEN_TICKS,
    };
    // SAFETY: the function uses no user data.
    unsafe { soulshale_plugin::raw::scheduler::schedule(&spec) }.map(drop)
}

fn lock_in_tick() {
    *SHARED.lock().unwrap() += 1000;
    LOCKED.fetch_add(1, Ordering::SeqCst);
}

struct Chats;

impl ConcurrentPlugin for Chats {
    fn load(load: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        let on = load.on::<event::PlayerChat>().beside_ticks();
        on.handle(|_, ctx, e| chat(ctx, e))?;
        // One in the world's own tick, one with all worlds lent.
        (load.on::<event::EntityPickupItem>()).handle(|_, _, _| {
            lock_in_tick();
            Ok(())
        })?;
        (load.on::<event::PlayerSwapHands>()).handle(|_, _, _| {
            lock_in_tick();
            Ok(())
        })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Chats>>()
}

/// What a client gets.
#[derive(Default)]
pub(super) struct Client(pub(super) Mutex<Vec<Vec<u8>>>);

impl soulshale_game::player::PacketSink for Client {
    fn send_body(&self, body: Vec<u8>) -> bool {
        self.0.lock().unwrap().push(body);
        true
    }
    fn send_shared(&self, packet: &Arc<soulshale_protocol::SharedPacket>) -> bool {
        self.send_body(packet.body().to_vec())
    }
    fn close(&self) {}
    fn is_closed(&self) -> bool {
        false
    }
    fn latency_ms(&self) -> u32 {
        0
    }
}

impl Client {
    /// The players' messages so far.
    fn chat(&self) -> Vec<PlayerChat> {
        let packets = self.0.lock().unwrap();
        (packets.iter())
            .filter_map(|body| match ClientboundPlay::decode(body).ok()? {
                ClientboundPlay::PlayerChat(message) => Some(message),
                _ => None,
            })
            .collect()
    }

    fn texts(&self) -> Vec<String> {
        self.chat().into_iter().map(|m| m.content).collect()
    }

    /// The messages that came without a sender.
    fn disguised(&self) -> usize {
        let packets = self.0.lock().unwrap();
        (packets.iter())
            .filter(|b| {
                matches!(
                    ClientboundPlay::decode(b),
                    Ok(ClientboundPlay::DisguisedChat(_))
                )
            })
            .count()
    }
}

struct Setup {
    dir: PathBuf,
    server: Server,
    alex: InboundSender,
    bea: InboundSender,
    clients: [Arc<Client>; 2],
}

/// A server with the plugin, and Alex and Bea in its overworld.
fn setup(name: &str, parallel: bool) -> Setup {
    let toml = format!("[performance.tick]\nparallel-dimensions = {parallel}\n");
    let (dir, mut server) = start(&format!("chat-beside-{name}"), &toml);
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"chats\"\nname = \"chats\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"l\"\nthreading = \"concurrent\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.enable_linked("chats", &mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    let clients = [Arc::new(Client::default()), Arc::new(Client::default())];
    let home = ("minecraft:overworld", [8.5, 180.0, 8.5], [0.0, 0.0]);
    let mut join = |name, uuid, client: &Arc<Client>| {
        server.join_new_at(name, uuid, Some(client.clone()), 2, home)
    };
    let alex = join("Alex", ALEX, &clients[0]);
    let bea = join("Bea", BEA, &clients[1]);
    let deadline = Instant::now() + WAIT;
    while [ALEX, BEA].iter().any(|uuid| {
        !travel::on(&mut server, WorldId(0), |w| {
            w.entities().player_by_uuid(*uuid).is_some()
        })
    }) {
        assert!(Instant::now() < deadline, "the players join");
        server.step_once();
    }
    // Before that the server ignores what they do with their hands.
    for inbound in [&alex, &bea] {
        send(inbound, ServerboundPlay::PlayerLoaded(PlayerLoaded));
    }
    Setup {
        dir,
        server,
        alex,
        bea,
        clients,
    }
}

fn unseen() -> LastSeenUpdate {
    LastSeenUpdate {
        offset: 0,
        acknowledged: [0; 3],
        checksum: 0,
    }
}

fn send(inbound: &InboundSender, packet: ServerboundPlay) {
    assert!(inbound.try_send(Inbound { seq: 0, packet }));
}

fn say(inbound: &InboundSender, text: &str) {
    send(
        inbound,
        ServerboundPlay::Chat(Box::new(Chat {
            message: text.to_owned(),
            timestamp: 0,
            salt: 0,
            signature: None,
            last_seen: unseen(),
        })),
    );
}

fn command(inbound: &InboundSender, command: &str) {
    let command = command.to_owned();
    send(
        inbound,
        ServerboundPlay::ChatCommand(ChatCommand { command }),
    );
}

fn act(inbound: &InboundSender, action: DigAction) {
    send(
        inbound,
        ServerboundPlay::PlayerAction(PlayerActionPacket {
            action,
            pos: soulshale_base::BlockPos::new(0, 0, 0),
            direction: 0,
            sequence: 0,
        }),
    );
}

/// Ticks until `done`.
fn step_until(server: &mut Server, what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + LIMIT;
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        server.step_once();
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn waits(count: u32) -> bool {
    WAITING.load(Ordering::SeqCst) == count
}

fn handled() -> Vec<String> {
    let handled = HANDLED.lock().unwrap();
    handled.iter().map(|(text, _)| text.clone()).collect()
}

impl Setup {
    fn end(self) {
        self.server.shutdown();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn worlds_tick_on(name: &str, parallel: bool) {
    let mut s = setup(name, parallel);
    say(&s.alex, "wait");
    say(&s.alex, "second");
    step_until(&mut s.server, "the handler runs", || waits(1));
    let ages = |server: &mut Server| {
        [WorldId(0), WorldId(1)].map(|w| travel::on(server, w, |w| w.level_mut().game_time()))
    };
    let before = ages(&mut s.server);
    // Unsigned, so without a sender for the clients: nothing to keep in order.
    command(&s.alex, "msg Bea whisper");
    say(&s.alex, "third");
    say(&s.bea, "hello");
    for _ in 0..20 {
        s.server.step_once();
    }
    assert_eq!(ages(&mut s.server), before.map(|age| age + 20));
    let [alex, bea] = s.clients.clone();
    // The other player's message does not wait for Alex's.
    step_until(&mut s.server, "Bea's message arrives", || {
        alex.texts() == ["hello"]
    });
    assert_eq!(bea.texts(), ["hello"]);
    assert_eq!(bea.disguised(), 1);
    GO.store(true, Ordering::SeqCst);
    let all = ["hello", "wait", "second", "third"];
    step_until(&mut s.server, "all arrives", || {
        alex.texts().len() == 4 && bea.texts().len() == 4
    });
    assert_eq!(alex.texts(), all);
    assert_eq!(bea.texts(), all);
    let threads: Vec<String> = (HANDLED.lock().unwrap().iter())
        .map(|(_, thread)| thread.clone())
        .collect();
    assert!(
        threads.iter().all(|t| t.starts_with("soulshale-chat-")),
        "{threads:?}"
    );
    assert!(!s.server.global.chats.has(ALEX));
    s.end();
}

#[test]
fn worlds_tick_on_beside_a_chat_handler() {
    if own_process::is_own(module_path!(), "worlds_tick_on_beside_a_chat_handler") {
        worlds_tick_on("ticks", false);
    }
}

#[test]
fn parallel_worlds_tick_on_beside_a_chat_handler() {
    if own_process::is_own(
        module_path!(),
        "parallel_worlds_tick_on_beside_a_chat_handler",
    ) {
        worlds_tick_on("parallel", true);
    }
}

/// `PlayerChatMessage.updateSignature`: the bytes a client signs, and the others check.
fn signed_bytes(index: i32, text: &str, timestamp: i64) -> Vec<u8> {
    let mut out = 1i32.to_be_bytes().to_vec();
    out.extend_from_slice(&ALEX.to_be_bytes());
    out.extend_from_slice(&SESSION.to_be_bytes());
    out.extend_from_slice(&index.to_be_bytes());
    out.extend_from_slice(&0i64.to_be_bytes());
    out.extend_from_slice(&(timestamp / 1000).to_be_bytes());
    out.extend_from_slice(&i32::try_from(text.len()).unwrap().to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(&0i32.to_be_bytes());
    out
}

const SESSION: u128 = 99;

/// `/msg` behind a message that waits for a plugin: the receiving client checks every signature
/// and that the index in the sender's chain only grows (`SignedMessageValidator.KeyBased`).
#[test]
fn a_signed_command_keeps_its_place_behind_a_waiting_message() {
    if !own_process::is_own(
        module_path!(),
        "a_signed_command_keeps_its_place_behind_a_waiting_message",
    ) {
        return;
    }
    let mut s = setup("signed", false);
    let key = |bits| {
        PrivateKey::new(&mut soulshale_platform::random::SystemRng::default(), bits).unwrap()
    };
    let (services, player) = (key(1024), key(2048));
    let der = |key: &PublicKey| key.to_public_key_der().unwrap().into_vec();
    let (expires_at, public_key) = (now_millis() + 3_600_000, der(&player.to_public_key()));
    let mut payload = ALEX.to_be_bytes().to_vec();
    payload.extend_from_slice(&expires_at.to_be_bytes());
    payload.extend_from_slice(&public_key);
    let data = ChatSessionData {
        session_id: soulshale_protocol::types::Uuid(SESSION),
        expires_at,
        public_key,
        key_signature: services
            .sign(
                Pkcs1v15Sign::new::<sha1::Sha1>(),
                &sha1::Sha1::digest(&payload),
            )
            .unwrap(),
    };
    let keys = ServicesKeys::from_der([der(&services.to_public_key()).as_slice()]);
    let session = ChatSession::validate(data, ALEX, &keys).unwrap();
    travel::on(&mut s.server, WorldId(0), |w| {
        let entities = &mut w.level_mut().entities;
        let id = entities.player_by_uuid(ALEX).unwrap();
        let connection = &mut entities.player_mut(id).unwrap().connection;
        connection.chat.chain.reset(session);
    });
    let now = now_millis();
    let sign = |index, text: &str| {
        let digest = Sha256::digest(signed_bytes(index, text, now));
        let bytes = player.sign(Pkcs1v15Sign::new::<Sha256>(), &digest).unwrap();
        MessageSignature(Box::new(bytes.try_into().unwrap()))
    };
    let say = |index, text: &str| {
        ServerboundPlay::Chat(Box::new(Chat {
            message: text.to_owned(),
            timestamp: now,
            salt: 0,
            signature: Some(sign(index, text)),
            last_seen: unseen(),
        }))
    };
    send(&s.alex, say(0, "wait"));
    step_until(&mut s.server, "the handler runs", || waits(1));
    send(
        &s.alex,
        ServerboundPlay::ChatCommandSigned(Box::new(ChatCommandSigned {
            command: "msg Bea psst".to_owned(),
            timestamp: now,
            salt: 0,
            argument_signatures: vec![ArgumentSignature {
                name: "message".to_owned(),
                signature: sign(1, "psst"),
            }],
            last_seen: unseen(),
        })),
    );
    send(&s.alex, say(2, "last"));
    for _ in 0..10 {
        s.server.step_once();
    }
    let bea = Arc::clone(&s.clients[1]);
    assert_eq!(bea.texts(), [""; 0], "nothing overtakes the message");
    GO.store(true, Ordering::SeqCst);
    step_until(&mut s.server, "all arrives", || bea.chat().len() == 3);
    let mut last = -1;
    for message in bea.chat() {
        assert!(message.index > last, "{message:?}");
        last = message.index;
        let digest = Sha256::digest(signed_bytes(last, &message.content, message.timestamp));
        let signature = message.signature.expect("signed");
        let key = player.to_public_key();
        key.verify(Pkcs1v15Sign::new::<Sha256>(), &digest, &signature.0[..])
            .expect("the client accepts it");
    }
    assert_eq!(bea.texts(), ["wait", "psst", "last"]);
    s.end();
}

/// The message whose handler runs is still shown, without its sender's session; the ones behind it
/// are dropped.
#[test]
fn a_player_leaves_while_its_chat_handler_waits() {
    if !own_process::is_own(
        module_path!(),
        "a_player_leaves_while_its_chat_handler_waits",
    ) {
        return;
    }
    let mut s = setup("leaves", false);
    say(&s.alex, "wait");
    say(&s.alex, "second");
    step_until(&mut s.server, "the handler runs", || waits(1));
    let Setup {
        dir,
        mut server,
        alex,
        bea: _bea,
        clients,
    } = s;
    drop(alex);
    let global = Arc::clone(&server.global);
    step_until(&mut server, "the player leaves", || {
        !global.roster.players.uuids().iter().any(|u| u.0 == ALEX)
    });
    assert!(!global.chats.has(ALEX), "back again, its messages go on");
    GO.store(true, Ordering::SeqCst);
    step_until(&mut server, "the message ends", || global.chats.is_over());
    let bea = &clients[1];
    assert_eq!(bea.disguised(), 1);
    assert_eq!(bea.texts(), [""; 0]);
    // Its handler asked for a player that is gone.
    assert_eq!(handled(), [""; 0]);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// Lets the waiting handler go after a while, from outside.
fn go_later() -> std::thread::JoinHandle<()> {
    soulshale_platform::thread::named("go".to_owned())
        .spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            GO.store(true, Ordering::SeqCst);
        })
        .unwrap()
}

/// `disable` waits for the handler, whose question the lent world answers meanwhile.
fn plugin_ends(name: &str, parallel: bool) {
    let mut s = setup(name, parallel);
    say(&s.alex, "wait");
    say(&s.alex, "second");
    step_until(&mut s.server, "the handler runs", || waits(1));
    let host = s.server.global.plugin.plugins.clone();
    // Not before the plugin is off: a busy machine may take long to get there.
    let ends = host.clone();
    let go = soulshale_platform::thread::named("go".to_owned())
        .spawn(move || {
            while ends.plugins().iter().any(|id| id == "chats") {
                std::thread::sleep(Duration::from_millis(1));
            }
            std::thread::sleep(Duration::from_millis(100));
            let start = Instant::now();
            GO.store(true, Ordering::SeqCst);
            start
        })
        .unwrap();
    let off = host.turn_off(
        "chats",
        &mut lent::LentWorlds::new(&mut s.server),
        Box::new(|_| {}),
    );
    assert_eq!(off, Ok(None));
    let end = Instant::now();
    assert_eq!(handled(), ["wait"], "its handler ended before");
    let took = end - go.join().unwrap();
    assert!(took < Duration::from_secs(4), "within the limit: {took:?}");
    // The message behind it has no handler left.
    let bea = Arc::clone(&s.clients[1]);
    step_until(&mut s.server, "both arrive", || bea.texts().len() == 2);
    assert_eq!(bea.texts(), ["wait", "second"]);
    assert_eq!(handled(), ["wait"]);
    s.end();
}

#[test]
fn a_plugin_ends_while_its_chat_handler_waits() {
    if own_process::is_own(module_path!(), "a_plugin_ends_while_its_chat_handler_waits") {
        plugin_ends("disable", false);
    }
}

#[test]
fn a_plugin_ends_in_parallel_worlds_while_its_chat_handler_waits() {
    if own_process::is_own(
        module_path!(),
        "a_plugin_ends_in_parallel_worlds_while_its_chat_handler_waits",
    ) {
        plugin_ends("disable-parallel", true);
    }
}

#[test]
fn the_server_stops_while_a_chat_handler_waits() {
    if !own_process::is_own(
        module_path!(),
        "the_server_stops_while_a_chat_handler_waits",
    ) {
        return;
    }
    let mut s = setup("stop", true);
    say(&s.alex, "wait");
    say(&s.alex, "second");
    step_until(&mut s.server, "the handler runs", || waits(1));
    let (go, bea, start) = (go_later(), Arc::clone(&s.clients[1]), Instant::now());
    s.end();
    assert!(start.elapsed() < LIMIT, "no hang");
    go.join().unwrap();
    assert_eq!(handled(), ["wait"]);
    assert_eq!(bea.texts(), ["wait"]);
}

/// A handler waits for a task on the server's thread, as Paper's synchronous chat events do: the
/// stop runs it, so the message is still sent and the stop does not wait for its limit.
#[test]
fn the_server_stops_while_a_chat_handler_waits_for_its_thread() {
    if !own_process::is_own(
        module_path!(),
        "the_server_stops_while_a_chat_handler_waits_for_its_thread",
    ) {
        return;
    }
    let mut s = setup("stop-task", true);
    say(&s.alex, "sync");
    step_until(&mut s.server, "the handler runs", || waits(1));
    let (go, bea, start) = (go_later(), Arc::clone(&s.clients[1]), Instant::now());
    s.end();
    assert!(start.elapsed() < LIMIT, "no hang");
    go.join().unwrap();
    assert_eq!(bea.texts(), ["sync"]);
}

/// A handler that never ends costs the stop its limits and nothing else.
#[test]
fn the_server_stops_without_a_chat_handler_that_hangs() {
    if !own_process::is_own(
        module_path!(),
        "the_server_stops_without_a_chat_handler_that_hangs",
    ) {
        return;
    }
    let mut s = setup("hangs", false);
    say(&s.alex, "wait");
    step_until(&mut s.server, "the handler runs", || waits(1));
    let start = Instant::now();
    s.end();
    assert!(start.elapsed() >= Duration::from_secs(5));
    assert!(start.elapsed() < Duration::from_secs(30), "no hang");
    assert_eq!(handled(), [""; 0]);
}

/// A chat handler asks the world while it holds a lock that a task on the world's thread waits
/// for: the waiting thread lends its world.
fn shared_lock(name: &str, parallel: bool) {
    let mut s = setup(name, parallel);
    scheduler::every(Owner::of_entity(abi::Uuid::from_u128(ALEX)), 1, 1, |_| {
        *SHARED.lock().unwrap() += 1000;
        Ok(())
    })
    .unwrap();
    // Fewer than the spam limit kicks for.
    for i in 0..8 {
        say(&s.alex, &format!("lock {i}"));
        say(&s.bea, &format!("lock {i}"));
        for _ in 0..5 {
            act(&s.alex, DigAction::SwapItemWithOffhand);
            s.server.run_console_command(
                "execute at Alex run summon item ~ ~ ~ {Item:{id:dirt,count:1},PickupDelay:0s}",
            );
            s.server.step_once();
        }
    }
    step_until(&mut s.server, "every handler ends", || {
        handled().len() == 16
    });
    assert_eq!(*SHARED.lock().unwrap() % 1000, 16);
    let locked = LOCKED.load(Ordering::SeqCst);
    assert!(locked >= 60, "both events ran: {locked}");
    s.end();
}

#[test]
fn a_chat_handler_and_the_tick_share_a_lock() {
    if own_process::is_own(module_path!(), "a_chat_handler_and_the_tick_share_a_lock") {
        shared_lock("lock", false);
    }
}

#[test]
fn a_chat_handler_and_a_parallel_tick_share_a_lock() {
    if own_process::is_own(
        module_path!(),
        "a_chat_handler_and_a_parallel_tick_share_a_lock",
    ) {
        shared_lock("lock-parallel", true);
    }
}

/// Items a chat handler gives while the player drops and picks up others: each exists once. And
/// what the handler read is true still when it writes.
fn items(name: &str, parallel: bool) {
    let mut s = setup(name, parallel);
    for i in 0..9 {
        let what = if i % 3 == 0 { "give" } else { "look" };
        say(&s.alex, &format!("{what} {i}"));
    }
    step_until(&mut s.server, "every handler ends", || {
        act(&s.alex, DigAction::DropItem);
        act(&s.alex, DigAction::SwapItemWithOffhand);
        handled().len() == 9
    });
    act(&s.alex, DigAction::DropAllItems);
    for _ in 0..60 {
        s.server.step_once();
    }
    let diamond = soulshale_data::item::ids::DIAMOND.0;
    let (held, lying) = travel::on(&mut s.server, WorldId(0), |w| {
        let entities = &w.level_mut().entities;
        let id = entities.player_by_uuid(ALEX).unwrap();
        let inventory = &entities.player(id).unwrap().inventory;
        let held = inventory.items.iter().chain([&inventory.offhand]);
        let lying = entities.store.ids().filter_map(|id| entities.item(id));
        let count = |stack: &soulshale_game::item::ItemStack| {
            if stack.item == diamond {
                stack.count
            } else {
                0
            }
        };
        let held: i32 = held.map(count).sum();
        (held, lying.map(|i| count(&i.stack)).sum::<i32>())
    });
    assert_eq!(held + lying, 60, "{held} held, {lying} lying");
    let [looks, changed] = LOOKS.each_ref().map(|n| n.load(Ordering::SeqCst));
    assert!(looks > 0, "the handlers looked");
    assert_eq!(changed, 0, "of {looks} slots changed in between");
    assert!(lying > 0, "the player dropped some meanwhile");
    s.end();
}

#[test]
fn a_chat_handler_gives_items_while_the_world_ticks() {
    if own_process::is_own(
        module_path!(),
        "a_chat_handler_gives_items_while_the_world_ticks",
    ) {
        items("items", false);
    }
}

#[test]
fn a_chat_handler_gives_items_while_parallel_worlds_tick() {
    if own_process::is_own(
        module_path!(),
        "a_chat_handler_gives_items_while_parallel_worlds_tick",
    ) {
        items("items-parallel", true);
    }
}

/// Notes the message; without the flag, so it needs the server.
#[allow(
    clippy::cast_ptr_alignment,
    reason = "the header is the start of a whole record of the kind"
)]
extern "C" fn notes(
    _: *mut std::ffi::c_void,
    _: abi::Ctx,
    header: *mut abi::EventHeader,
) -> abi::Status {
    // SAFETY: the host lends the whole record of the kind it was subscribed for.
    let text = unsafe {
        (*header.cast::<abi::events::PlayerTextEvent>())
            .text
            .to_str()
    };
    let thread = std::thread::current().name().unwrap_or("").to_owned();
    let text = format!("noted {}", text.unwrap());
    HANDLED.lock().unwrap().push((text, thread));
    abi::status::OK
}

/// A handler that needs the server comes while messages wait: the server handles them, in order,
/// and the chat threads take over again once it is gone.
#[test]
fn waiting_messages_go_back_to_the_server() {
    if !own_process::is_own(module_path!(), "waiting_messages_go_back_to_the_server") {
        return;
    }
    let mut s = setup("back", true);
    say(&s.alex, "wait");
    say(&s.alex, "second");
    say(&s.alex, "third");
    step_until(&mut s.server, "the handler runs", || waits(1));
    let spec = abi::events::SubscribeSpec {
        size: abi::size_of::<abi::events::SubscribeSpec>(),
        kind: abi::events::event::PLAYER_CHAT,
        priority: abi::priority::MONITOR,
        flags: 0,
        run: notes,
        drop: None,
        user: std::ptr::null_mut(),
    };
    // SAFETY: the function matches its (unused) user data.
    let id = unsafe { soulshale_plugin::raw::events::subscribe(&spec) }.unwrap();
    say(&s.alex, "fourth");
    for _ in 0..5 {
        s.server.step_once();
    }
    GO.store(true, Ordering::SeqCst);
    let bea = Arc::clone(&s.clients[1]);
    step_until(&mut s.server, "all arrives", || bea.texts().len() == 4);
    assert_eq!(bea.texts(), ["wait", "second", "third", "fourth"]);
    say(&s.alex, "fifth");
    step_until(&mut s.server, "the server handles it", || {
        bea.texts().len() == 5
    });
    soulshale_plugin::raw::events::unsubscribe(id).unwrap();
    say(&s.alex, "sixth");
    step_until(&mut s.server, "a chat thread handles it", || {
        bea.texts().len() == 6
    });
    let on_chat_thread =
        |(text, thread): &(String, String)| (text.clone(), thread.starts_with("soulshale-chat-"));
    let handled: Vec<_> = HANDLED.lock().unwrap().iter().map(on_chat_thread).collect();
    let expected = [
        ("wait", true),
        ("second", false),
        ("noted second", false),
        ("third", false),
        ("noted third", false),
        ("fourth", false),
        ("noted fourth", false),
        ("fifth", false),
        ("noted fifth", false),
        ("sixth", true),
    ];
    assert_eq!(
        handled,
        expected.map(|(text, chat)| (text.to_owned(), chat))
    );
    s.end();
}
