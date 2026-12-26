//! Server-wide calls: broadcasts, statistics, the server list text, access lists.

use std::time::Duration;

pub use soulshale_abi::server::report_kind;
use soulshale_abi::server::{AccessEntry, ServerResources, ServerStats, access_list};
use soulshale_abi::{Str, Uuid};

use crate::error::{ErrorCode, Result};
use crate::offline::OfflinePlayer;
use crate::raw;
use crate::text::{Text, string};

/// Sends a chat message to every player.
pub fn broadcast(message: impl Into<Text>) -> Result<()> {
    raw::server::broadcast(&message.into())
}

/// The server's tick count, ticks per second (`tps`), average milliseconds per tick (`mspt`, both
/// over the last 100 ticks) and players. [`raw::server::tick_window`] has the median, minimum,
/// maximum and percentiles over up to 6000 ticks, [`resources`] the memory and CPU use.
pub fn stats() -> Result<ServerStats> {
    raw::server::stats()
}

/// The memory and CPU use of the server process ([`resources`]). `None`: the platform does not
/// tell, or there is no reading yet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Resources {
    /// Resident memory in bytes (the working set on Windows), with the Java virtual machine of
    /// Java plugins.
    pub memory_used: Option<u64>,
    /// The memory limit of the container, service or job the server runs in, in bytes; also
    /// `None` without a limit.
    pub memory_limit: Option<u64>,
    /// Cores in use, on average over the last 5 seconds (1.5: one and a half cores busy).
    pub cpu_used: Option<f64>,
    /// The cores the server may use: its CPU quota (may be a fraction), else the CPUs it may
    /// run on.
    pub cpu_cores: Option<f64>,
}

impl From<ServerResources> for Resources {
    fn from(r: ServerResources) -> Resources {
        let cores = |v: f64| (v >= 0.0).then_some(v);
        Resources {
            memory_used: u64::try_from(r.memory_used).ok(),
            memory_limit: u64::try_from(r.memory_limit).ok(),
            cpu_used: cores(r.cpu_used),
            cpu_cores: cores(r.cpu_cores),
        }
    }
}

/// The latest reading of the server's memory and CPU use. From any thread and without waiting:
/// the first call of any plugin starts the readings (one per second for all plugins, also while
/// the server is paused), so call it once in `load` when you show the values later. The memory
/// is there a moment after the first call, the CPU use a second later.
pub fn resources() -> Result<Resources> {
    raw::server::resources().map(Resources::from)
}

/// Reads a structured performance report (`"schema": 1`, `"kind"`) as JSON, selected by
/// [`report_kind`].
///
/// [`report_kind::LAG`] and [`report_kind::PROFILE`] return the last finished `/soulshale lag`
/// or `/soulshale profile` report from any thread, or [`ErrorCode::NotFound`] before one has
/// finished ([`ErrorCode::WrongPhase`] while the server is not running). [`report_kind::MEMORY`]
/// gathers a live breakdown matching `/soulshale memory` and must be called from a plugin's own
/// thread or a concurrent background task (`scheduler::run_concurrent` / `every_concurrent`); it
/// returns [`ErrorCode::WrongPhase`] inside a callback, inside a `serialized` plugin's locked
/// background task, while stopping, or after the 5 s collection timeout.
pub fn report(kind: u32) -> Result<String> {
    raw::server::report(kind)
}

/// The Minecraft version and the software a server runs ([`version`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerVersion {
    /// The name of the Minecraft version, e.g. `26.4.1` (Paper's `getMinecraftVersion`).
    pub game: String,
    /// The Java protocol version of `game`.
    pub protocol: i32,
    /// The name of the server software, e.g. `Soulshale`.
    pub software: String,
    /// The version of the server software, e.g. `0.1.0-beta.36`.
    pub software_version: String,
}

