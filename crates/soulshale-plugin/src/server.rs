//! Server-wide calls: broadcasts, statistics, the server list text, access lists.

use std::time::Duration;

use soulshale_abi::server::{ServerResources, ServerStats};

use crate::error::{ErrorCode, Result};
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
