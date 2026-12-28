//! `soulshale.slots`: the host side of [`soulshale_abi::slots`].

#[allow(
    unused_imports,
    clippy::wildcard_imports,
    reason = "the generated code names the types of the definition"
)]
use soulshale_abi::slots::*;
#[allow(
    unused_imports,
    clippy::wildcard_imports,
    reason = "the generated code names the definition's types"
)]
use soulshale_abi::{
    Aabb, BlockBox, BlockPos, BlockState, Bool, Bytes, Ctx, DataValue, Each, In, InOut, ItemStack,
    Items, ItemsMut, Key, Location, Opt, Owner, PluginId, Ptr, Str, Text, Uuid, Value, Vec3,
    WorldHandle,
};

soulshale_abi::soulshale_slots!(crate::api::generate::host_interface {
    global SlotsGlobal, read SlotsRead, write SlotsWrite, host SlotsHost;
});

use std::ffi::c_void;
use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use soulshale_abi::status;

use crate::api::{Error, HostCall, Result};
use crate::generator::NamedGenerator;
use crate::{Inner, PermissionCheck, PermissionProvider, Plugin, Shared};

/// Most ids listed behind one generator, and the longest of them in bytes.
const MAX_GENERATOR_IDS: usize = 1024;
const MAX_GENERATOR_ID: usize = 256;

impl Inner {
    /// Refuses a registration of a provider outside `load`; `Ok(false)` during a development
    /// reload, where the old build's provider stays until a restart.
    fn may_provide(&self, plugin: &Plugin, what: &str) -> Result<bool> {
        if self.is_reloading(plugin) {
            log::warn!(
                "[{}] a new {what} takes effect after a restart",
                plugin.id()
            );
            return Ok(false);
        }
        if !self.may_register(plugin) {
            return Err(Error::wrong_phase());
        }
        self.only_at_start(plugin, what)?;
        Ok(true)
    }

    /// Refuses what the server reads once at its start to a native plugin that is turned on
    /// while the server runs, and notes it: the plugin starts with the server instead.
    pub(crate) fn only_at_start(&self, plugin: &Plugin, what: &str) -> Result<()> {
        if self.is_running() && plugin.parent.is_none() && plugin.loading.load(Ordering::Acquire) {
            let _ = plugin.needs_start.set(what.to_owned());
            return Err(Error::new(
                status::WRONG_PHASE,
                format!("a {what} is only read when the server starts"),
            ));
        }
        Ok(())
    }

    /// Fills the `chunk-generator` slot.
    pub(crate) fn provide_generator(&self, plugin: &Plugin, spec: &GeneratorSpec) -> Result<()> {
        if !self.may_provide(plugin, "chunk generator")? {
            return Ok(());
        }
        if !plugin
            .manifest
            .provides
            .iter()
            .any(|p| p == "chunk-generator")
        {
            log::error!(
                "Plugin {} provides a chunk generator but does not declare it: add \
                 provides = [\"chunk-generator\"] to its plugin.toml",
                plugin.id()
            );
            return Err(Error::new(status::UNSUPPORTED, "the slot is not declared"));
        }
        let mut slot = self
            .generator
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((other, kept)) = slot.as_mut() {
            // As a named one: a restarted plugin registers its generator again.
            if *other == plugin.local && self.is_restarting(plugin) {
                *kept = Shared(*spec);
                return Ok(());
            }
            let other = self.plugin(*other).map_or_default(|p| p.id().to_owned());
            log::error!(
                "Slot chunk-generator is already filled by plugin {other}; plugin {} cannot replace it",
                plugin.id()
            );
            return Err(Error::new(status::ERROR, "the slot is taken"));
        }
        *slot = Some((plugin.local, Shared(*spec)));
        Ok(())
    }

