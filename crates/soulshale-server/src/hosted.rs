//! Hosted mode (`soulshale --hosted`): a server run by a hosting agent for somebody without
//! file access, for comparing real sessions with Vanilla. The configuration locks are in
//! [`soulshale_config::hosted`]; here are the command policy and what the agent's control
//! socket asks of the running server ([`ServerHandle::control`]).
//!
//! The policy is one for the console and for players: the refused commands get a permission
//! level above the owner level 4 ([`ADMIN_LEVEL`]), so no player, operator, command block,
//! function or console line can run them or sees them in the command tree. Only the hosting's
//! admin console (the control socket with the source `admin`) runs at that level.

use std::path::PathBuf;

use serde_json::{Value, json};
use soulshale_command::tree::Requirement;

use crate::commands::{CommandDispatcher, RconOutput};
use crate::server::{Server, ServerHandle};

/// The permission level of the refused commands and of the hosting's admin console.
pub(crate) const ADMIN_LEVEL: u8 = 5;

/// The longest command line the control socket takes.
pub const MAX_LINE: usize = 1000;

/// Vanilla's commands a hosted server refuses, with the reason shown to the console.
const REFUSED: [(&str, &str); 9] = [
    ("stop", "use the Stop button of the panel"),
    ("save-off", "backups and moves rely on saving"),
    ("save-on", "backups and moves rely on saving"),
    ("debug", "profiling is not available on hosted servers"),
    ("jfr", "profiling is not available on hosted servers"),
    ("perf", "profiling is not available on hosted servers"),
    ("publish", "not available on hosted servers"),
    ("plugins", "hosted servers run no plugins"),
    ("pl", "hosted servers run no plugins"),
];

/// The subcommands of `/soulshale` a hosted server keeps: they only show things or mark the
/// recorded session; the others change the world or the players past Vanilla.
const SOULSHALE_ALLOWED: [&str; 5] = ["help", "version", "status", "ping", "session"];

/// The names of `/soulshale`.
const SOULSHALE: [&str; 2] = ["soulshale", "soul"];

fn admin_only() -> Requirement {
    Requirement {
        level: ADMIN_LEVEL,
        permission: None,
        node_decides: false,
    }
}

/// Applies the command policy to the tree: the refused commands and `/soulshale`
/// subcommands need [`ADMIN_LEVEL`].
pub(crate) fn restrict(d: &mut CommandDispatcher) {
    let root = CommandDispatcher::ROOT;
    let commands: Vec<_> = d.node(root).map(|n| n.children.clone()).unwrap_or_default();
    for id in commands {
        let Some(name) = d.node(id).map(|n| base_name(n.name()).to_owned()) else {
            continue;
        };
        if REFUSED.iter().any(|(refused, _)| *refused == name) {
            d.set_requirement(id, admin_only());
        }
    }
    // `soulshale`, `soul` and their namespaced names are trees of their own.
    for label in ["soulshale", "soul", "soulshale:soulshale", "soulshale:soul"] {
        let Some(node) = d.child(root, label) else {
            continue;
        };
        let subcommands: Vec<_> = d.node(node).map(|n| n.children.clone()).unwrap_or_default();
        for id in subcommands {
            if d.node(id)
                .is_some_and(|n| !SOULSHALE_ALLOWED.contains(&n.name()))
            {
                d.set_requirement(id, admin_only());
            }
        }
    }
}

/// A command's name without its namespace (`minecraft:stop` → `stop`).
fn base_name(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, base)| base)
}

/// Why the policy refuses a console line (without the slash), or `None`.
pub fn refusal(line: &str) -> Option<String> {
    let mut words = line.trim().trim_start_matches('/').split_whitespace();
    let command = base_name(words.next()?);
    if let Some((_, why)) = REFUSED.iter().find(|(name, _)| *name == command) {
        return Some(format!("not allowed: /{command}: {why}"));
    }
    if SOULSHALE.contains(&command)
        && let Some(sub) = words.next()
        && !SOULSHALE_ALLOWED.contains(&sub)
    {
        return Some(format!(
            "not allowed: /{command} {sub} is not available on hosted servers"
        ));
    }
    None
}

