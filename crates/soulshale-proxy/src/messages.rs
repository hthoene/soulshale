//! The chat lines and kick screens that name a server, as `[messages]` of `proxy.toml` wants them
//! ([`Messages`]).

use soulshale_protocol::text::Component;

use crate::admin::legacy_colors;
use crate::backend::Refusal;
use crate::chat::{note, refusal, said};
use crate::config::Messages;

/// Who asked for a switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked {
    /// The player typed `/server <name>`.
    Player,
    /// A plugin, `/send`, a portal or the proxy itself.
    Other,
}

/// What went wrong with a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trouble {
    /// It did not take the player.
    Connect,
    /// It was lost or kicked the player.
    Lost,
}

/// The chat line when the switch to `server` starts.
pub(crate) fn switching(messages: &Messages, asked: Asked, server: &str) -> Option<Component> {
    let own = match asked {
        Asked::Player => messages.connecting.as_deref(),
        Asked::Other => Some(messages.moving.as_str()),
    };
    match own {
        None => Some(said(note(&["Connecting to ", server, "."]))),
        Some("") => None,
        Some(text) => Some(Component::text(
            legacy_colors(text).replace("{server}", server),
        )),
    }
}

/// The chat line about `trouble` with `server`, and the reason for the kick screen if no other
/// server takes the player. What a server gave as its reason is always shown.
pub(crate) fn trouble(
    messages: &Messages,
    trouble: Trouble,
    server: &str,
    why: &Refusal,
) -> (Option<Component>, Component) {
    let (own, default) = match trouble {
        Trouble::Connect => (&messages.connect_failed, "Could not connect to"),
        Trouble::Lost => (&messages.disconnected, "Disconnected from"),
    };
    let (chat, line) = match (own.as_deref(), why) {
        (None, _) => {
            let line = refusal(&[&format!("{default} {server}: ")]).append(why.component());
            (Some(said(line.clone())), line)
        }
        (Some(""), Refusal::Kicked(reason)) => (Some((**reason).clone()), Component::empty()),
        (Some(""), Refusal::Failed(e)) => (None, refusal(&[e])),
        (Some(text), why) => {
            let line = own_text(text, server, why);
            (Some(line.clone()), line)
        }
    };
    let kick = match why {
        Refusal::Kicked(reason) => (**reason).clone(),
        Refusal::Failed(_) => line,
    };
    (chat, kick)
}

/// What a server said goodbye with while a switch the player did not type was connecting: part of
/// the switch, so the player only reads it if the switch fails.
#[derive(Debug)]
pub(crate) struct Parting {
    /// The chat line, until it is shown.
    pub(crate) chat: Option<Component>,
    /// For the kick screen.
    kick: Component,
}

impl Parting {
    /// The kick screen with `last`, the reason of the last server, and this one.
    pub(crate) fn kick(&self, last: &Component) -> Component {
        Component::empty()
            .append(last.clone())
            .append(Component::text("\n"))
            .append(self.kick.clone())
    }
}

/// The server was lost while a switch is connecting: the chat line to show now, or what to keep
/// until the switch ends.
pub(crate) fn parting(
    asked: Asked,
    chat: Option<Component>,
    kick: &Component,
) -> (Option<Component>, Option<Parting>) {
    match asked {
        Asked::Player => (chat, None),
        Asked::Other => {
            let kick = kick.clone();
            (None, Some(Parting { chat, kick }))
        }
    }
}

/// The operator's text. A server's reason keeps its own look and follows the text if that has no
/// `{reason}`.
fn own_text(text: &str, server: &str, why: &Refusal) -> Component {
    let text = legacy_colors(text).replace("{server}", server);
    match why {
        Refusal::Failed(e) => Component::text(text.replace("{reason}", e)),
        Refusal::Kicked(reason) => {
            let (before, after) = match text.split_once("{reason}") {
                Some((before, after)) => (before.to_owned(), after),
                None => (format!("{text} "), ""),
            };
            Component::empty()
                .append(Component::text(before))
                .append((**reason).clone())
                .append(Component::text(after))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProxyConfig;

    /// The chat lines of `[messages]` with `toml` in it: the player's own switch, one a plugin
    /// asked for, a server that cannot be reached (and its kick screen) and a kick.
    fn lines(toml: &str) -> [Option<String>; 5] {
        let text = format!("[servers]\nlobby = \"127.0.0.1:1\"\n[messages]\n{toml}");
        let m = ProxyConfig::parse(&text).unwrap().messages;
        let failed = Refusal::from("timed out");
        let kicked = Refusal::Kicked(Box::new(Component::text("Full")));
        let (chat, screen) = trouble(&m, Trouble::Connect, "a-1", &failed);
        let (kick, reason) = trouble(&m, Trouble::Lost, "a-1", &kicked);
        assert_eq!(reason.plain(), "Full");
        [
            switching(&m, Asked::Player, "a-1"),
            switching(&m, Asked::Other, "a-1"),
            chat,
            Some(screen),
            kick,
        ]
        .map(|line| line.map(|line| line.plain()))
    }

    #[test]
    fn messages_that_name_a_server_follow_the_settings() {
        let some = |s: &str| Some(s.to_owned());
        assert_eq!(
            lines(""),
            [
                some("Soulshale » Connecting to a-1."),
                None,
                some("Soulshale » Could not connect to a-1: timed out"),
                some("Could not connect to a-1: timed out"),
                some("Soulshale » Disconnected from a-1: Full"),
            ]
        );
        assert_eq!(
            lines("connecting = \"\"\nconnect-failed = \"\"\ndisconnected = \"\""),
            [None, None, None, some("timed out"), some("Full")]
        );
        assert_eq!(
            lines(
                "connecting = \"Off to {server}\"\nmoving = \"&aNext round\"\n\
                 connect-failed = \"No {server} ({reason})\"\ndisconnected = \"Round over.\""
            ),
            [
                some("Off to a-1"),
                some("§aNext round"),
                some("No a-1 (timed out)"),
                some("No a-1 (timed out)"),
                some("Round over. Full"),
            ]
        );
        assert!(ProxyConfig::parse("[messages]\nmoving = false").is_err());
    }

    /// The old server kicks the player while the new one logs them in: nothing to read for a
    /// switch a plugin asked for, unless it fails.
    #[test]
    fn a_kick_during_a_silent_switch_waits_for_its_end() {
        let kicked = Refusal::Kicked(Box::new(Component::text("Moved")));
        for (own, line) in [
            (None, "Soulshale » Disconnected from a-1: Moved"),
            (Some("Round over: {reason}"), "Round over: Moved"),
            (Some(""), "Moved"),
        ] {
            let m = Messages {
                disconnected: own.map(str::to_owned),
                ..Messages::default()
            };
            let (chat, kick) = trouble(&m, Trouble::Lost, "a-1", &kicked);
            let (now, kept) = parting(Asked::Player, chat.clone(), &kick);
            assert_eq!(now.map(|c| c.plain()).as_deref(), Some(line));
            assert!(kept.is_none());
            let (now, kept) = parting(Asked::Other, chat, &kick);
            assert!(now.is_none());
            let kept = kept.unwrap();
            let screen = kept.kick(&Component::text("No answer")).plain();
            assert_eq!(screen, "No answer\nMoved");
            assert_eq!(kept.chat.map(|c| c.plain()).as_deref(), Some(line));
        }
    }
}