    /// Fills the `player-data` slot.
    pub(crate) fn provide_player_data(&self, plugin: &Plugin, spec: &PlayerDataSpec) -> Result<()> {
        if !self.may_provide(plugin, "player data store")? {
            return Ok(());
        }
        if !plugin.manifest.provides.iter().any(|p| p == "player-data") {
            log::error!(
                "Plugin {} provides a player data store but does not declare it: add \
                 provides = [\"player-data\"] to its plugin.toml",
                plugin.id()
            );
            return Err(Error::new(status::UNSUPPORTED, "the slot is not declared"));
        }
        let mut slot = self
            .player_data
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((other, _)) = slot.as_ref() {
            let other = self.plugin(*other).map_or_default(|p| p.id().to_owned());
            log::error!(
                "Slot player-data is already filled by plugin {other}; plugin {} cannot replace it",
                plugin.id()
            );
            return Err(Error::new(status::ERROR, "the slot is taken"));
        }
        *slot = Some((plugin.local, Shared(*spec)));
        Ok(())
    }

    /// Adds a named generator.
    pub(crate) fn add_generator(
        &self,
        plugin: &Plugin,
        name: &str,
        spec: &GeneratorSpec,
    ) -> Result<()> {
        if !self.may_provide(plugin, &format!("generator {name}"))? {
            return Ok(());
        }
        if !crate::generator::valid_generator_name(name) {
            return Err(Error::invalid(format!("{name:?} is no generator name")));
        }
        let mut named = self
            .named_generators
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(kept) = named.iter_mut().find(|g| g.name == name) {
            // A restarted plugin registers its generator again: worlds that use it keep it.
            if kept.plugin == plugin.local && self.is_restarting(plugin) {
                kept.spec = Shared(*spec);
                kept.ids.clear();
                return Ok(());
            }
            let other = self
                .plugin(kept.plugin)
                .map_or_default(|p| p.id().to_owned());
            log::error!(
                "Generator {name} is already registered by plugin {other}; plugin {} cannot \
                 register it too",
                plugin.id()
            );
            return Err(Error::new(status::ERROR, "the name is taken"));
        }
        named.push(NamedGenerator {
            name: name.to_owned(),
            plugin: plugin.local,
            spec: Shared(*spec),
            ids: Vec::new(),
        });
        Ok(())
    }

    /// Replaces the ids listed behind the plugin's generator `name`.
    pub(crate) fn set_generator_ids(
        &self,
        plugin: &Plugin,
        name: &str,
        ids: &[&str],
    ) -> Result<()> {
        if ids.len() > MAX_GENERATOR_IDS {
            return Err(Error::invalid(format!(
                "more than {MAX_GENERATOR_IDS} generator ids"
            )));
        }
        let mut kept: Vec<String> = Vec::with_capacity(ids.len());
        let mut seen = std::collections::HashSet::new();
        for &id in ids {
            if id.is_empty() || id.len() > MAX_GENERATOR_ID || id.contains(char::is_control) {
                return Err(Error::invalid(format!("{id:?} is no generator id")));
            }
            if seen.insert(id) {
                kept.push(id.to_owned());
            }
        }
        let mut named = self
            .named_generators
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let own = |g: &&mut NamedGenerator| g.name == name && g.plugin == plugin.local;
        let Some(generator) = named.iter_mut().find(own) else {
            return Err(Error::not_found("the plugin registered no such generator"));
        };
        generator.ids = kept;
        Ok(())
    }

    /// Adds the density function type `<plugin>:<name>`.
    pub(crate) fn add_density_function(
        &self,
        plugin: &Plugin,
        name: &str,
        spec: &DensityFunctionSpec,
    ) -> Result<()> {
        if !self.may_provide(plugin, &format!("density function {name}"))? {
            return Ok(());
        }
        if !crate::density::valid_density_name(name) {
            return Err(Error::invalid(format!(
                "{name:?} is no density function name"
            )));
        }
        let key = format!("{}:{name}", plugin.id());
        let mut types = self
            .density_functions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(kept) = types.iter_mut().find(|t| t.key == key) {
            // A restarted plugin registers its type again: worlds that use it keep it.
            if kept.plugin == plugin.local && self.is_restarting(plugin) {
                kept.spec = Shared(*spec);
                return Ok(());
            }
            log::error!("Density function {key} is already registered");
            return Err(Error::new(status::ERROR, "the name is taken"));
        }
        types.push(crate::density::DensityType {
            key,
            plugin: plugin.local,
            spec: Shared(*spec),
        });
        Ok(())
    }

