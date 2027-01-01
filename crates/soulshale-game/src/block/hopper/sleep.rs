//! Sleeping hoppers: a hopper whose last `tryMoveItems` moved nothing and changed nothing
//! skips the next attempts until something the attempt reads changes. The attempt is a
//! function of the hopper's own stacks and state, the blocks in front and above (with the
//! other halves of double chests there), their block entities, the entities where the hopper
//! looks for container entities and items, and the answers of plugins it asked; while
//! none of these changes, it would move nothing again. Every transfer still runs Vanilla's
//! code in the tick Vanilla runs it. A hopper a signal locks sleeps until its own state or
//! contents change.
//!
//! What a sleeping hopper waits for ([`Rest`]) lies apart from it. Each tick the block entity
//! pass asks [`rests_on`], which only compares change stamps by place; where one moved, the
//! hopper ticks and [`asleep`] looks at the blocks and block entities themselves.

use std::sync::OnceLock;

use crate::hooks::EventKind;
use soulshale_base::{Aabb, BlockPos, Direction};
use soulshale_data::block::BlockState;
use soulshale_data::block::property::FACING;
use soulshale_data::entity::{ENTITY_TYPES, EntityTypeId, ids as entity_ids};
use soulshale_world::entity::KindSet;

use crate::block::container::ContainerRef;
use crate::state::level::Level;
use crate::state::level::block_entity::BlockEntity;

pub use crate::state::block::hopper::sleep::Sleep;
use crate::state::block::hopper::sleep::{Rest, RestId, Watched};

impl Sleep {
    /// Whether the hopper sleeps.
    pub fn is_asleep(&self) -> bool {
        self.rest.is_some()
    }
}

