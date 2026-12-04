//! Settings the server derives from its configuration at startup.

use std::sync::Arc;
use std::thread::JoinHandle;

use soulshale_config::{Config, RuleSet};

/// The command parser limits from `soulshale.toml` (`commands.*`).
pub(super) fn command_limits(config: &Config) -> soulshale_command::limits::Limits {
    let c = &config.server.commands;
    let size = |v: u32| usize::try_from(v).unwrap_or(usize::MAX);
    soulshale_command::limits::Limits {
        max_command_length: size(c.max_command_length),
        max_suggestion_input: size(c.max_suggestion_input),
        max_suggestions: size(c.max_suggestions),
        max_message_length: size(c.max_message_length),
        max_nbt_depth: c.max_nbt_depth,
        max_nbt_path_nodes: size(c.max_nbt_path_nodes),
        max_selector_options: size(c.max_selector_options),
        max_message_selectors: size(c.max_message_selectors),
        max_redirect_depth: size(c.max_redirect_depth),
    }
}

/// The chat settings: secure chat is enforced when `enforce-secure-profile` is on, the server
/// runs in online mode and Mojang's keys could be fetched (`enforceSecureProfile`).
pub(super) fn chat_settings(
    config: &Config,
    services_keys: Option<JoinHandle<Result<Vec<Vec<u8>>, String>>>,
) -> soulshale_game::player::chat::ChatSettings {
    use soulshale_game::player::chat::{ChatSettings, ServicesKeys};
    let keys = match services_keys.map(JoinHandle::join) {
        Some(Ok(Ok(keys))) => ServicesKeys::from_der(keys.iter().map(Vec::as_slice)),
        Some(Ok(Err(e))) => {
            log::warn!("Failed to fetch Mojang's services keys, chat cannot be verified: {e}");
            ServicesKeys::default()
        }
        Some(Err(_)) | None => ServicesKeys::default(),
    };
    let p = &config.properties;
    ChatSettings {
        enforce_secure: p.enforce_secure_profile && p.online_mode && !keys.is_empty(),
        keys: Arc::new(keys),
        chat_spam_threshold: p.chat_spam_threshold_seconds.saturating_mul(20),
        command_spam_threshold: p.command_spam_threshold_seconds.saturating_mul(20),
        max_pending_messages: usize::try_from(config.server.chat.max_pending_messages)
            .unwrap_or(4096),
        count_refused_commands: config.server.commands.count_refused_commands,
        book_resolution_for_everyone: config.server.commands.book_resolution_for_everyone,
        joined_parse_error: config.server.commands.joined_parse_error,
    }
}

/// Adds the rules that differ between `old` and `new` to `report`.
pub(super) fn changed_rules<R: RuleSet>(
    old: &R,
    new: &R,
    world: Option<&str>,
    report: &mut super::ReloadReport,
) {
    for info in R::RULES {
        if old.get(info.key) == new.get(info.key) {
            continue;
        }
        let key = match world {
            Some(w) => format!("{w}/{}", info.key),
            None => info.key.to_owned(),
        };
        let list = if info.restart {
            &mut report.restart
        } else {
            &mut report.applied
        };
        if !list.contains(&key) {
            list.push(key);
        }
    }
}
