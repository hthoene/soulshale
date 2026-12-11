//! `soulshale.worlds`: the host side of [`soulshale_abi::worlds`].

#[allow(
    unused_imports,
    clippy::wildcard_imports,
    reason = "the generated code names the types of the definition"
)]
use soulshale_abi::worlds::*;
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

soulshale_abi::soulshale_worlds!(crate::api::generate::host_interface {
    global WorldsGlobal, read WorldsRead, write WorldsWrite, host WorldsHost;
});

use crate::api::{Error, HostCall, Result, world_handle};
use crate::context::CallCtx;

impl WorldsHost for HostCall<'_> {
    fn open(&self, ctx: &mut CallCtx<'_, '_>, spec: &WorldCreate) -> Result<WorldHandle> {
        if (spec.size as usize) < std::mem::offset_of!(WorldCreate, dimension_type)
            || spec.environment > environment::THE_END
        {
            return Err(Error::invalid("invalid world spec"));
        }
        // SAFETY: the plugin's strings are valid for the call.
        let (name, generator) = unsafe {
            (
                crate::api::record_str(spec.name)?,
                crate::api::record_str(spec.generator)?,
            )
        };
        let mut creator = crate::WorldCreator {
            name,
            environment: spec.environment,
            generator,
            seed: (spec.flags & world_create_flag::SEED != 0).then_some(spec.seed),
            structures: spec.flags & world_create_flag::NO_STRUCTURES == 0,
            dimension_type: "",
            spawn: None,
            base: crate::WorldCreator::base_of(spec.flags),
        };
        if spec.size as usize >= std::mem::offset_of!(WorldCreate, spawn) {
            // SAFETY: the plugin's string is valid for the call.
            creator.dimension_type = unsafe { crate::api::record_str(spec.dimension_type) }?;
        }
        if spec.size as usize >= size_of::<WorldCreate>()
            && spec.flags & world_create_flag::SPAWN != 0
        {
            creator.spawn = Some(([spec.spawn.x, spec.spawn.y, spec.spawn.z], spec.spawn_yaw));
        }
        let create = spec.flags & world_create_flag::EXISTING == 0;
        let server = self.inner.server().ok_or_else(Error::wrong_phase)?;
        if let Some(worlds) = ctx.worlds.as_deref_mut() {
            return worlds
                .open_world(&creator, create)
                .map(|index| world_handle(server.api(), index))
                .map_err(Error::from);
        }
        // Without the worlds lent: created or loaded by the server in its next phase.
        <dyn crate::api::Server as WorldsGlobal>::create(
            server.api(),
            &crate::api::Caller::new(self.plugin),
            spec,
        )
    }
}
