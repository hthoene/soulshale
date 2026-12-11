//! Hosted mode (`soulshale --hosted`, `SOULSHALE_HOSTED=true`): a server run by a hosting
//! agent for somebody without file access, which must behave like Vanilla. The locks below are
//! applied on top of the files and the variables on every load and reload, so neither a
//! changed file nor a command can lift them.

use crate::{BackupFormat, DisabledOr};
use crate::{Profile, ServerProperties, ServerRules, WorldFormat};

/// The variable that switches hosted mode on (`true` or `1`).
pub const HOSTED_ENV: &str = "SOULSHALE_HOSTED";

/// The most players a hosted server takes.
pub const MAX_PLAYERS: i32 = 15;

/// `performance.sleep.after` of a hosted server: empty servers sleep after 10 minutes.
pub const SLEEP_AFTER: u32 = 600;

/// `pause-when-empty-seconds` of a hosted server whose configuration switched pausing off
/// (sleeping needs a paused server).
pub const PAUSE_WHEN_EMPTY: i32 = 60;

/// Whether `value` of [`HOSTED_ENV`] switches hosted mode on.
pub fn is_on(value: Option<&str>) -> bool {
    value.is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "True"))
}

/// The profile of a hosted server: always `vanilla`, parity with Vanilla is its purpose.
pub const PROFILE: Profile = Profile::Vanilla;

/// Applies the locks of hosted mode to the loaded values.
pub fn lock(properties: &mut ServerProperties, server: &mut ServerRules) {
    // Vanilla's identity checks; the agent sets the address and port.
    properties.online_mode = true;
    properties.enforce_secure_profile = true;
    properties.max_players = properties.max_players.clamp(1, MAX_PLAYERS);
    // Moves transfer the players to the new host.
    properties.accepts_transfers = true;
    if properties.pause_when_empty_seconds <= 0 {
        properties.pause_when_empty_seconds = PAUSE_WHEN_EMPTY;
    }
    // No remote consoles besides the agent's control socket.
    properties.enable_rcon = false;
    properties.enable_query = false;
    properties.enable_jmx_monitoring = false;
    properties.status_heartbeat_interval = 0;
    // The console is shown to the server's owner: no player addresses in it.
    properties.log_ips = false;
    properties.resource_pack.clear();
    properties.resource_pack_sha1.clear();
    properties.require_resource_pack = false;

    // No code but the server's: no plugins, no layers.
    server.plugins.enabled = false;
    server.commands.bukkit_commands = false;
    // Only the Java client of the server's version, directly.
    server.bedrock.enabled = false;
    "none".clone_into(&mut server.multiversion.versions);
    server.tunnel.enabled = false;
    server.voice.enabled = false;
    server.proxy.velocity_secret.clear();
    server.proxy.bungeecord = false;
    server.proxy.bungeeguard_tokens.clear();
    // The agent installs the versions.
    server.updates.auto_update = false;
    // Every session is recorded; the agent sets the folder.
    server.debug.session_recording = true;
    if server.debug.session_checkpoint_minutes == 0 {
        server.debug.session_checkpoint_minutes = 10;
    }
    // Empty servers sleep.
    server.sleep.after = DisabledOr::Value(SLEEP_AFTER);
    // Vanilla's files: the world and every backup of it can be downloaded as they are.
    server.storage.world_format = WorldFormat::Anvil;
    server.backup.format = BackupFormat::Zip;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, EnvOverrides};

    fn load(toml: &str, properties: &str, hosted: bool) -> Config {
        let properties = ServerProperties::from_map(&crate::properties::parse(properties));
        let mut vars = vec![("SOULSHALE_PLUGINS__ENABLED".to_owned(), "true".to_owned())];
        if hosted {
            vars.push((HOSTED_ENV.to_owned(), "true".to_owned()));
        }
        let env = EnvOverrides::from_vars(vars);
        Config::from_parts(properties, toml.parse().unwrap(), &env).unwrap()
    }

    #[test]
    fn locks_what_breaks_the_vanilla_comparison() {
        let toml = "profile = \"paper\"\n[tunnel]\nenabled = true\n[voice]\nenabled = true\n\
                    [debug]\nsession-recording = false\n[performance.sleep]\nafter = \"disabled\"\n";
        let properties = "max-players=100\nenable-rcon=true\nonline-mode=false\n\
                          pause-when-empty-seconds=-1\nlog-ips=true\naccepts-transfers=false\n";
        let open = load(toml, properties, false);
        assert_eq!(open.profile, Profile::Paper);
        assert!(open.server.plugins.enabled && open.server.tunnel.enabled);
        assert!(!open.hosted);

        let config = load(toml, properties, true);
        assert!(config.hosted);
        assert_eq!(config.profile, Profile::Vanilla);
        let (p, s) = (&config.properties, &config.server);
        assert_eq!(p.max_players, MAX_PLAYERS);
        assert!(p.online_mode && p.accepts_transfers && !p.enable_rcon && !p.log_ips);
        assert_eq!(p.pause_when_empty_seconds, PAUSE_WHEN_EMPTY);
        assert!(!s.plugins.enabled && !s.tunnel.enabled && !s.voice.enabled);
        assert!(s.debug.session_recording);
        assert_eq!(s.sleep.after, DisabledOr::Value(SLEEP_AFTER));
        assert_eq!(s.storage.world_format, WorldFormat::Anvil);
        assert_eq!(s.backup.format, BackupFormat::Zip);
    }

    #[test]
    fn keeps_the_agents_values_within_the_locks() {
        let toml = "[performance.sleep]\nafter = 120\n[debug]\nsession-recording-dir = \"/rec\"\n";
        let config = load(toml, "max-players=8\npause-when-empty-seconds=30\n", true);
        assert_eq!(config.properties.max_players, 8);
        assert_eq!(config.properties.pause_when_empty_seconds, 30);
        assert_eq!(config.server.sleep.after, DisabledOr::Value(SLEEP_AFTER));
        assert_eq!(config.server.debug.session_recording_dir, "/rec");
    }

    #[test]
    fn switch_values() {
        assert!(is_on(Some("true")) && is_on(Some("1")));
        assert!(!is_on(Some("false")) && !is_on(Some("")) && !is_on(None));
    }
}
