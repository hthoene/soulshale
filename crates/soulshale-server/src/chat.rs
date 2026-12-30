//! Chat and command requests of players, handled on their world thread after their packets
//! (Vanilla's `ServerGamePacketListenerImpl.handleChat` and friends, `PlayerList.broadcastChatMessage`).

use soulshale_command_exec::CommandFrame as _;
use soulshale_game::player::{ChatMessage, ChatRequest, MessageBody, now_millis};
use soulshale_protocol::chat::{ChatSessionData, ChatTypeBound};
use soulshale_protocol::packets::play::clientbound::{PlayerInfoUpdate, info_action};
use soulshale_protocol::text::Component;
use soulshale_world::entity::EntityId;

pub(crate) mod beside;

use crate::commands::BookAt;
use crate::global::Global;
use crate::player_list::Uuid;
use soulshale_plugin_host::{ChatPieces, ChatSignature, EventWorlds, NewText, TextDecision};

/// Handles the queued chat requests of a player in order. Players to kick are added to
/// `leaving`.
pub(crate) fn handle_requests(
    level: &mut soulshale_game::level::Level,
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    id: EntityId,
    world: crate::world::WorldId,
    leaving: &mut Vec<(EntityId, Option<Box<Component>>)>,
) {
    let entities = &mut level.entities;
    let Some(uuid) = entities.store.get(id).map(|e| e.uuid()) else {
        return;
    };
    let requests = match entities.player_mut(id) {
        Some(player) => std::mem::take(&mut player.connection.chat.requests),
        None => return,
    };
    for request in requests {
        let kicked = handle_request(level, global, frame, (id, world), uuid, request);
        // The spam kicks; a plugin may keep the player.
        if let Some(reason) = kicked.and_then(|r| {
            let cause = soulshale_abi::events::kick_cause::SPAM;
            frame.player_kick((world, Some(&mut *level)), uuid, r, cause)
        }) {
            leaving.push((id, Some(Box::new(reason))));
            return;
        }
    }
}

/// One chat request of the player `id` of `world`; a kick reason when it spams.
fn handle_request(
    level: &mut soulshale_game::level::Level,
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    (id, world): (EntityId, crate::world::WorldId),
    uuid: u128,
    request: ChatRequest,
) -> Option<Component> {
    match request {
        ChatRequest::Chat {
            message,
            timestamp,
            salt,
            signature,
            last_seen,
        } => {
            let body = MessageBody {
                content: message,
                timestamp,
                salt,
                last_seen,
            };
            chat(level, global, (id, world), uuid, signature, body)
        }
        ChatRequest::Session(data) => {
            (global.chats).in_turn(global, uuid, move |global| session(global, uuid, data));
            None
        }
        ChatRequest::Admin(request) => {
            crate::commands::handle_admin(level, global, frame, id, world, request);
            None
        }
        ChatRequest::Command { command, signed } => crate::commands::run_player_command(
            level,
            &global.parts(),
            &**frame,
            id,
            world,
            &command,
            signed.as_ref(),
        ),
        ChatRequest::OpenBook(hand) => {
            crate::commands::resolve_book(
                level,
                &global.parts(),
                &**frame,
                id,
                world,
                BookAt::Hand(hand),
            );
            None
        }
        ChatRequest::ResolveLecternBook(pos) => {
            crate::commands::resolve_book(
                level,
                &global.parts(),
                &**frame,
                id,
                world,
                BookAt::Lectern(pos),
            );
            None
        }
        ChatRequest::ResolvePlacedLecternBook(pos) => {
            crate::commands::resolve_book(
                level,
                &global.parts(),
                &**frame,
                id,
                world,
                BookAt::PlacedLectern(pos),
            );
            None
        }
    }
}

/// `handleChat` after the last-seen update: unpack the message from the chain and broadcast it.
/// Returns a kick reason when the player spams.
fn chat(
    level: &mut soulshale_game::level::Level,
    global: &Global,
    (id, world): (EntityId, crate::world::WorldId),
    uuid: u128,
    signature: Option<soulshale_protocol::chat::MessageSignature>,
    body: MessageBody,
) -> Option<Component> {
    let (name, message) = unpack(level, global, id, uuid, signature, body)?;
    if goes_beside(global, uuid) {
        let sink = std::sync::Arc::clone(&level.entities.player(id)?.connection.sink);
        // Counted now: behind a slow plugin a player could else pile up as much as it wants.
        let spam = chat_spam(level, global, id, uuid);
        let said = beside::Said {
            name,
            message,
            sink,
        };
        return (!global.chats.say(global, uuid, said, spam)).then(spamming);
    }
    // A message a plugin cancelled still counts towards the spam limit. The chat event's
    // handlers read the player's world like Paper's (on its owner, read-only).
    let hooks = crate::plugins::hooks_of_world(global, world);
    let mut view = hooks.view(soulshale_game::hooks::HookWorld::of(level));
    deliver(
        global,
        EventWorlds::Own(Some(&mut view)),
        &name,
        uuid,
        message,
    );
    chat_spam(level, global, id, uuid)
}

