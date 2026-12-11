//! `soulshale.worldgen`: the host side of [`soulshale_abi::worldgen`], and the plugins'
//! structure hook of a world: `STRUCTURE_GENERATE` before a structure places its part in a
//! generating chunk, with the transformers its handlers add.
//!
//! The event runs on the world generation thread that places the part, with no world in the
//! handlers' context, so their world, chunk, block and entity calls are refused instead of
//! waiting for generation. The transformers are kept per thread for the dispatch running on
//! it ([`ADDED`]).

#[allow(
    unused_imports,
    clippy::wildcard_imports,
    reason = "the generated code names the types of the definition"
)]
use soulshale_abi::worldgen::*;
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

soulshale_abi::soulshale_worldgen!(crate::api::generate::host_interface {
    global WorldgenGlobal, read WorldgenRead, write WorldgenWrite, host WorldgenHost;
});

use std::cell::RefCell;
use std::sync::Arc;

use soulshale_abi::events as ev;
use soulshale_abi::status;
use soulshale_chunk::slots::{StructureDecision, StructureHook, StructurePart, StructureTransform};

use crate::api::events::convert::Conv;
use crate::api::{Error, HostCall, Result};
use crate::events::bus::{self, record};
use crate::{Inner, Plugin};

thread_local! {
    /// The transformers the handlers of the `STRUCTURE_GENERATE` dispatch running on this
    /// thread added; `None` outside one.
    static ADDED: RefCell<Option<Vec<Added>>> = const { RefCell::new(None) };
}

/// Transformers one plugin added.
struct Added {
    plugin: Arc<Plugin>,
    spec: StructureTransformer,
}

impl Drop for Added {
    fn drop(&mut self) {
        if let Some(drop) = self.spec.drop {
            let user = self.spec.user;
            self.plugin.call_provider(|| {
                // SAFETY: the plugin's function and data, released once as its record says.
                unsafe { drop(user) };
                status::OK
            });
        }
    }
}

impl WorldgenHost for HostCall<'_> {
    fn transform(&self, spec: &StructureTransformer) -> Result<()> {
        if (spec.size as usize) < size_of::<StructureTransformer>() {
            return Err(Error::invalid("the spec is too small"));
        }
        ADDED.with(|added| match added.borrow_mut().as_mut() {
            Some(list) => {
                list.push(Added {
                    plugin: Arc::clone(self.plugin),
                    spec: *spec,
                });
                Ok(())
            }
            None => Err(Error::new(
                status::WRONG_PHASE,
                "transformers are added by a STRUCTURE_GENERATE handler",
            )),
        })
    }
}

/// The plugins' structure hook of the world with index `world`.
#[derive(Debug)]
pub(crate) struct Hook {
    pub(crate) inner: Arc<Inner>,
    pub(crate) world: u32,
}

impl StructureHook for Hook {
    fn wants(&self) -> bool {
        self.inner
            .events
            .wants(soulshale_abi::events::event::STRUCTURE_GENERATE)
    }

    fn placing(&self, part: &StructurePart<'_>) -> StructureDecision {
        let outer = ADDED.with(|added| added.borrow_mut().replace(Vec::new()));
        let (min, max) = part.bounds;
        let world = self.world;
        let cancelled = self.inner.fire_kind(
            soulshale_abi::events::event::STRUCTURE_GENERATE,
            None,
            false,
            &mut |c: &mut bool, conv: &mut Conv, h: bus::Handlers<'_>| {
                record!(
                    h,
                    c,
                    ev::event::STRUCTURE_GENERATE,
                    ev::StructureGenerateEvent {
                        world: conv.world(world),
                        structure: Conv::key(part.structure),
                        chunk_x: part.chunk.x,
                        chunk_z: part.chunk.z,
                        bounds: BlockBox {
                            min: BlockPos {
                                x: min.x,
                                y: min.y,
                                z: min.z,
                            },
                            max: BlockPos {
                                x: max.x,
                                y: max.y,
                                z: max.z,
                            },
                        }
                    }
                );
            },
        );
        let added = ADDED
            .with(|a| std::mem::replace(&mut *a.borrow_mut(), outer))
            .unwrap_or_default();
        if cancelled {
            // Dropping releases the transformers: the part is left out.
            drop(added);
            StructureDecision::Skip
        } else if added.is_empty() {
            StructureDecision::Place
        } else {
            StructureDecision::Transform(Box::new(Transformers(added)))
        }
    }
}

/// The transformers of one structure part, in the order they were added.
struct Transformers(Vec<Added>);

impl StructureTransform for Transformers {
    fn block(
        &mut self,
        pos: soulshale_base::BlockPos,
        state: soulshale_data::block::BlockState,
        world: soulshale_data::block::BlockState,
    ) -> soulshale_data::block::BlockState {
        let at = BlockPos {
            x: pos.x,
            y: pos.y,
            z: pos.z,
        };
        let mut current = u32::from(state.0);
        for added in &self.0 {
            let Some(f) = added.spec.block else {
                continue;
            };
            let (user, mut out) = (added.spec.user, current);
            let s = added.plugin.call_provider(|| {
                // SAFETY: the plugin's transformer and its data, valid until `drop`; `out`
                // lives through the call.
                unsafe { f(user, at, current, u32::from(world.0), &raw mut out) }
            });
            if s == status::OK {
                current = out;
            }
        }
        u16::try_from(current)
            .ok()
            .map(soulshale_data::block::BlockState)
            .filter(|s| s.is_valid())
            .unwrap_or(state)
    }

    fn entity(&mut self, data: &mut String) -> bool {
        for added in &self.0 {
            let Some(f) = added.spec.entity else {
                continue;
            };
            let user = added.spec.user;
            let mut keep: Bool = 1;
            let slot = crate::events::TextSlot::new();
            let s = added.plugin.call_provider(|| {
                // SAFETY: the plugin's transformer and its data, valid until `drop`; the text
                // and the out records live through the call.
                unsafe { f(user, Str::new(data.as_str()), slot.out(), &raw mut keep) }
            });
            let replaced = match slot.take() {
                Some(crate::events::NewText::Plain(t) | crate::events::NewText::Json(t)) => Some(t),
                None => None,
            };
            if s != status::OK {
                continue;
            }
            if keep == 0 {
                return false;
            }
            if let Some(new) = replaced {
                *data = new;
            }
        }
        true
    }
}

impl crate::PluginHost {
    /// The plugins' structure hook of the world with index `world` (`STRUCTURE_GENERATE`), to
    /// give its generator when it starts.
    pub fn structure_hook(&self, world: u32) -> Arc<dyn StructureHook> {
        Arc::new(Hook {
            inner: Arc::clone(&self.inner),
            world,
        })
    }
}