/// Runtime state, not data: hoppers compare equal whether they sleep or not.
impl PartialEq for Sleep {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Whether a hopper may sleep now after an attempt that came to no move of an item (or did:
/// `moves`): the rule is on and the attempt asked plugins nothing. They hear of every search, and
/// of a move they may refuse now and allow later. An item to pick up keeps the hopper awake by
/// itself ([`holds`]).
fn allowed(level: &Level, moves: bool) -> bool {
    level.settings.hopper_sleep
        && !level.wants_hook(EventKind::HopperSearch)
        && !(moves && level.wants_hook(EventKind::InventoryMoveItem))
}

/// What an attempt starts from: whether it may put the hopper to sleep, and the change marks
/// it must leave as they are to do so.
pub(super) struct Mark(Option<(u64, (u64, u64))>);

impl Mark {
    /// Before an attempt.
    pub(super) fn before(level: &Level) -> Mark {
        Mark(allowed(level, false).then(|| marks(level)))
    }

    /// After an attempt that moved nothing: when it changed no block and no block entity
    /// either, the hopper at `pos` sleeps until something it read changes. `moves`: the attempt
    /// came to a move plugins are asked about.
    pub(super) fn moved_nothing(
        self,
        level: &mut Level,
        pos: BlockPos,
        state: BlockState,
        moves: bool,
    ) {
        if let Some(before) = self.0
            && before == marks(level)
            && allowed(level, moves)
        {
            let rest = watch(level, pos, state, moves);
            begin(level, pos, rest);
        }
    }
}

/// The block entity change sequence and the chunks' read key (every block change).
fn marks(level: &Level) -> (u64, (u64, u64)) {
    (
        level.block_entities.change_seq(),
        level.chunks.view().read_key(),
    )
}

/// The hopper at `pos` sleeps from now on.
fn begin(level: &mut Level, pos: BlockPos, rest: Rest) {
    let store = &mut level.block_entities;
    let id = store.rests.add(rest);
    if let Some(BlockEntity::Hopper(h)) = store.get_mut_unchanged(pos) {
        h.sleep.rest = id;
    } else if let Some(id) = id {
        store.rests.release(id);
    }
}

/// A hopper that a signal locks does nothing but count its cooldown down: it sleeps.
pub(super) fn lock(level: &mut Level, pos: BlockPos, state: BlockState) {
    if allowed(level, false) {
        let rest = rest_at(level, state);
        begin(level, pos, rest);
    }
}

/// Whether the hopper at `pos` (with `state`) still sleeps: its attempt would move nothing.
/// A hopper that wakes forgets its sleep.
pub(super) fn asleep(level: &mut Level, pos: BlockPos, state: BlockState) -> bool {
    let Some(BlockEntity::Hopper(h)) = level.block_entity(pos) else {
        return false;
    };
    let Some(id) = h.sleep.rest else {
        return false;
    };
    if let Some(rest) = level.block_entities.rests.get(id)
        && allowed(level, rest.moves)
        && holds(level, rest, pos, state)
    {
        // Seen as it is now: changes before this no longer count.
        let now = (
            level.block_entities.change_seq(),
            level.chunks.change_mark(),
        );
        if let Some(rest) = level.block_entities.rests.get_mut(id) {
            (rest.since, rest.mark) = now;
        }
        return true;
    }
    if let Some(BlockEntity::Hopper(h)) = level.block_entities.get_mut_unchanged(pos) {
        h.sleep.rest = None;
    }
    false
}

/// At the end of a tick of the hopper at `pos`: its rest, if it sleeps, learns of the tick and is
/// left to the pass. `still`: its cooldown stands at 0.
pub(super) fn ticked(level: &mut Level, pos: BlockPos, still: bool) {
    let now = level.game_time();
    let store = &mut level.block_entities;
    let id = match store.get(pos) {
        Some(BlockEntity::Hopper(h)) => h.sleep.rest,
        _ => None,
    };
    store.rests.now = id;
    if let Some(rest) = id.and_then(|id| store.rests.get_mut(id)) {
        rest.ticked = now;
        rest.still = still;
    }
}

/// `tickedGameTime` of the hopper at `pos`.
pub(super) fn ticked_game_time(level: &Level, pos: BlockPos) -> Option<i64> {
    let Some(BlockEntity::Hopper(h)) = level.block_entity(pos) else {
        return None;
    };
    let rest = h
        .sleep
        .rest
        .and_then(|id| level.block_entities.rests.get(id));
    Some(rest.map_or(h.ticked_game_time, |rest| rest.ticked))
}

/// Writes `tickedGameTime` of a sleeping hopper at `pos` into it, for a look at its fields.
pub(crate) fn settle(level: &mut Level, pos: BlockPos) {
    if let Some(ticked) = ticked_game_time(level, pos)
        && let Some(BlockEntity::Hopper(h)) = level.block_entities.get_mut_unchanged(pos)
    {
        h.ticked_game_time = ticked;
    }
}

/// The whole tick of the sleeping hopper at `pos` with the rest `id`, when it is sure to sleep
/// on with its cooldown at 0; `None` when the hopper has to tick itself. Otherwise its state.
#[inline]
pub(crate) fn rests_on(level: &mut Level, id: RestId, pos: BlockPos) -> Option<BlockState> {
    let rest = level.block_entities.rests.get(id)?;
    if !rest.still
        || level.settings.hopper_check_cooldown > 1
        || !allowed(level, rest.moves)
        || !undisturbed(level, rest, pos)
    {
        return None;
    }
    // What reading the blocks would do to the tickets of their chunks.
    let read = rest.watched().iter().map(|w| w.pos(pos));
    level
        .chunks
        .note_reads(std::iter::once(pos).chain(read), false);
    let state = rest.state;
    let now = level.game_time();
    level.block_entities.rests.get_mut(id)?.ticked = now;
    Some(state)
}

/// Whether nothing the attempt read can have changed since the rest began or was last checked.
/// `false` may be a false alarm (another change nearby), `true` never is.
#[inline]
fn undisturbed(level: &Level, rest: &Rest, pos: BlockPos) -> bool {
    let store = &level.block_entities;
    if store.stamps.changed_since(pos, rest.since) {
        return false;
    }
    let (mut min, mut max) = (pos, pos);
    for w in rest.watched() {
        let at = w.pos(pos);
        if store.stamps.changed_since(at, rest.since) {
            return false;
        }
        min = BlockPos::new(min.x.min(at.x), min.y.min(at.y), min.z.min(at.z));
        max = BlockPos::new(max.x.max(at.x), max.y.max(at.y), max.z.max(at.z));
    }
    level.chunks.unchanged_since(rest.mark, min, max) && !finds_entity(level, rest, pos)
}

/// A rest of a hopper in `state` that reads nothing but itself, from now on.
fn rest_at(level: &Level, state: BlockState) -> Rest {
    Rest {
        since: level.block_entities.change_seq(),
        mark: level.chunks.change_mark(),
        ticked: level.game_time(),
        state,
        watched: [Watched {
            at: [0; 3],
            block_entity: false,
            state: BlockState::AIR,
            container: false,
        }; 4],
        len: 0,
        moves: false,
        entities_front: false,
        entities_above: false,
        still: false,
    }
}

/// The rest of the hopper at `pos` after an attempt that read the world as it is now.
fn watch(level: &Level, pos: BlockPos, state: BlockState, moves: bool) -> Rest {
    let facing = state.get(FACING).unwrap_or(Direction::Down);
    let mut rest = Rest {
        moves,
        ..rest_at(level, state)
    };
    for (to, front) in [(facing, true), (Direction::Up, false)] {
        let at = pos.relative(to);
        let container = ContainerRef::at_block(level, at);
        rest.add(level, pos, at);
        if let Some(ContainerRef::Double(a, b)) = container {
            rest.add(level, pos, if a == at { b } else { a });
        }
        if container.is_none() {
            if front {
                rest.entities_front = true;
            } else {
                rest.entities_above = true;
            }
        }
    }
    rest
}

impl Watched {
    /// Where it is, for the hopper at `hopper`.
    #[inline]
    fn pos(&self, hopper: BlockPos) -> BlockPos {
        let [x, y, z] = self.at.map(i32::from);
        BlockPos::new(hopper.x + x, hopper.y + y, hopper.z + z)
    }
}

impl Rest {
    #[inline]
    fn watched(&self) -> &[Watched] {
        self.watched.get(..usize::from(self.len)).unwrap_or(&[])
    }

    /// Watches the block at `pos`, at most two blocks from the hopper.
    fn add(&mut self, level: &Level, hopper: BlockPos, pos: BlockPos) {
        if let Some(w) = self.watched.get_mut(usize::from(self.len)) {
            let near = [pos.x - hopper.x, pos.y - hopper.y, pos.z - hopper.z];
            *w = Watched {
                at: near.map(|d| i8::try_from(d).unwrap_or(0)),
                block_entity: level.block_entity(pos).is_some(),
                state: level.block(pos),
                container: ContainerRef::at(level, pos).is_some(),
            };
            self.len += 1;
        }
    }
}

/// Whether nothing the attempt read changed since the rest began or was last checked.
fn holds(level: &Level, rest: &Rest, pos: BlockPos, state: BlockState) -> bool {
    let store = &level.block_entities;
    if rest.state != state || store.changed(pos).is_none_or(|c| c > rest.since) {
        return false;
    }
    for w in rest.watched() {
        let at = w.pos(pos);
        if level.block(at) != w.state {
            return false;
        }
        match store.changed(at) {
            Some(c) if !w.block_entity || (w.container && c > rest.since) => return false,
            None if w.block_entity => return false,
            _ => {}
        }
    }
    !finds_entity(level, rest, pos)
}

/// Whether an entity the attempt reads is where the hopper looks for them.
#[inline]
fn finds_entity(level: &Level, rest: &Rest, pos: BlockPos) -> bool {
    (rest.entities_above || rest.entities_front)
        && level.entities.store.has_any_of(read_kinds())
        && finds_entity_near(level, rest, pos)
}

fn finds_entity_near(level: &Level, rest: &Rest, pos: BlockPos) -> bool {
    if rest.entities_above {
        let (x, y, z) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
        // The suck box (`Block.column(16, 11, 32)`), which holds the container entity
        // search box of the block above.
        let suck = Aabb::new(x, y + 11.0 / 16.0, z, x + 1.0, y + 2.0, z + 1.0);
        if any_entity(level, &suck, true) {
            return true;
        }
    }
    if rest.entities_front {
        let front = pos.relative(rest.state.get(FACING).unwrap_or(Direction::Down));
        let (x, y, z) = (f64::from(front.x), f64::from(front.y), f64::from(front.z));
        return any_entity(level, &Aabb::new(x, y, z, x + 1.0, y + 1.0, z + 1.0), false);
    }
    false
}

/// The types of the entities an attempt may read: items, and minecarts and boats
/// with slots.
fn read_kinds() -> &'static KindSet {
    static KINDS: OnceLock<KindSet> = OnceLock::new();
    KINDS.get_or_init(|| {
        let kinds: Vec<EntityTypeId> = (0..ENTITY_TYPES.len())
            .filter_map(|i| u16::try_from(i).ok())
            .map(EntityTypeId)
            .filter(|&k| {
                matches!(
                    k,
                    entity_ids::ITEM | entity_ids::CHEST_MINECART | entity_ids::HOPPER_MINECART
                ) || crate::state::vehicle::BoatKind::of(k).is_some_and(|b| b.chest)
            })
            .collect();
        KindSet::of(&kinds)
    })
}

/// Whether the box of an entity the attempt reads intersects `aabb`: a container entity
/// (`EntitySelector.CONTAINER_ENTITY_SELECTOR`), and with `items` an item entity
/// (`getItemsAtAndAbove`). Other entities (a mob walking over the hopper) change nothing the
/// attempt reads.
fn any_entity(level: &Level, aabb: &Aabb, items: bool) -> bool {
    let ents = &level.entities;
    let mut any = false;
    ents.store.for_each_of_kinds_in(aabb, read_kinds(), |id| {
        any = any || ents.container_items(id).is_some() || (items && ents.item(id).is_some());
    });
    any
}

#[cfg(test)]
mod tests;