/// The player's name and its message unpacked from its chain; `None` when it does not decode
/// (the player was told).
fn unpack(
    level: &mut soulshale_game::level::Level,
    global: &Global,
    id: EntityId,
    uuid: u128,
    signature: Option<soulshale_protocol::chat::MessageSignature>,
    body: MessageBody,
) -> Option<(String, ChatMessage)> {
    let player = level.entities.player_mut(id)?;
    let name = player.profile.name.clone();
    // Virtual connections (Bedrock players) cannot sign; their identity is vouched for.
    let enforce = global.roster.chat.enforce_secure && !player.connection.is_virtual;
    let unpacked = player
        .connection
        .chat
        .chain
        .unpack(uuid, signature, body, enforce);
    match unpacked {
        Ok(message) => Some((name, message)),
        Err(e) => {
            decode_failure(player.connection.sink.as_ref(), &name, e);
            None
        }
    }
}

/// A delivered chat message counts towards the player's spam limit: the kick reason once it
/// spams.
pub(crate) fn chat_spam(
    level: &mut soulshale_game::level::Level,
    global: &Global,
    id: EntityId,
    uuid: u128,
) -> Option<Component> {
    let player = level.entities.player_mut(id)?;
    let spam = &mut player.connection.chat.chat_spam;
    spam.increment();
    (!spam.is_under_threshold() && global.roster.access.op_level(uuid).is_none()).then(spamming)
}

fn spamming() -> Component {
    Component::translatable("disconnect.spam", vec![])
}

/// Whether a chat message of the player goes into its chain ([`beside`]): its plugin handlers
/// may run beside the ticks, or earlier messages of the player still wait there.
fn goes_beside(global: &Global, uuid: u128) -> bool {
    global.plugin.plugins.chat_runs_beside() || global.chats.has(uuid)
}

/// Whether a chat message of the player waits for the joint input phase: plugins hear it, and one
/// of them needs the server to wait for it.
pub(crate) fn waits_for_server(global: &Global, uuid: u128) -> bool {
    use soulshale_abi::events::event::PLAYER_CHAT;
    global.plugin.plugins.wants(PLAYER_CHAT) && !goes_beside(global, uuid)
}

/// What the server does with a player's chat request in the joint input phase.
pub(crate) enum JointRequest {
    /// Handled in the player's world; a kick reason when it spams.
    Done(Option<Component>),
    /// A chat message whose event and broadcast run with every world lent
    /// ([`deliver`]), then [`chat_spam`].
    Chat { name: String, message: ChatMessage },
    /// A command whose event runs with every world lent, then in the player's world.
    Command(soulshale_command_exec::ReadyCommand),
    /// A plugin message for the plugins, with every world lent.
    PluginMessage { channel: String, data: Vec<u8> },
}

/// Takes the next chat request of the player `id` of `world` in the joint input phase: handled
/// here unless a plugin listens to its event. `None` when none is left.
pub(crate) fn next_joint_request(
    level: &mut soulshale_game::level::Level,
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    (id, world): (EntityId, crate::world::WorldId),
) -> Option<JointRequest> {
    use soulshale_abi::events::event;
    let uuid = level.entities.store.get(id)?.uuid();
    let requests = &mut level.entities.player_mut(id)?.connection.chat.requests;
    if requests.is_empty() {
        return None;
    }
    let request = requests.remove(0);
    let plugins = &global.plugin.plugins;
    Some(match request {
        ChatRequest::Chat {
            message,
            timestamp,
            salt,
            signature,
            last_seen,
        } if waits_for_server(global, uuid) => {
            let body = MessageBody {
                content: message,
                timestamp,
                salt,
                last_seen,
            };
            match unpack(level, global, id, uuid, signature, body) {
                Some((name, message)) => JointRequest::Chat { name, message },
                None => JointRequest::Done(None),
            }
        }
        ChatRequest::Command { command, signed } if plugins.wants(event::PLAYER_COMMAND) => {
            match soulshale_command_exec::prepare_player_command(
                level,
                &global.parts(),
                &**frame,
                id,
                world,
                &command,
                signed.as_ref(),
            ) {
                Ok(ready) => JointRequest::Command(ready),
                Err(kick) => JointRequest::Done(kick.map(|k| *k)),
            }
        }
        ChatRequest::Admin(soulshale_game::player::AdminRequest::PluginMessage {
            channel,
            data,
        }) if plugins.wants_channel(&channel) => JointRequest::PluginMessage { channel, data },
        request => JointRequest::Done(handle_request(
            level,
            global,
            frame,
            (id, world),
            uuid,
            request,
        )),
    })
}

