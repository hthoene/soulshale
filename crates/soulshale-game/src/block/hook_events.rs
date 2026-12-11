//! Plugin events of block changes (`soulshale_abi::events::event::BLOCK_GROW`, `BLOCK_FORM`,
//! `BLOCK_SPREAD`, `BLOCK_FADE` and kin), Bukkit's `CraftEventFactory.handleBlock*Event`: a
//! hook site asks before it writes the new state, and a cancelled event leaves the block as
//! it is. Without a listening plugin every helper is one branch.

use soulshale_base::BlockPos;
use soulshale_data::block::BlockState;

use crate::hooks::Event;
use crate::level::Level;

/// A block state as text: `minecraft:oak_log[axis=y]` (the `key` of block change events).
pub fn state_text(state: BlockState) -> String {
    let mut text = state.block().name().to_owned();
    let mut properties = state.properties().peekable();
    if properties.peek().is_some() {
        text.push('[');
        for (i, (name, value)) in properties.enumerate() {
            if i > 0 {
                text.push(',');
            }
            text.push_str(name);
            text.push('=');
            text.push_str(value);
        }
        text.push(']');
    }
    text
}

/// Whether plugins let the block at `pos` become `new` (`kind` one of `BLOCK_GROW`,
/// `BLOCK_FORM`, `BLOCK_SPREAD`, `BLOCK_FADE`: `pos`, `key` the old state, `state` the new
/// one). `true` when no plugin listens.
#[inline]
pub fn allows(level: &Level, kind: u32, pos: BlockPos, new: BlockState) -> bool {
    match level.hooks_for(kind) {
        None => true,
        Some(hooks) => {
            let mut ev = Event {
                pos,
                key: state_text(level.block(pos)),
                state: Some(new),
                ..Event::new(kind)
            };
            hooks.event(crate::hooks::HookWorld::of(level), &mut ev);
            !ev.cancelled
        }
    }
}

/// `level.setBlock(pos, new, flags)` unless a plugin cancels the change event `kind` (see
/// [`allows`]); `false` when cancelled or nothing changed.
#[inline]
pub fn set_block(level: &mut Level, kind: u32, pos: BlockPos, new: BlockState, flags: u32) -> bool {
    allows(level, kind, pos, new) && level.set_block(pos, new, flags)
}

/// [`set_block`] with `Block.UPDATE_ALL` (`setBlockAndUpdate`).
#[inline]
pub fn set_block_and_update(level: &mut Level, kind: u32, pos: BlockPos, new: BlockState) -> bool {
    allows(level, kind, pos, new) && level.set_block_and_update(pos, new)
}

/// Whether plugins let fire start at `pos` (`BLOCK_IGNITE`, Bukkit's `BlockIgniteEvent`):
/// `cause` from `soulshale_abi::events::ignite_cause`, `entity` and `player` the cause when known (0
/// otherwise). `true` when no plugin listens.
#[inline]
pub fn may_ignite(level: &Level, pos: BlockPos, cause: u32, entity: u128, player: u128) -> bool {
    match level.hooks_for(soulshale_abi::events::event::BLOCK_IGNITE) {
        None => true,
        Some(hooks) => {
            let mut ev = Event {
                pos,
                cause,
                entity,
                player,
                state: Some(level.block(pos)),
                ..Event::new(soulshale_abi::events::event::BLOCK_IGNITE)
            };
            hooks.event(crate::hooks::HookWorld::of(level), &mut ev);
            !ev.cancelled
        }
    }
}

/// Fires the event `build` makes when a plugin listens to `kind` (the slots of
/// `soulshale_abi::events::event` fill it as the plugin host's `api::events::systems` reads it):
/// the event with the handlers' changes, `None` when no plugin listens.
#[inline]
pub fn fire(level: &Level, kind: u32, build: impl FnOnce() -> Event) -> Option<Event> {
    let hooks = level.hooks_for(kind)?;
    let mut ev = Event { kind, ..build() };
    hooks.event(crate::hooks::HookWorld::of(level), &mut ev);
    Some(ev)
}