/// A console line as the control socket runs it: one line, control characters removed, at
/// most [`MAX_LINE`] characters.
pub fn clean_line(line: &str) -> String {
    line.chars()
        .filter(|c| !c.is_control())
        .take(MAX_LINE)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// What an IP address in a console line becomes.
pub const HIDDEN_IP: &str = "<ip hidden>";

/// A console or log line without IP addresses (IPv4 with its port, IPv6): the console of a
/// hosted server is shown to its owner, who must not see the players' addresses.
pub fn redact_ips(line: &str) -> std::borrow::Cow<'_, str> {
    let ip_char = |c: char| c.is_ascii_hexdigit() || c == '.' || c == ':';
    let bytes = line.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        let c = char::from(bytes[i]);
        let boundary = i == 0 || {
            let p = char::from(bytes[i - 1]);
            !(p.is_ascii_alphanumeric() || p == '.' || p == ':' || p == '_')
        };
        if !boundary || !(c.is_ascii_hexdigit() || c == ':') {
            i += 1;
            continue;
        }
        let end = line[i..]
            .find(|c: char| !ip_char(c))
            .map_or(line.len(), |n| i + n);
        // Followed by a letter, the run is part of a word.
        let next_alnum = line[end..]
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        let run = line[i..end].trim_end_matches(['.', ':']);
        match ip_length(run).filter(|_| !next_alnum) {
            Some(len) => {
                out.push_str(&line[copied..i]);
                out.push_str(HIDDEN_IP);
                copied = i + len;
                i = copied;
            }
            None => i = end.max(i + 1),
        }
    }
    if copied == 0 {
        return std::borrow::Cow::Borrowed(line);
    }
    out.push_str(&line[copied..]);
    std::borrow::Cow::Owned(out)
}

/// The length of the IP address (with a port after an IPv4 address) `run` is, or `None`.
fn ip_length(run: &str) -> Option<usize> {
    if run.parse::<std::net::Ipv4Addr>().is_ok() {
        return Some(run.len());
    }
    if let Some((ip, port)) = run.rsplit_once(':')
        && ip.parse::<std::net::Ipv4Addr>().is_ok()
        && port.parse::<u16>().is_ok()
    {
        return Some(run.len());
    }
    let hex = run.bytes().any(|b| b.is_ascii_hexdigit());
    (hex && run.contains(':') && run.parse::<std::net::Ipv6Addr>().is_ok()).then_some(run.len())
}

/// Gets the answer to a request of the control socket: an object with `ok` and its fields.
pub type ControlReply = Box<dyn FnOnce(Value) + Send>;

fn error(why: impl Into<String>) -> Value {
    json!({"ok": false, "error": why.into()})
}

impl ServerHandle {
    /// Answers a request of a hosting agent's control socket (`run`, `state`, `query`, `save`,
    /// `backup`, `export`, `move_out`) between the ticks. `reply` is dropped without an
    /// answer when the server stops first.
    pub fn control(&self, request: &Value, reply: ControlReply) {
        let text = |key: &str| request.get(key).and_then(Value::as_str).map(str::to_owned);
        match request
            .get("op")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "run" => {
                let line = clean_line(&text("line").unwrap_or_default());
                let admin = text("source").as_deref() == Some("admin");
                if line.is_empty() {
                    return reply(error("empty command"));
                }
                if !admin && let Some(why) = refusal(&line) {
                    return reply(error(why));
                }
                self.run_global(move |server| server.control_run(line, admin, reply));
            }
            "state" => self.run_global(move |server| reply(server.control_state())),
            "query" => {
                let what = text("what").unwrap_or_default();
                self.run_global(move |server| reply(server.control_query(&what)));
            }
            "save" => self.run_global(move |server| {
                server.save_everything(
                    true,
                    true,
                    Some(Box::new(move || reply(json!({"ok": true})))),
                );
            }),
            "backup" => match text("name").map(|n| backup_name(&n)) {
                Some(Err(why)) => reply(error(why)),
                Some(Ok(name)) => self.run_global(move |server| server.control_backup(name, reply)),
                None => self.run_global(move |server| server.control_backup(None, reply)),
            },
            "export" => match text("path").map(PathBuf::from) {
                Some(path) if path.is_absolute() => {
                    self.run_global(move |server| server.control_export(path, reply));
                }
                _ => reply(error("export needs an absolute path")),
            },
            "move_out" => self.run_global(move |server| server.control_move_out(reply)),
            other => reply(error(format!("unknown op {other:?}"))),
        }
    }
}