/// Bukkit's `Player.chat` by a plugin: `text` as an unsigned message of the player
/// (`PlayerChatMessage.unsigned`), delivered like the player's own; `world` is the player's
/// world, lent by the calling plugin's owner.
pub(crate) fn plugin_chat(
    global: &Global,
    world: &mut dyn soulshale_plugin_host::api::World,
    name: &str,
    uuid: u128,
    text: &str,
) {
    deliver(
        global,
        EventWorlds::Own(Some(world)),
        name,
        uuid,
        ChatMessage::unsigned(uuid, text.to_owned()),
    );
}

/// The chat event (with the worlds its handlers use), then the broadcast of a player's message;
/// `false` when a plugin cancelled it.
pub(crate) fn deliver(
    global: &Global,
    world: EventWorlds<'_>,
    name: &str,
    uuid: u128,
    message: ChatMessage,
) -> bool {
    let plugins = &global.plugin.plugins;
    let mut decision = TextDecision::default();
    if plugins.wants(soulshale_abi::events::event::PLAYER_CHAT) {
        let (text, signature) = (message.decorated_content().plain(), signature(&message));
        decision = plugins.player_chat(world, uuid, name, &text, signature, &online(global));
    }
    if decision.cancelled {
        return false;
    }
    show(global, name, uuid, message, decision);
    true
}

/// [`deliver`] on a chat thread. The message again, and nothing happened, when one of its handlers
/// needs the server to wait for it.
fn deliver_beside(global: &Global, uuid: u128, mut said: beside::Said) -> Option<beside::Said> {
    let (text, signature) = (
        said.message.decorated_content().plain(),
        signature(&said.message),
    );
    let (plugins, to) = (&global.plugin.plugins, online(global));
    let Some(decision) = plugins.player_chat_beside(uuid, &said.name, &text, signature, &to) else {
        return Some(said);
    };
    if decision.cancelled {
        return None;
    }
    // The clients check a message against the session of its sender. When that is over, they
    // would show an error in its place, so it goes as a message without a sender.
    let connection = global.roster.players.connection(Uuid(uuid));
    if !connection.is_some_and(|(sink, _)| std::sync::Arc::ptr_eq(&sink, &said.sink)) {
        said.message.sender = 0;
    }
    show(global, &said.name, uuid, said.message, decision);
    None
}

/// Everyone a chat message may go to.
fn online(global: &Global) -> Vec<u128> {
    global.roster.players.uuids().iter().map(|u| u.0).collect()
}

fn signature(message: &ChatMessage) -> ChatSignature<'_> {
    let signature = message.signature.as_ref();
    signature.map_or_else(ChatSignature::default, |s| ChatSignature {
        bytes: s.0.as_slice(),
        timestamp: message.body.timestamp,
        salt: message.body.salt,
    })
}

/// Sends a player's message as the plugins want it (Bukkit's `AsyncPlayerChatEvent`): a new text
/// is shown as its unsigned content (`PlayerChatMessage.withUnsignedContent`), the signature
/// stays. A whole line (a plugin's chat format) goes with the raw chat type, like Paper; so do
/// the lines of a renderer (Paper's `ChatRenderer`), one per viewer. Additions go into the chat
/// type around the line ([`Frames`]).
fn show(global: &Global, name: &str, uuid: u128, mut message: ChatMessage, decision: TextDecision) {
    let frames = Frames::new(global, chat_name(global, name, uuid), &decision.pieces);
    let line = decision.line && decision.text.is_some();
    if let Some(text) = &decision.text {
        message.unsigned_content = Some(crate::plugins::new_component(text));
    }
    let to = decision.recipients;
    if let Some(renderer) = decision.renderer {
        let to = to.unwrap_or_else(|| global.roster.players.uuids().iter().map(|u| u.0).collect());
        let logged = !decision.unlogged;
        render_chat(
            global,
            &renderer,
            (name, uuid),
            (&message, &frames),
            &to,
            logged,
        );
        return;
    }
    if !decision.unlogged {
        frames.log(global, &message, line);
    }
    let players = &global.roster.players;
    let max = global.roster.chat.max_pending_messages;
    match (frames.chat_type(line), to) {
        (Some(chat_type), None) => players.broadcast_chat(&message, chat_type, max),
        (Some(chat_type), Some(to)) => {
            for viewer in to {
                players.send_chat(Uuid(viewer), &message, chat_type, max);
            }
        }
        (None, None) => players.broadcast_system(frames.system(&message, line), false, None),
        (None, Some(to)) => {
            let text = frames.system(&message, line);
            for viewer in to {
                players.send_system(Uuid(viewer), text.clone());
            }
        }
    }
}