/// Whether plugins let the event `build` makes happen (see [`fire`]); `true` when no plugin
/// listens.
#[inline]
pub fn passes(level: &Level, kind: u32, build: impl FnOnce() -> Event) -> bool {
    fire(level, kind, build).is_none_or(|ev| !ev.cancelled)
}

/// The power a redstone component at `pos` gets (`BLOCK_REDSTONE`, Bukkit's
/// `BlockRedstoneEvent`): `new` unless a plugin changes it.
#[inline]
pub fn redstone(level: &Level, pos: BlockPos, state: BlockState, old: i32, new: i32) -> i32 {
    fire(level, soulshale_abi::events::event::BLOCK_REDSTONE, || {
        Event {
            pos,
            state: Some(state),
            value: i64::from(old),
            extra: i64::from(new),
            ..Event::default()
        }
    })
    .map_or(new, |ev| {
        i32::try_from(ev.extra.clamp(0, 15)).unwrap_or(new)
    })
}

/// The UUID of an entity for an event (0 for none or unknown).
#[inline]
pub fn uuid(level: &Level, id: Option<soulshale_world::entity::EntityId>) -> u128 {
    id.and_then(|id| level.entities.store.get(id))
        .map_or(0, |e| e.uuid())
}

/// Whether plugins let the block at `pos` react to a neighbour update from a `source` block
/// (`BLOCK_PHYSICS`, Bukkit's `BlockPhysicsEvent`; the source position is not known: `from` is
/// `pos`, `key` the source block's default state). `true` when no plugin listens.
#[inline]
pub fn physics(
    level: &Level,
    pos: BlockPos,
    state: BlockState,
    source: soulshale_data::block::BlockId,
) -> bool {
    passes(level, soulshale_abi::events::event::BLOCK_PHYSICS, || {
        Event {
            pos,
            state: Some(state),
            key: state_text(source.default_state()),
            from: crate::hooks::Place {
                pos: [f64::from(pos.x), f64::from(pos.y), f64::from(pos.z)],
                ..crate::hooks::Place::default()
            },
            ..Event::default()
        }
    })
}

/// `BLOCK_DISPENSE_LOOT` (Bukkit's `BlockDispenseLootEvent`) of a trial spawner or vault at
/// `pos` ejecting `items` from `table` (for `player`, 0 for none): whether it goes on; a
/// handler may change the items.
pub fn dispense_loot(
    level: &Level,
    pos: BlockPos,
    player: u128,
    table: &str,
    items: &mut Vec<crate::item::ItemStack>,
) -> bool {
    let kind = soulshale_abi::events::event::BLOCK_DISPENSE_LOOT;
    let Some(ev) = fire(level, kind, || Event {
        pos,
        player,
        key: table.to_owned(),
        item: crate::hooks::items_snbt(&*items),
        ..Event::default()
    }) else {
        return true;
    };
    if let Some(loot) = crate::hooks::drops_out(&ev) {
        *items = loot;
    }
    !ev.cancelled
}

/// `BLOCK_DESTROY` (Paper's `BlockDestroyEvent`) of `state` at `pos` turning into `fluid`,
/// then its break particles and drops (by `breaker`) unless a plugin stopped them: false when
/// cancelled (the block stays).
pub fn destroy(
    level: &mut Level,
    pos: BlockPos,
    state: BlockState,
    fluid: BlockState,
    drop: bool,
    breaker: Option<soulshale_world::entity::EntityId>,
) -> bool {
    let kind = soulshale_abi::events::event::BLOCK_DESTROY;
    let ev = fire(level, kind, || Event {
        pos,
        key: state_text(state),
        state: Some(fluid),
        flags: u32::from(drop) | 2,
        ..Event::default()
    });
    let (drop, effect) = match ev {
        Some(ev) if ev.cancelled => return false,
        Some(ev) => (ev.flags & 1 != 0, ev.flags & 2 != 0),
        None => (drop, true),
    };
    if effect {
        super::drops::destroy_particles(level, pos, state);
    }
    if drop {
        super::drops::drop_resources(level, pos, state, breaker);
    }
    true
}
