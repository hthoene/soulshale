//! Which command a `COMMAND_MESSAGE` is from and who gets it.

use std::mem::{offset_of, size_of};

use soulshale_abi::events::{CommandMessageEvent as Raw, message_command, message_recipients};
use soulshale_abi::{Items, Uuid};

use super::CommandMessageEvent;

/// The command a message is from ([`CommandMessageEvent::command`]). Its names do not matter:
/// `/tell` and `/w` are `PrivateMessage` too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MessageCommand {
    /// `/me`.
    Emote,
    /// `/say`.
    Say,
    /// `/teammsg`.
    TeamMessage,
    /// `/msg`.
    PrivateMessage,
    /// The server does not say (before events 1.114), or a command this SDK does not know.
    Unknown,
}

/// Who gets a message ([`CommandMessageEvent::sent_to`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MessageRecipients<'a> {
    /// Everyone on the server: `/me` and `/say`.
    Everyone,
    /// These players, each once, in the order the message is sent to them.
    Players(&'a [Uuid]),
    /// The server does not say (before events 1.114), or a kind this SDK does not know.
    Unknown,
}

impl<'a> CommandMessageEvent<'a> {
    /// The command the message is from (needs events 1.114), also when `/execute`, a function, a
    /// command block or a plugin runs it.
    pub fn command(&self) -> MessageCommand {
        if !self.names_command() {
            return MessageCommand::Unknown;
        }
        match self.command_kind() {
            message_command::EMOTE => MessageCommand::Emote,
            message_command::SAY => MessageCommand::Say,
            message_command::TEAM_MESSAGE => MessageCommand::TeamMessage,
            message_command::PRIVATE_MESSAGE => MessageCommand::PrivateMessage,
            _ => MessageCommand::Unknown,
        }
    }

    /// Who gets the message (needs events 1.114). `/msg`: the chosen players in the order of the
    /// selector, the sender only when chosen too. `/teammsg`: the online members of the team in the
    /// order of the player list, with the sender when it is a player.
    pub fn sent_to(&self) -> MessageRecipients<'a> {
        if !self.names_command() {
            return MessageRecipients::Unknown;
        }
        match self.recipients_kind() {
            message_recipients::EVERYONE => MessageRecipients::Everyone,
            message_recipients::PLAYERS => MessageRecipients::Players(self.recipients()),
            _ => MessageRecipients::Unknown,
        }
    }

    /// Whether the record has the fields of events 1.114.
    fn names_command(&self) -> bool {
        let end = offset_of!(Raw, recipients) + size_of::<Items<Uuid>>();
        self.raw().header.size as usize >= end
    }
}

#[cfg(test)]
mod tests {
    use soulshale_abi::{EventHeader, Str};

    use super::super::{Event as _, Lent};
    use super::*;

    /// A plugin reads an older server's record, which ends before the fields of 1.114, as unknown.
    #[test]
    fn the_command_is_unknown_on_an_older_server() {
        let to = [Uuid::from_u128(7)];
        let read = |size: usize, kinds: u32| {
            let mut raw = Raw {
                header: EventHeader {
                    size: u32::try_from(size).unwrap(),
                    kind: soulshale_abi::events::event::COMMAND_MESSAGE,
                    cancelled: 0,
                },
                player: to[0],
                message: Str::new("\"hi\""),
                message_out: std::ptr::null(),
                command_kind: kinds,
                recipients_kind: kinds,
                recipients: Items::new(&to),
            };
            // SAFETY: the record and what it points to outlive the event.
            let event = CommandMessageEvent::wrap(&mut raw, unsafe { Lent::new() });
            assert_eq!(event.message(), "\"hi\"");
            let players = MessageRecipients::Players(&to);
            (event.command(), event.sent_to() == players)
        };
        assert_eq!(offset_of!(Raw, command_kind), 56, "the record of 1.113");
        assert_eq!(read(56, 2), (MessageCommand::Unknown, false));
        assert_eq!(read(size_of::<Raw>(), 2), (MessageCommand::Say, true));
        assert_eq!(read(size_of::<Raw>(), 99), (MessageCommand::Unknown, false));
    }
}