/// How the lines of one message reach the clients. What plugins add around the line is no part of
/// the message: it goes into the chat type's parameters, so the message stays as it was signed
/// and clients that show only signed content still show the additions.
struct Frames {
    /// The sender's name.
    name: Component,
    /// The additions before and after the line, if there are any.
    around: Option<(Component, Component)>,
    /// The chat type of a line with the sender's name; `None` in the `vanilla` profile with
    /// additions: the line goes as a system message.
    named: Option<ChatTypeBound>,
    /// The chat type of a whole line a plugin wrote; `None` in the `vanilla` profile, as above.
    bare: Option<ChatTypeBound>,
}

impl Frames {
    fn new(global: &Global, name: Component, pieces: &ChatPieces) -> Frames {
        let types = &global.roster.chat_types;
        if pieces.is_empty() {
            let bound = |chat_type| ChatTypeBound {
                chat_type,
                name: name.clone(),
                target_name: None,
            };
            return Frames {
                named: Some(bound(types.chat)),
                bare: types.raw.map(bound),
                around: None,
                name,
            };
        }
        let joined = |texts: &[NewText]| {
            let texts = texts.iter().map(crate::plugins::new_component);
            texts.fold(Component::empty(), Component::append)
        };
        let (before, after) = (joined(&pieces.before), joined(&pieces.after));
        let bound = |sender| {
            types.framed.map(|chat_type| ChatTypeBound {
                chat_type,
                name: sender,
                target_name: Some(after.clone()),
            })
        };
        Frames {
            named: bound(before.clone().append(named_line(&name, Component::empty()))),
            bare: bound(before.clone()),
            around: Some((before, after)),
            name,
        }
    }

    /// The chat type for the message; `line`: its content is the whole line. `None`:
    /// [`Self::system`].
    fn chat_type(&self, line: bool) -> Option<&ChatTypeBound> {
        if line { &self.bare } else { &self.named }.as_ref()
    }

    /// The line as a system message, for the `vanilla` profile, which has no chat types of ours.
    fn system(&self, message: &ChatMessage, line: bool) -> Component {
        let mut text = message.decorated_content();
        if !line {
            text = named_line(&self.name, text);
        }
        match self.around.clone() {
            None => text,
            Some((before, after)) => Component::empty().append(before).append(text).append(after),
        }
    }

    /// Logs the message like Vanilla, with the additions; `line` as in [`Self::chat_type`].
    fn log(&self, global: &Global, message: &ChatMessage, line: bool) {
        // Such a line is no chat message in the `vanilla` profile.
        let trusted = line && self.bare.is_none() || message.is_trusted(now_millis());
        let text = global.edge.console_text(&message.decorated_content());
        let text = if line {
            text
        } else {
            decorate_for_log("chat.type.text", &self.name.plain(), None, &text)
        };
        self.log_text(global, &text, trusted);
    }

    /// Logs the line `text` with the additions around it.
    fn log_text(&self, global: &Global, text: &str, trusted: bool) {
        let (before, after) = self.around.as_ref().map_or_else(Default::default, |a| {
            (
                global.edge.console_text(&a.0),
                global.edge.console_text(&a.1),
            )
        });
        let mark = if trusted { "" } else { "[Not Secure] " };
        // An addition's colours end with it.
        let reset = |coloured: &str| if coloured.contains('§') { "§r" } else { "" };
        let (start, end) = (
            reset(&before),
            if after.is_empty() { "" } else { reset(text) },
        );
        log::info!("{mark}{before}{start}{text}{end}{after}");
    }
}

/// Vanilla's chat line: `content` with the sender's name in front.
fn named_line(name: &Component, content: Component) -> Component {
    Component::translatable("chat.type.text", vec![name.clone(), content])
}

