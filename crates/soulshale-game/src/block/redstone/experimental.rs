//! Redstone wire in worlds with the `redstone_experiments` experiment
//! (`ExperimentalRedstoneWireEvaluator`).
//!
//! A change computes the powers of the whole affected network first: wires that may lose their
//! power go down, then the ones with a source left spread theirs. Then every wire whose power
//! changed is set, and only then the blocks the wires point to get their updates, in the order
//! the change travelled and along each wire's [`Orientation`]. Updates that come from wire
//! itself are ignored.
//!
//! The behaviour replaces the default wire's in the levels that have the experiment
//! ([`Level::set_redstone_experiments`]), so other levels never ask for it.

use std::collections::VecDeque;

use soulshale_base::hash::FxHashMap;
use soulshale_base::{BlockPos, Direction};
use soulshale_block::StateExt;
use soulshale_data::block::{BlockId, BlockState, ids};

use super::wire;
use crate::block::{Behaviours, drops};
use crate::signal::{DIRECTIONS, wire_power, with_power};
use crate::state::level::Level;
use crate::state::level::orientation::Orientation;
use crate::update;

/// Replaces the placement, removal and neighbour behaviour of redstone wire with this one.
pub(crate) fn install(behaviours: &mut Behaviours) {
    let mut b = *behaviours.get(ids::REDSTONE_WIRE);
    b.on_place = Some(on_place);
    b.affect_neighbors_after_removal = Some(affect_neighbors_after_removal);
    b.neighbor_changed = Some(neighbor_changed);
    behaviours.set(ids::REDSTONE_WIRE, b);
}

/// `onPlace`.
fn on_place(level: &mut Level, state: BlockState, pos: BlockPos, old: BlockState, _: bool) {
    if old.block() == state.block() {
        return;
    }
    update_power_strength(level, pos, None, true);
    for direction in wire::VERTICAL {
        level.update_neighbors_at(pos.relative(direction), ids::REDSTONE_WIRE);
    }
    wire::update_neighbors_of_neighboring_wires(level, pos);
}

/// `affectNeighborsAfterRemoval`.
fn affect_neighbors_after_removal(level: &mut Level, _: BlockState, pos: BlockPos, moved: bool) {
    if moved {
        return;
    }
    for direction in DIRECTIONS {
        level.update_neighbors_at(pos.relative(direction), ids::REDSTONE_WIRE);
    }
    update_power_strength(level, pos, None, false);
    wire::update_neighbors_of_neighboring_wires(level, pos);
}

/// `neighborChanged`.
fn neighbor_changed(level: &mut Level, state: BlockState, pos: BlockPos, source: BlockId, _: bool) {
    if source == ids::REDSTONE_WIRE {
        return;
    }
    if level.can_survive(state, pos) {
        let orientation = level.update_orientation();
        update_power_strength(level, pos, orientation, false);
    } else {
        drops::drop_resources(level, pos, state, None);
        level.remove_block(pos, false);
    }
}

/// `updatePowerStrength`. `placed`: the wire at `pos` was just placed, so the change of its own
/// power updates the shapes of the wires around it too.
fn update_power_strength(
    level: &mut Level,
    pos: BlockPos,
    orientation: Option<Orientation>,
    placed: bool,
) {
    // `getInitialOrientation`.
    let orientation = match orientation {
        Some(orientation) => orientation,
        None => level.random_orientation(),
    }
    .with_up(Direction::Up)
    .with_left_bias();
    let mut network = Network::default();
    network.calculate(level, pos, orientation);
    let mut first = true;
    network.wires.retain(|wire| {
        let first = std::mem::take(&mut first);
        let state = level.block(wire.pos);
        if !state.is(ids::REDSTONE_WIRE) || wire_power(state) == wire.power {
            return false;
        }
        let old = wire_power(state);
        let new = super::super::hook_events::redstone(level, wire.pos, state, old, wire.power);
        if new == old {
            return false;
        }
        let flags = if placed && first {
            update::CLIENTS
        } else {
            update::CLIENTS | update::SKIP_SHAPE_UPDATE_ON_WIRE
        };
        level.set_block(wire.pos, with_power(state, new), flags);
        true
    });
    for wire in &network.wires {
        update_connected(level, wire.pos, wire.orientation);
    }
}

/// `causeNeighborUpdates` of one wire: the blocks it points to, and around those that conduct
/// all but the wire's side.
fn update_connected(level: &mut Level, pos: BlockPos, orientation: Orientation) {
    let state = level.block(pos);
    for direction in orientation.directions() {
        let connected = match direction {
            Direction::Up => false,
            Direction::Down => true,
            // Updates of an earlier wire may have replaced this one.
            _ => state.is(ids::REDSTONE_WIRE) && wire::is_connected(state, direction),
        };
        if !connected {
            continue;
        }
        let neighbour = pos.relative(direction);
        let neighbour_state = level.block(neighbour);
        let ahead = orientation.with_front_preserve_up(direction);
        level.neighbor_changed_state_oriented(
            neighbour_state,
            neighbour,
            ids::REDSTONE_WIRE,
            ahead,
        );
        if Level::is_redstone_conductor(neighbour_state) {
            for around in ahead.directions() {
                if around != direction.opposite() {
                    level.neighbor_changed_oriented(
                        neighbour.relative(around),
                        ids::REDSTONE_WIRE,
                        Some(ahead.with_front_preserve_up(around)),
                    );
                }
            }
        }
    }
}