/// A backup's name from the control socket: letters, digits, `-` and `_`.
fn backup_name(name: &str) -> Result<Option<String>, String> {
    if soulshale_storage::backup::valid_label(name) {
        Ok(Some(name.to_owned()))
    } else {
        Err(format!(
            "invalid backup name {name:?} (letters, digits, - and _)"
        ))
    }
}

impl Server {
    fn control_run(&mut self, line: String, admin: bool, reply: ControlReply) {
        let level = if admin { ADMIN_LEVEL } else { 4 };
        let answer: crate::commands::RconReply = Box::new(move |text: String| {
            let feedback: Vec<&str> = text.lines().collect();
            reply(json!({"ok": true, "feedback": feedback}));
        });
        self.run_remote_command(line, RconOutput::control(level), answer);
    }

    fn control_state(&self) -> Value {
        let global = self.global();
        let p95 = global
            .tick_times
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .window(100)
            .map_or(0.0, |w| w.p95);
        json!({
            "ok": true,
            "state": "awake",
            "players": global.players.count(),
            "max_players": self.config().properties.max_players,
            "version": global.version,
            "mc_version": soulshale_data::version::VERSION_ID,
            "tick_p95_ms": (p95 * 100.0).round() / 100.0,
        })
    }

    fn control_query(&self, what: &str) -> Value {
        let global = self.global();
        let access = &global.access;
        let data = match what {
            "ops" => Value::from(
                access
                    .ops()
                    .into_iter()
                    .map(|o| json!({"name": o.name, "level": o.level}))
                    .collect::<Vec<_>>(),
            ),
            "whitelist" => json!({
                "enabled": access.whitelist_enabled(),
                "names": access.whitelisted_names(),
            }),
            "bans" => Value::from(
                access
                    .bans()
                    .into_iter()
                    .map(|b| b.name)
                    .collect::<Vec<_>>(),
            ),
            "difficulty" => Value::from(crate::level::difficulty_name(global.level.difficulty())),
            "gamerules" => {
                let rules = global.level.rules().to_nbt();
                let map: serde_json::Map<String, Value> = rules
                    .iter()
                    .map(|(key, tag)| {
                        let name = key.strip_prefix("minecraft:").unwrap_or(key).to_owned();
                        let value = match tag {
                            soulshale_nbt::Tag::Byte(b) => Value::from(*b != 0),
                            other => other.as_i64().map_or(Value::Null, Value::from),
                        };
                        (name, value)
                    })
                    .collect();
                Value::Object(map)
            }
            other => return error(format!("unknown query {other:?}")),
        };
        json!({"ok": true, "data": data})
    }

    fn control_backup(&mut self, name: Option<String>, reply: ControlReply) {
        self.start_backup_then(
            name,
            Some(Box::new(move |archive| {
                reply(match archive {
                    Ok(path) => json!({"ok": true, "path": path.display().to_string()}),
                    Err(e) => error(e),
                });
            })),
        );
    }

