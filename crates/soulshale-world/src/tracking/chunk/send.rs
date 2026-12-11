//! Pieces of [`send_changes`](super::send_changes), Vanilla's `ServerEntity.sendChanges`.

use soulshale_base::Vec3;
use soulshale_base::math::java_round;

use super::{Spans, SyncState, TELEPORT_DELAY, Tracked};
use crate::entity::{CoreColumns, EntityFlags, Rotation};
use crate::tracking::{EntityUpdate, PathStep, TrackerOutput};

/// The position sync of an entity with [`EntityFlags::POSITION_SYNC`].
#[inline]
pub(super) fn position_sync(
    entry: &mut Tracked,
    spans: &mut Spans,
    core: &CoreColumns,
    row: usize,
    flags: EntityFlags,
    out: &mut TrackerOutput,
) {
    // `syncPacketPositionCodec(x, y, z)` and `ClientboundEntityPositionSyncPacket.of` to the
    // tracking players, whether or not the update interval sends this tick.
    let pos = core.pos[row];
    let rot = core.rot[row];
    let span = spans.seen(out, &entry.seen_by);
    let update = EntityUpdate::Sync {
        pos,
        velocity: core.velocity[row],
        y_rot: rot.y_rot,
        x_rot: rot.x_rot,
        y_head_rot: rot.y_head_rot,
        on_ground: flags.contains(EntityFlags::ON_GROUND),
        step: None,
    };
    out.push(entry.id, entry.network_id, update, span);
    entry.sync.base = pos;
}

/// Living entities (`stepped`) track their path (`SteppedInterpolationTracker.updateTracking`):
/// counts the tick and returns `stepped`.
#[inline]
pub(super) fn count_step(sync: &mut SyncState, stepped: bool) -> bool {
    if stepped {
        sync.since_step = sync.since_step.saturating_add(1);
    }
    stepped
}

/// `getPositionPath` of a living entity: one step after the ticks since the last update,
/// then `clear`.
#[inline]
pub(super) fn take_step(
    sync: &mut SyncState,
    stepped: bool,
    flags: EntityFlags,
) -> Option<PathStep> {
    if !stepped {
        return None;
    }
    let step = (sync.since_step > 0).then_some(PathStep {
        ticks: sync.since_step,
        start_immediately: flags.contains(EntityFlags::HAS_IMPULSE),
    });
    sync.since_step = 0;
    step
}

/// What [`move_packet`] reads of the entity this tick.
#[derive(Clone, Copy)]
pub(super) struct Now {
    pub(super) pos: Vec3,
    pub(super) rot: Rotation,
    pub(super) on_ground: bool,
    pub(super) y_rot: i8,
    pub(super) x_rot: i8,
    pub(super) rot_changed: bool,
    /// The step of a living entity's path.
    pub(super) step: Option<PathStep>,
}

/// The movement packet of an entity that is neither a passenger nor a minecart with steps,
/// and whether it sends the position and the rotation.
#[inline]
pub(super) fn move_packet(
    sync: &mut SyncState,
    flags: EntityFlags,
    core: &CoreColumns,
    row: usize,
    send_pos: bool,
    now: Now,
) -> (Option<EntityUpdate>, bool, bool) {
    let Now {
        pos,
        rot,
        on_ground,
        y_rot,
        x_rot,
        rot_changed,
        step,
    } = now;
    let mut sent_pos = false;
    let mut sent_rot = false;
    let mut packet = None;
    let encode = |now: f64, base: f64| java_round(now * 4096.0) - java_round(base * 4096.0);
    let dx = encode(pos.x, sync.base.x);
    let dy = encode(pos.y, sync.base.y);
    let dz = encode(pos.z, sync.base.z);
    let short = |d: i64| i16::try_from(d).ok();
    let deltas = short(dx).zip(short(dy)).zip(short(dz));
    match deltas {
        Some(((dx, dy), dz))
            if !flags.contains(EntityFlags::PRECISE_POSITION)
                && sync.teleport_delay <= TELEPORT_DELAY
                && !sync.was_riding
                && sync.was_on_ground == on_ground =>
        {
            if send_pos && rot_changed {
                packet = Some(EntityUpdate::PosRot {
                    dx,
                    dy,
                    dz,
                    y_rot,
                    x_rot,
                    on_ground,
                    step,
                });
                sent_pos = true;
                sent_rot = true;
            } else if send_pos {
                packet = Some(EntityUpdate::Pos {
                    dx,
                    dy,
                    dz,
                    on_ground,
                    step,
                });
                sent_pos = true;
            } else if rot_changed {
                packet = Some(EntityUpdate::Rot {
                    y_rot,
                    x_rot,
                    on_ground,
                });
                sent_rot = true;
            }
        }
        _ => {
            sync.was_on_ground = on_ground;
            sync.teleport_delay = 0;
            packet = Some(EntityUpdate::Sync {
                pos,
                velocity: core.velocity[row],
                y_rot: rot.y_rot,
                x_rot: rot.x_rot,
                y_head_rot: rot.y_head_rot,
                on_ground,
                step,
            });
            sent_pos = true;
            sent_rot = true;
        }
    }
    (packet, sent_pos, sent_rot)
}