/// The Minecraft version and the software the server runs. From any thread, also in `load`; it
/// stays the same while the server runs. Servers up to 0.1.0-beta.38 answer
/// [`ErrorCode::WrongPhase`] in `load`: read it in `enable` there.
pub fn version() -> Result<ServerVersion> {
    let mut found = None;
    raw::server::version(&mut |v| {
        found = Some(ServerVersion {
            game: string(v.game),
            protocol: v.protocol,
            software: string(v.software),
            software_version: string(v.software_version),
        });
    })?;
    found.ok_or_else(|| ErrorCode::NotFound.into())
}

/// How long the server has been running, since its start began: the same for every plugin, also
/// one that was reloaded or added later, and not touched by a change of the system time. From any
/// thread, also in `load`. For the time of the start subtract it from the current time.
pub fn uptime() -> Result<Duration> {
    raw::server::uptime().map(Duration::from_millis)
}

/// A restart the server has planned ([`planned_restart`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedRestart {
    /// The time left in whole seconds, rounded up; zero when it is due with the next tick or
    /// `running`.
    pub left: Duration,
    /// The countdown is over and the server stops for the restart: nothing cancels it any more.
    pub running: bool,
    /// The reason; empty for none.
    pub reason: String,
}

/// The restart that is planned, by whomever: a plugin, a command, `restart.schedule` or a
/// scheduled task. `None` when there is none, also after it was cancelled. From any thread, once
/// the server runs (not in `load`).
pub fn planned_restart() -> Result<Option<PlannedRestart>> {
    let mut found = None;
    raw::server::planned_restart(&mut |r| {
        found = Some(PlannedRestart {
            left: Duration::from_secs(r.seconds.into()),
            running: r.running != 0,
            reason: string(r.reason),
        });
    })?;
    Ok(found)
}

/// Shows `text` to whoever sits at the server's console, and writes `log` everywhere else the
/// console's lines go: `logs/latest.log`, [`event::ServerLog`](crate::event::ServerLog) of other
/// plugins and the control socket. For what should not stay in a file that people pass on, such as
/// a player's balance. Both lines start with the plugin's id. From any thread, once the server runs
/// (not in `load`).
///
/// Under Docker, systemd and many panels something else records what the console shows, `text`
/// too. A program that runs the server inside itself only gets `log`.
///
/// # Errors
/// [`ErrorCode::InvalidArgument`] when `log` has nothing to read in it,
/// [`ErrorCode::Unsupported`] when the console leaves out lines at `INFO` (`SOULSHALE_LOG`).
/// Nothing is shown or written then.
pub fn show_on_console(text: &str, log: &str) -> Result<()> {
    raw::server::show_on_console(text, log)
}

/// The text of the server list as it is now: what a plugin last set with [`set_motd`], else the
/// configured one. From any thread.
pub fn motd() -> Result<Text> {
    raw::server::motd().map(Text::json)
}

/// The offset from UTC in seconds (east is positive) at `unix_ms` milliseconds since the Unix
/// epoch, in the server's time zone (`schedule.timezone` of `soulshale.toml`, else the
/// system's): add it to a UTC time for the local one. Ask again for another moment, as daylight
/// saving time changes it. From any thread, once the server runs (not in `load`).
pub fn utc_offset(unix_ms: i64) -> Result<i32> {
    raw::server::utc_offset(unix_ms)
}

/// Sets the text of the server list until the server stops; [`motd`] returns it at once.
/// An error (`INVALID_ARGUMENT`), and the old one stays, when it is too long: clients read at most
/// 32,767 characters of the whole answer as JSON, of which the server icon as Base64 and 2,048 for
/// the version and the players are taken off.
pub fn set_motd(motd: &Text) -> Result<()> {
    raw::server::set_motd(motd)
}

/// Why, until when and by whom somebody is banned ([`ban`], [`ban_ip`]):
/// `Ban::new("griefing").until(end).by("Alex")`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ban {
    /// The reason; empty for none.
    pub reason: String,
    /// When it ends, in milliseconds since the Unix epoch; `None`: never.
    pub expires: Option<i64>,
    /// Who banned; empty: `Server`.
    pub source: String,
}

impl Ban {
    /// A ban for good by the server, with a reason (empty: none).
    pub fn new(reason: impl Into<String>) -> Ban {
        Ban {
            reason: reason.into(),
            ..Ban::default()
        }
    }