/// One wire the change reached.
struct Wire {
    pos: BlockPos,
    power: i32,
    /// The orientation the change reached it with first.
    orientation: Orientation,
    /// It waits in [`Network::turn_off`].
    turns_off: bool,
    /// It waits in [`Network::turn_on`].
    turns_on: bool,
}

/// The wires a change reaches, while their powers are computed.
#[derive(Default)]
struct Network {
    /// `updatedWires`, in the order the change reached them.
    wires: Vec<Wire>,
    /// The index in [`Self::wires`] by position.
    index: FxHashMap<BlockPos, usize>,
    /// `wiresToTurnOff`, as indices in [`Self::wires`].
    turn_off: VecDeque<usize>,
    /// `wiresToTurnOn`, as indices in [`Self::wires`].
    turn_on: VecDeque<usize>,
}

impl Network {
    /// `calculateCurrentChanges`.
    fn calculate(&mut self, level: &mut Level, pos: BlockPos, orientation: Orientation) {
        let state = level.block(pos);
        if state.is(ids::REDSTONE_WIRE) {
            let first = self.reach(pos, wire_power(state), orientation);
            self.wires[first].turns_off = true;
            self.turn_off.push_back(first);
        } else {
            self.propagate(level, pos, 0, orientation, true);
        }
        while let Some(i) = self.turn_off.pop_front() {
            self.wires[i].turns_off = false;
            let Wire {
                pos,
                power: old,
                orientation,
                ..
            } = self.wires[i];
            let block = level.wire_block_signal(pos);
            let new = block.max(self.incoming(level, pos));
            let power = if new < old {
                if block > 0 && !self.wires[i].turns_on {
                    self.wires[i].turns_on = true;
                    self.turn_on.push_back(i);
                }
                0
            } else {
                new
            };
            self.wires[i].power = power;
            self.propagate(level, pos, power, orientation, old > new);
        }
        while let Some(i) = self.turn_on.pop_front() {
            self.wires[i].turns_on = false;
            let Wire {
                pos,
                power: old,
                orientation,
                ..
            } = self.wires[i];
            // Never below `old`: nothing goes down any more.
            let new = level
                .wire_block_signal(pos)
                .max(self.incoming(level, pos))
                .max(old);
            self.wires[i].power = new;
            self.propagate(level, pos, new, orientation, false);
        }
    }

    /// `getIncomingWireSignal` with the powers computed so far.
    fn incoming(&self, level: &Level, pos: BlockPos) -> i32 {
        wire::incoming_wire_signal(level, pos, |p, state| self.power(p, state))
    }

    /// `getWireSignal`: the power computed so far, else the one in the world.
    fn power(&self, pos: BlockPos, state: BlockState) -> i32 {
        if !state.is(ids::REDSTONE_WIRE) {
            return 0;
        }
        match self.index.get(&pos) {
            Some(&i) => self.wires[i].power,
            None => wire_power(state),
        }
    }

    /// `setPower` of a wire the change reaches: its orientation stays that of the first time.
    fn reach(&mut self, pos: BlockPos, power: i32, orientation: Orientation) -> usize {
        let next = self.wires.len();
        let i = *self.index.entry(pos).or_insert(next);
        if i == next {
            self.wires.push(Wire {
                pos,
                power,
                orientation,
                turns_off: false,
                turns_on: false,
            });
        }
        self.wires[i].power = power;
        i
    }

    /// `propagateChangeToNeighbors`.
    fn propagate(
        &mut self,
        level: &Level,
        pos: BlockPos,
        power: i32,
        orientation: Orientation,
        turning_off: bool,
    ) {
        let [back, front, side, other, below, above] = orientation.directions();
        let horizontal = [back, front, side, other];
        for direction in horizontal {
            let ahead = orientation.with_front(direction);
            self.enqueue(level, pos.relative(direction), power, ahead, turning_off);
        }
        for vertical in [below, above] {
            let beside = pos.relative(vertical);
            let covered = Level::is_redstone_conductor(level.block(beside));
            for direction in horizontal {
                let open = match vertical {
                    Direction::Up => !covered,
                    _ => !Level::is_redstone_conductor(level.block(pos.relative(direction))),
                };
                if open {
                    let ahead = orientation.with_front(direction);
                    self.enqueue(level, beside.relative(direction), power, ahead, turning_off);
                }
            }
        }
    }

    /// `enqueueNeighborWire`.
    fn enqueue(
        &mut self,
        level: &Level,
        pos: BlockPos,
        from: i32,
        orientation: Orientation,
        turning_off: bool,
    ) {
        let state = level.block(pos);
        if !state.is(ids::REDSTONE_WIRE) {
            return;
        }
        let power = self.power(pos, state);
        if power < from - 1 {
            let i = self.reach(pos, power, orientation);
            if !std::mem::replace(&mut self.wires[i].turns_on, true) {
                self.turn_on.push_back(i);
            }
        }
        if turning_off && power > from {
            let i = self.reach(pos, power, orientation);
            if !std::mem::replace(&mut self.wires[i].turns_off, true) {
                self.turn_off.push_back(i);
            }
        }
    }
}