    /// Adds a chunk populator.
    pub(crate) fn add_populator(&self, plugin: &Plugin, spec: &PopulatorSpec) -> Result<()> {
        if !self.may_provide(plugin, "chunk populator")? {
            return Ok(());
        }
        if !matches!(
            spec.stage,
            gen_stage::AFTER_SURFACE | gen_stage::AFTER_FEATURES
        ) {
            return Err(Error::invalid("invalid populator"));
        }
        if spec.flags & !populator_flag::BIOMES != 0 {
            return Err(Error::invalid("unknown populator flags"));
        }
        if spec.flags & populator_flag::BIOMES != 0 && spec.stage != gen_stage::AFTER_FEATURES {
            return Err(Error::invalid(
                "a populator changes biomes only after the features",
            ));
        }
        self.populators
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((plugin.local, Shared(*spec)));
        Ok(())
    }

    /// Makes `plugin` the permission provider.
    pub(crate) fn set_permission_provider(
        &self,
        plugin: &Plugin,
        check: PermissionCheck,
        user: *mut c_void,
    ) -> Result<()> {
        if !self.may_register(plugin) {
            return Err(Error::wrong_phase());
        }
        let mut provider = self
            .permission
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = provider.as_ref()
            && existing.plugin != plugin.local
        {
            let other = self.plugin(existing.plugin).map(|p| p.id().to_owned());
            log::error!(
                "Plugin {} cannot become the permission provider: {} already is",
                plugin.id(),
                other.unwrap_or_default()
            );
            return Err(Error::new(
                status::ERROR,
                "another plugin is the permission provider",
            ));
        }
        *provider = Some(PermissionProvider {
            plugin: plugin.local,
            check,
            user: Shared(user),
        });
        Ok(())
    }
}

impl SlotsHost for HostCall<'_> {
    fn generator(&self, spec: &GeneratorSpec) -> Result<()> {
        if spec.flags & generator_flag::REPLACE != 0 {
            self.inner.provide_generator(self.plugin, spec)
        } else {
            // SAFETY: the plugin's string is valid for the call.
            let name = unsafe { crate::api::generate::str_arg(spec.name) }?;
            self.inner.add_generator(self.plugin, name, spec)
        }
    }

    fn generator_ids(&self, name: &str, ids: &[Str]) -> Result<()> {
        let ids = ids
            .iter()
            // SAFETY: the strings of the list the plugin passed, valid for the call.
            .map(|id| unsafe { crate::api::record_str(*id) })
            .collect::<Result<Vec<_>>>()?;
        self.inner.set_generator_ids(self.plugin, name, &ids)
    }

    fn populator(&self, spec: &PopulatorSpec) -> Result<()> {
        self.inner.add_populator(self.plugin, spec)
    }

    fn permissions(&self, provider: PermissionFn, user: Ptr) -> Result<()> {
        self.inner.set_permission_provider(
            self.plugin,
            PermissionCheck::Plain(provider),
            user.cast_mut(),
        )
    }

    fn permissions_with_location(
        &self,
        provider: PermissionWithLocationFn,
        user: Ptr,
    ) -> Result<()> {
        self.inner.set_permission_provider(
            self.plugin,
            PermissionCheck::Located(provider),
            user.cast_mut(),
        )
    }

    fn density_function(&self, spec: &DensityFunctionSpec) -> Result<()> {
        if (spec.size as usize) < size_of::<DensityFunctionSpec>() {
            return Err(Error::invalid("the density function spec is too small"));
        }
        // SAFETY: the plugin's string is valid for the call.
        let name = unsafe { crate::api::generate::str_arg(spec.name) }?;
        self.inner.add_density_function(self.plugin, name, spec)
    }

    fn player_data(&self, spec: &PlayerDataSpec) -> Result<()> {
        if (spec.size as usize) < size_of::<PlayerDataSpec>() {
            return Err(Error::invalid("the player data spec is too small"));
        }
        self.inner.provide_player_data(self.plugin, spec)
    }

    fn mark_post_processing(&self, chunk: &GenChunk, positions: &[BlockPos]) -> Result<()> {
        crate::generator::mark_post_processing(chunk, positions)
    }
}