    /// Until `expires`, in milliseconds since the Unix epoch.
    #[must_use]
    pub fn until(mut self, expires: i64) -> Ban {
        self.expires = Some(expires);
        self
    }

    /// By `source`, as `/banlist` shows it.
    #[must_use]
    pub fn by(mut self, source: impl Into<String>) -> Ban {
        self.source = source.into();
        self
    }
}

/// Adds a player to an access list or removes it (`access_set`). An empty name: the one the
/// server knows.
pub(crate) fn set_access(
    list: u32,
    (player, name): (Uuid, &str),
    on: bool,
    ban: &Ban,
) -> Result<()> {
    let known = if name.is_empty() && player != Uuid::NIL {
        OfflinePlayer::of(player).name()?
    } else {
        None
    };
    let expires = match ban.expires {
        // The record's 0 is a ban for good.
        Some(0) => return Err(ErrorCode::InvalidArgument.into()),
        expires => expires.unwrap_or(0),
    };
    let entry = AccessEntry {
        size: soulshale_abi::size_of::<AccessEntry>(),
        list,
        player,
        name: Str::new(known.as_deref().unwrap_or(name)),
        reason: Str::new(&ban.reason),
        expires,
        source: Str::new(&ban.source),
        created: 0,
    };
    // SAFETY: every pointer in the record is borrowed for the call.
    unsafe { raw::server::access_set(&entry, on) }
}

/// Bans a player, who is kicked when online, and replaces an earlier ban. `name` is what
/// `/banlist` shows, for a player who was never here; empty: the name the server knows.
/// [`OfflinePlayer::pardon`] lifts the ban, a ban with an end also ends by itself.
pub fn ban(player: Uuid, name: &str, ban: &Ban) -> Result<()> {
    set_access(access_list::BAN, (player, name), true, ban)
}

/// Puts a player on the whitelist. `name` as for [`ban`].
pub fn add_to_whitelist(player: Uuid, name: &str) -> Result<()> {
    set_access(
        access_list::WHITELIST,
        (player, name),
        true,
        &Ban::default(),
    )
}

/// Makes a player an operator. `name` as for [`ban`].
pub fn add_operator(player: Uuid, name: &str) -> Result<()> {
    set_access(access_list::OPERATOR, (player, name), true, &Ban::default())
}

/// Bans an IP address, whose players are kicked, and replaces an earlier ban of it.
/// `InvalidArgument` for a text that is no address.
pub fn ban_ip(ip: &str, ban: &Ban) -> Result<()> {
    set_access(access_list::IP_BAN, (Uuid::NIL, ip), true, ban)
}

/// Lifts the ban of an IP address.
pub fn pardon_ip(ip: &str) -> Result<()> {
    set_access(access_list::IP_BAN, (Uuid::NIL, ip), false, &Ban::default())
}

/// Whether an IP address is banned now.
pub fn is_ip_banned(ip: &str) -> Result<bool> {
    raw::server::access_get(access_list::IP_BAN, Uuid::NIL, ip)
}

/// Whether the whitelist is on.
pub fn whitelist_on() -> Result<bool> {
    raw::server::access_get(access_list::WHITELIST_ON, Uuid::NIL, "")
}

/// Switches the whitelist on or off for good, as `/whitelist on` and `off`: with
/// `enforce-whitelist` who is not on it is kicked.
pub fn set_whitelist_on(on: bool) -> Result<()> {
    let nobody = (Uuid::NIL, "");
    set_access(access_list::WHITELIST_ON, nobody, on, &Ban::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_figures_are_none() {
        let record = ServerResources {
            size: soulshale_abi::size_of::<ServerResources>(),
            memory_used: 1 << 30,
            memory_limit: -1,
            cpu_used: 0.0,
            cpu_cores: -1.0,
        };
        let expected = Resources {
            memory_used: Some(1 << 30),
            cpu_used: Some(0.0),
            ..Resources::default()
        };
        assert_eq!(Resources::from(record), expected);
    }
}
