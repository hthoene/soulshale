//! A player's chat state and the chat and command requests its packets make.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use soulshale_base::BlockPos;
use soulshale_protocol::chat::{ArgumentSignature, ChatSessionData, MessageSignature};
use soulshale_protocol::packets::play::serverbound::Hand;

pub use crate::player::admin::AdminRequest;
use crate::player::chat::{ChatInbox, ChatSettings, MessageChain, TickThrottler};

/// The signed part of a `chat_command_signed` packet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedCommand {
    /// Epoch milliseconds.
    pub timestamp: i64,
    /// Salt.
    pub salt: i64,
    /// Signatures of the message arguments.
    pub signatures: Vec<ArgumentSignature>,
    /// The signatures the client had seen.
    pub last_seen: Vec<MessageSignature>,
}

/// A chat or command request of a player, handled by the server after the player's packets in
/// packet order (Vanilla runs them on the server thread through `chatMessageChain`).
#[derive(Clone, Debug)]
pub enum ChatRequest {
    /// A chat message; its last-seen update is already applied.
    Chat {
        /// The text (at most 256 characters, no illegal characters).
        message: String,
        /// Epoch milliseconds.
        timestamp: i64,
        /// Salt.
        salt: i64,
        /// The signature, if the client signed it.
        signature: Option<MessageSignature>,
        /// The signatures the client had seen.
        last_seen: Vec<MessageSignature>,
    },
    /// A command without the leading slash.
    Command {
        /// The command line.
        command: String,
        /// Signature data of `chat_command_signed`.
        signed: Option<SignedCommand>,
    },
    /// The player started a new, validated chat session; other players learn it through the
    /// tab list.
    Session(ChatSessionData),
    /// `openItemGui`: the written book in the hand is resolved for the player (selectors,
    /// scores, NBT), then opened.
    OpenBook(Hand),
    /// `LecternBlockEntity.resolveBook`: the written book put on the lectern at the position is
    /// resolved for the player.
    ResolveLecternBook(BlockPos),
    /// `LecternBlockEntity.loadAdditional`: the written book of a lectern placed with a
    /// `Book` in its block entity data is resolved for the lectern (no player).
    ResolvePlacedLecternBook(BlockPos),
    /// An operator screen packet; the server checks the permissions.
    Admin(AdminRequest),
}

/// A player's chat state.
#[derive(Debug)]
pub struct PlayerChatState {
    /// The sender side: session and signed message chain.
    pub chain: MessageChain,
    /// The receiver side, shared with everyone who sends chat to this player.
    pub inbox: Arc<Mutex<ChatInbox>>,
    /// `chatSpamThrottler`.
    pub chat_spam: TickThrottler,
    /// `commandSpamThrottler`.
    pub command_spam: TickThrottler,
    /// The latest tab completion request (Vanilla answers the latest one, one per tick).
    pub suggestion: Option<(i32, String)>,
    /// Requests of this tick, in packet order.
    pub requests: Vec<ChatRequest>,
}

impl PlayerChatState {
    /// The state of a joining player with its receiver side.
    pub fn new(settings: &ChatSettings, inbox: Arc<Mutex<ChatInbox>>) -> PlayerChatState {
        PlayerChatState {
            chain: MessageChain::default(),
            inbox,
            chat_spam: TickThrottler::new(20, settings.chat_spam_threshold),
            command_spam: TickThrottler::new(20, settings.command_spam_threshold),
            suggestion: None,
            requests: Vec::new(),
        }
    }

    /// Locks the receiver side.
    pub fn inbox(&self) -> MutexGuard<'_, ChatInbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What the chat handlers need from the server.
#[derive(Clone, Copy, Debug)]
pub struct ChatContext<'a> {
    /// The player's UUID.
    pub uuid: u128,
    /// The player's name, for logs.
    pub name: &'a str,
    /// Server chat settings.
    pub settings: &'a ChatSettings,
}
