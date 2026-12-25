//! Which plugins there are and what they ask of the server: the list `/plugins`, `/version` and
//! Query show, with the plugins other plugins host.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use crate::{Inner, PluginHost};

/// A plugin as `/plugins`, `/version <plugin>` and Query show it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginEntry {
    /// The section it is listed under: `None` for native Soulshale plugins, else the group the
    /// hosting plugin reported (`Bukkit`).
    pub group: Option<String>,
    /// Its name.
    pub name: String,
    /// Its version.
    pub version: String,
    /// Its description; may be empty.
    pub description: String,
    /// Its authors.
    pub authors: Vec<String>,
    /// Its website; may be empty.
    pub website: String,
    /// Whether it is enabled.
    pub enabled: bool,
    /// Why it is disabled when the server knows (a failed load, a crash), or, while it is
    /// enabled, what of it failed (its world generator); else empty.
    pub reason: String,
}

impl PluginHost {
    pub(crate) fn is_loaded(&self, id: &str) -> bool {
        self.inner
            .plugins
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|p| p.id() == id && p.enabled.load(Ordering::Acquire))
    }

    /// Ids of the enabled plugins in load order.
    pub fn plugins(&self) -> Vec<String> {
        self.inner
            .plugins
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|p| p.enabled.load(Ordering::Acquire))
            .map(|p| p.id().to_owned())
            .collect()
    }

    /// Whether the plugin `id` runs and hosts plugins (`set_hosted_plugins`).
    pub fn hosts_plugins(&self, id: &str) -> bool {
        let Some(plugin) = self.inner.native(id).filter(|p| p.runs()) else {
            return false;
        };
        let hosted = self.inner.hosted.read();
        let hosted = hosted.unwrap_or_else(PoisonError::into_inner);
        hosted.iter().any(|(host, _)| *host == plugin.local)
    }

    /// Whether an enabled plugin holds an empty server awake right now
    /// (`lifecycle.keep_awake`, work in progress that a sleep would interrupt).
    pub fn holds_awake(&self) -> bool {
        self.inner
            .plugins
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|p| p.enabled.load(Ordering::Acquire) && p.keeps_awake.load(Ordering::Relaxed))
    }

    /// Ids of the enabled plugins that keep a server awake (`performance.sleep`): all but the
    /// ones whose `plugin.toml` says `sleep-safe = true`. Plugins a native plugin hosts (the
    /// Paper/Spigot layer's) never say so: their schedulers expect ticks.
    pub fn plugins_keeping_awake(&self) -> Vec<String> {
        self.inner
            .plugins
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|p| p.enabled.load(Ordering::Acquire) && !p.manifest.sleep_safe)
            .map(|p| p.id().to_owned())
            .collect()
    }

    /// Whether an enabled plugin asks for values per world (`separate-values` in its
    /// `plugin.toml`).
    pub fn wants_separate_values(&self) -> bool {
        self.inner
            .plugins
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|p| p.enabled.load(Ordering::Acquire) && p.manifest.separate_values)
    }

    /// Every plugin for `/plugins`, `/version` and Query: the native plugins in load order
    /// (disabled ones too), then the plugins they host, as reported. A hosted plugin counts as
    /// disabled while its host is. A plugin whose world generator failed carries the reason.
    pub fn list(&self) -> Vec<PluginEntry> {
        let mut list = self.entries();
        for failure in self.generator_failures() {
            if let Some(entry) = list
                .iter_mut()
                .find(|e| e.name == failure.plugin && e.reason.is_empty())
            {
                entry.reason = failure.reason();
            }
        }
        list
    }

    fn entries(&self) -> Vec<PluginEntry> {
        let plugins = self
            .inner
            .plugins
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let enabled = |local: u32| {
            plugins
                .get(usize::try_from(local).unwrap_or(usize::MAX))
                .is_some_and(|p| p.enabled.load(Ordering::Acquire))
        };
        let mut list: Vec<PluginEntry> = plugins
            .iter()
            .filter(|p| !p.removed.load(Ordering::Acquire))
            .map(|p| PluginEntry {
                group: p.group.clone(),
                name: p.manifest.name.clone(),
                version: p.manifest.version.clone(),
                description: p.manifest.description.clone(),
                authors: p.manifest.authors.clone(),
                website: p.manifest.website.clone(),
                enabled: p.runs(),
                reason: p.stopped_by().unwrap_or_default(),
            })
            .collect();
        list.extend(
            self.inner
                .failed
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .map(|(_, entry)| entry.clone()),
        );
        let hosted = self
            .inner
            .hosted
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        for (host, entries) in hosted.iter() {
            let on = enabled(*host);
            list.extend(entries.iter().map(|e| PluginEntry {
                enabled: e.enabled && on,
                ..e.clone()
            }));
        }
        list
    }
}

impl Inner {
    /// Replaces the plugins `local` hosts.
    pub(crate) fn set_hosted(&self, local: u32, entries: Vec<PluginEntry>) {
        // They run threads of their own: the first one may ask for a world while the handler
        // that waits for it runs already.
        if let Some(plugin) = self.plugin(local) {
            plugin.threads.store(true, Ordering::Relaxed);
        }
        let mut hosted = self.hosted.write().unwrap_or_else(PoisonError::into_inner);
        hosted.retain(|(p, _)| *p != local);
        if !entries.is_empty() {
            hosted.push((local, entries));
        }
    }
}
