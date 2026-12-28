//! The logins on their way into the game, for the event of their end (`PLAYER_CONNECTION_CLOSE`).
//!
//! A login is here from the end of `PLAYER_PRE_LOGIN` until its player is placed in a world, and
//! again while the player is back in its configuration. The end of a connection that is here is told
//! from here, that of a player in a world when the player leaves it: once in all. The server's tick
//! looks for the ones that ended; without logins that is one look at an empty list.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use soulshale_game::presence::Presence;
use soulshale_net::ClientDetails;

use crate::player_list::{PlayerEntry, Uuid};

/// A login that is not, or not any more, a player in the game.
#[derive(Debug)]
pub struct Login {
    /// The player's UUID.
    pub player: Uuid,
    /// The player's name.
    pub name: String,
    /// The remote IP address.
    pub ip: String,
    /// Whether the player was in the game before.
    pub joined: bool,
    /// Of a player that is back in its configuration.
    presence: Option<Arc<Presence>>,
    /// Alive as long as the connection is.
    connection: Weak<ClientDetails>,
}

/// The logins of the server.
#[derive(Debug, Default)]
pub struct Logins(Mutex<Vec<Login>>);

impl Logins {
    fn lock(&self) -> MutexGuard<'_, Vec<Login>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The login of `player` on `connection` passed the pre-login.
    pub fn began(&self, player: Uuid, name: &str, ip: &str, connection: Weak<ClientDetails>) {
        self.lock().push(Login {
            player,
            name: name.to_owned(),
            ip: ip.to_owned(),
            joined: false,
            presence: None,
            connection,
        });
    }

    /// The player `entry` goes from the game back to its configuration.
    pub fn reconfigures(&self, entry: &PlayerEntry) {
        if let Some(details) = &entry.details {
            self.lock().push(Login {
                player: entry.uuid,
                name: entry.name.clone(),
                ip: entry.ip.clone(),
                joined: true,
                presence: Some(Arc::clone(&entry.presence)),
                connection: Arc::downgrade(details),
            });
        }
    }

    /// The player of `connection` is placed in a world, whose leaving tells its end from now on.
    /// What plugins said about pushing it before its configuration goes to its new `presence`.
    pub fn arrived(&self, connection: &Arc<ClientDetails>, presence: Option<&Presence>) {
        self.lock().retain(|l| {
            if !std::ptr::eq(l.connection.as_ptr(), Arc::as_ptr(connection)) {
                return true;
            }
            if let (Some(old), Some(new)) = (&l.presence, presence) {
                new.keep_pushing(old);
            }
            false
        });
    }

    /// [`Presence::withdraw_pushing`] of the players that are back in their configuration.
    pub(crate) fn withdraw_pushing(&self, plugin: u32) {
        for presence in self.lock().iter().filter_map(|l| l.presence.as_ref()) {
            presence.withdraw_pushing(plugin);
        }
    }

    /// Takes the logins whose connection ended.
    pub fn take_ended(&self) -> Vec<Login> {
        let mut logins = self.lock();
        logins
            .extract_if(.., |l| l.connection.strong_count() == 0)
            .collect()
    }

    /// Whether nobody is on the way into the game.
    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }
}
