//! Paper's `block-updates` settings, for servers whose plugins ask to set them there.

use std::path::Path;

use soulshale_platform::fs;

use crate::Config;
use crate::migrate::{PAPER_GLOBAL, Yaml, yaml_error};
use crate::rule::RuleSet;

/// The section, the same here and in Paper's file.
const SECTION: &str = "block-updates";

/// Turns on the `block-updates` rules that Paper's `config/paper-global.yml` in `dir` turns on
/// and the operator does not set in `soulshale.toml`.
pub(crate) fn take_from_paper(config: &mut Config, dir: &Path) {
    let Ok(text) = fs::read_to_string(dir.join(PAPER_GLOBAL)) else {
        return;
    };
    if let Some(error) = yaml_error(&text) {
        log::error!("{PAPER_GLOBAL} is no valid YAML ({error}): its {SECTION} are not read");
        return;
    }
    let paper = Yaml::parse(&text);
    let keys = crate::WorldRules::RULES
        .iter()
        .filter_map(|rule| Some((rule.key, rule.key.strip_prefix(SECTION)?.strip_prefix('.')?)));
    for (key, name) in keys {
        let on = paper.at(&[SECTION, name]).and_then(Yaml::text);
        if !on.is_some_and(|v| {
            ["true", "yes", "on"]
                .iter()
                .any(|on| v.eq_ignore_ascii_case(on))
        }) {
            continue;
        }
        match config.adapt_default(key, |_| Some(toml::Value::Boolean(true))) {
            Ok(Some(_)) => log::info!("{key} is on ({PAPER_GLOBAL})"),
            Ok(None) => {}
            Err(e) => log::error!("{PAPER_GLOBAL}: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn papers_settings_count_where_soulshale_sets_none() {
        let dir = std::env::temp_dir().join(format!("soulshale-updates-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("config")).unwrap();
        let rules = |toml: &str, paper: &str| {
            fs::write(dir.join(crate::SOULSHALE_FILE), toml).unwrap();
            fs::write(dir.join(PAPER_GLOBAL), paper).unwrap();
            let config = Config::load(&dir).unwrap();
            let r = config.world_rules("minecraft:overworld").block_updates;
            [
                r.disable_chorus_plant_updates,
                r.disable_mushroom_block_updates,
                r.disable_noteblock_updates,
                r.disable_tripwire_updates,
            ]
        };
        let toml = "profile = \"balanced\"\n";
        assert_eq!(rules(toml, "block-updates:\n"), [false; 4]);
        let paper = "block-updates:\n  disable-chorus-plant-updates: true\n  \
                     disable-mushroom-block-updates: true\n  disable-noteblock-updates: true\n  \
                     disable-tripwire-updates: true\n";
        assert_eq!(rules(toml, paper), [true; 4]);
        let own = format!("{toml}[block-updates]\ndisable-noteblock-updates = false\n");
        assert_eq!(rules(&own, paper), [true, true, false, true]);
        let _ = fs::remove_dir_all(&dir);
    }
}