    /// A backup of the world (all dimensions, `level.dat`, player data), moved to `path` as one
    /// zip archive: in hosted mode the world and its backups are in Vanilla's Anvil format.
    fn control_export(&mut self, path: PathBuf, reply: ControlReply) {
        let zip = self.config().server.backup.format == soulshale_config::BackupFormat::Zip;
        let level = self.config().server.backup.compression_level;
        self.start_backup_then(
            Some(format!("export-{}", std::process::id())),
            Some(Box::new(move |archive| {
                let moved = archive.and_then(|backup| {
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                    }
                    let result = if zip {
                        std::fs::rename(&backup, &path).or_else(|_| {
                            std::fs::copy(&backup, &path).map(|_| ())?;
                            std::fs::remove_file(&backup)
                        })
                    } else {
                        soulshale_storage::backup::export(&backup, &path, level)
                            .and_then(|_| std::fs::remove_file(&backup))
                    };
                    result.map_err(|e| format!("{}: {e}", path.display()))
                });
                reply(match moved {
                    Ok(()) => json!({"ok": true, "path": path.display().to_string()}),
                    Err(e) => error(e),
                });
            })),
        );
    }

    /// Sends every player to the address they joined with (the hosting's gateway, which
    /// holds them until the server runs on its new host), then stops; the stop saves.
    fn control_move_out(&mut self, reply: ControlReply) {
        use soulshale_protocol::packets::play::clientbound::Transfer;
        let mut transferred = 0;
        for player in self.global().players.snapshot() {
            let Some((host, port)) = player
                .details
                .as_ref()
                .and_then(|d| d.virtual_host())
                .and_then(|h| h.rsplit_once(':'))
                .and_then(|(host, port)| Some((host.to_owned(), port.parse::<u16>().ok()?)))
            else {
                continue;
            };
            player.sink.send(&Transfer {
                host,
                port: i32::from(port),
            });
            transferred += 1;
        }
        log::info!("Moving out: {transferred} players transferred, stopping");
        reply(json!({"ok": true, "transferred": transferred}));
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Source(u8);

    impl soulshale_command::Source for Source {
        fn permission_level(&self) -> u8 {
            self.0
        }

        fn online_player_names(&self) -> Vec<String> {
            Vec::new()
        }
    }

    fn dispatcher(hosted: bool) -> CommandDispatcher {
        let mut config = soulshale_config::Config::from_parts(
            soulshale_config::ServerProperties::default(),
            soulshale_config::toml::Table::new(),
            &soulshale_config::EnvOverrides::default(),
        )
        .expect("default configuration");
        config.hosted = hosted;
        config.server.commands.bukkit_commands = false;
        config.server.debug.session_recording = true;
        crate::commands::build_dispatcher(soulshale_command::limits::Limits::default(), &config)
    }

    #[test]
    fn refused_commands_need_the_admin_level() {
        let d = dispatcher(true);
        let (console, admin) = (Source(4), Source(ADMIN_LEVEL));
        for line in [
            "stop",
            "save-off",
            "soulshale fork list",
            "soul pregen status",
            "plugins",
        ] {
            assert!(d.parse_command(line, &console).is_err(), "{line} runs");
        }
        for line in ["stop", "save-off", "soulshale fork list"] {
            assert!(
                d.parse_command(line, &admin).is_ok(),
                "{line} fails for the admin"
            );
        }
        for line in [
            "difficulty hard",
            "time set day",
            "soulshale status",
            "soul session mark odd",
        ] {
            assert!(d.parse_command(line, &console).is_ok(), "{line} refused");
        }
        let open = dispatcher(false);
        assert!(open.parse_command("stop", &console).is_ok());
        assert!(open.parse_command("soulshale fork list", &console).is_ok());
    }

    #[test]
    fn console_lines_get_a_reason() {
        assert!(refusal("stop").is_some_and(|r| r.contains("Stop button")));
        assert!(refusal("/minecraft:save-off").is_some());
        assert!(refusal("soul fork list").is_some());
        assert_eq!(refusal("soulshale session mark lag"), None);
        assert_eq!(refusal("gamerule keepInventory true"), None);
        assert_eq!(refusal("stopwatch create a"), None);
        assert_eq!(clean_line("say a\u{7}b\n"), "say ab");
        assert_eq!(clean_line(&"x".repeat(2000)).len(), MAX_LINE);
    }

    #[test]
    fn hides_ip_addresses() {
        let hidden = |line: &str| redact_ips(line).into_owned();
        assert_eq!(
            hidden("Alex[/203.0.113.9:51234] logged in"),
            "Alex[/<ip hidden>] logged in"
        );
        assert_eq!(hidden("Banned IP 10.0.0.1"), "Banned IP <ip hidden>");
        assert_eq!(
            hidden("from /[2001:db8::7]:25565 and fe80::1"),
            "from /[<ip hidden>]:25565 and <ip hidden>"
        );
        for kept in [
            "[10:51:02] [Server thread/INFO]: Done (1.234s)!",
            "Minecraft 26.3, Soulshale 0.1.0-beta.25",
            "seed 1.2.3.4.5 and cafe::beef_x",
            "UUID 069a79f4-44e9-4726-a5be-fca90e38aaf5",
        ] {
            assert_eq!(hidden(kept), kept);
        }
    }

    #[test]
    fn backup_names() {
        assert_eq!(backup_name("last-sleep"), Ok(Some("last-sleep".to_owned())));
        assert!(backup_name("../x").is_err() && backup_name("").is_err());
    }
}
