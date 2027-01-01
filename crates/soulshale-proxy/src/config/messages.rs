//! `[messages]`: what players read when the proxy moves them between servers.

use toml::Table;

use super::{no_unknown, string};

/// The texts of `[messages]`. `None`: the proxy's own wording; empty: no message; otherwise the
/// operator's text (`&` colour codes, `{server}`, `{reason}`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Messages {
    /// The player's own `/server <name>` starts connecting.
    pub connecting: Option<String>,
    /// A plugin, `/send`, a portal or the proxy moves the player. Default: no message.
    pub moving: String,
    /// A server did not take the player.
    pub connect_failed: Option<String>,
    /// The player's server was lost or kicked them.
    pub disconnected: Option<String>,
}

impl Messages {
    pub(super) fn parse(t: &mut Table) -> Result<Self, String> {
        let mut own = |key: &str| {
            t.contains_key(key)
                .then(|| string(t, key, ""))
                .transpose()
                .map_err(|e| format!("messages.{e}"))
        };
        let messages = Self {
            connecting: own("connecting")?,
            moving: own("moving")?.unwrap_or_default(),
            connect_failed: own("connect-failed")?,
            disconnected: own("disconnected")?,
        };
        no_unknown(t, "messages")?;
        Ok(messages)
    }
}