/// A chat message whose lines a plugin's renderer makes, one per viewer and one for the log:
/// a line goes as the message's unsigned content with the raw chat type (the signature stays),
/// a viewer without one gets the message as it is. Without `logged` the log gets nothing.
fn render_chat(
    global: &Global,
    renderer: &soulshale_plugin_host::ChatRenderer,
    (name, uuid): (&str, u128),
    (message, frames): (&ChatMessage, &Frames),
    to: &[u128],
    logged: bool,
) {
    let plugins = &global.plugin.plugins;
    let (message_json, display_name) = (
        message.decorated_content().to_json_string(),
        frames.name.to_json_string(),
    );
    let line = |viewer| soulshale_plugin_host::ChatLine {
        viewer,
        player: uuid,
        name,
        display_name: &display_name,
        message: &message_json,
    };
    match logged.then(|| plugins.render_chat(renderer, &line(None))) {
        None => {}
        Some(Some(text)) => {
            let text = global
                .edge
                .console_text(&crate::plugins::new_component(&text));
            frames.log_text(global, &text, message.is_trusted(now_millis()));
        }
        Some(None) => frames.log(global, message, false),
    }
    let max = global.roster.chat.max_pending_messages;
    let players = &global.roster.players;
    let send = |viewer, message: &ChatMessage, line| match frames.chat_type(line) {
        Some(chat_type) => {
            players.send_chat(viewer, message, chat_type, max);
        }
        None => {
            players.send_system(viewer, frames.system(message, line));
        }
    };
    for &viewer in to {
        let Some(text) = plugins.render_chat(renderer, &line(Some(viewer))) else {
            send(Uuid(viewer), message, false);
            continue;
        };
        let mut rendered = message.clone();
        rendered.unsigned_content = Some(crate::plugins::new_component(&text));
        send(Uuid(viewer), &rendered, true);
    }
}

/// The name a player's chat messages bind: a plugin's (Bukkit's display name, without the
/// team's format) or `getDisplayName`.
pub(crate) fn chat_name(global: &Global, name: &str, uuid: u128) -> Component {
    global
        .roster
        .players
        .chat_name(crate::player_list::Uuid(uuid))
        .unwrap_or_else(|| crate::scoreboard::display_name(&global.parts(), name, uuid))
}

pub(crate) use crate::commands::decode_failure;

/// `PlayerList.broadcastChatMessage`: logs the message like Vanilla and sends it to everyone.
/// `log_key` is the chat type's translation key for the log line.
pub(crate) fn broadcast_chat(
    global: &Global,
    message: &ChatMessage,
    chat_type: &ChatTypeBound,
    log_key: &str,
) {
    log_chat(global, message, chat_type, log_key);
    global.roster.players.broadcast_chat(
        message,
        chat_type,
        global.roster.chat.max_pending_messages,
    );
}

/// The server log line of a chat message, as `broadcastChatMessage` logs it.
fn log_chat(global: &Global, message: &ChatMessage, chat_type: &ChatTypeBound, log_key: &str) {
    let content = global.edge.console_text(&message.decorated_content());
    let line = decorate_for_log(
        log_key,
        &chat_type.name.plain(),
        chat_type.target_name.as_ref().map(Component::plain),
        &content,
    );
    if message.is_trusted(now_millis()) {
        log::info!("{line}");
    } else {
        log::info!("[Not Secure] {line}");
    }
}

/// The English text of a chat type decoration, for the server log (`ChatType.Bound.decorate`
/// rendered with `en_us`).
fn decorate_for_log(key: &str, sender: &str, target: Option<String>, content: &str) -> String {
    let target = target.unwrap_or_default();
    match key {
        "chat.type.announcement" => format!("[{sender}] {content}"),
        "chat.type.emote" => format!("* {sender} {content}"),
        "commands.message.display.incoming" => {
            format!("{sender} whispers to you: {content}")
        }
        "commands.message.display.outgoing" => format!("You whisper to {target}: {content}"),
        _ => format!("<{sender}> {content}"),
    }
}

/// `resetPlayerChatState`: the session goes into the player's tab list entry and to everyone.
fn session(global: &Global, uuid: u128, data: ChatSessionData) {
    global
        .roster
        .players
        .update_info(Uuid(uuid), |e| e.chat_session = Some(data));
    if let Some(entry) = global
        .roster
        .players
        .info_entries()
        .into_iter()
        .find(|e| e.uuid == uuid)
    {
        let update = PlayerInfoUpdate {
            actions: info_action::INITIALIZE_CHAT,
            ..soulshale_game::player::player_info_add([&entry])
        };
        global.roster.players.broadcast_info(&update, None);
    }
}
