#![allow(
    clippy::cast_possible_truncation,
    reason = "test positions are a few chunks from the origin, far inside `i32`"
)]

use super::*;
use crate::entity::NewEntity;
use crate::tracking::{Fork, inline_fork};
use soulshale_config::{Profile, RuleSet, WorldRules};
use soulshale_data::entity::ids;

/// Runs the jobs of a fork in reverse order, as threads might finish them.
fn reverse_fork(n: usize, job: &(dyn Fn(usize) + Sync)) {
    for i in (0..n).rev() {
        job(i);
    }
}

/// A small deterministic generator (no draws from any Vanilla random).
fn next(seed: &mut u64) -> f64 {
    *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
    f64::from(u32::try_from(*seed >> 40).unwrap_or(0)) / f64::from(1u32 << 24)
}

/// Stream identity (#269): the parallel visibility checks give the same messages in the
/// same order as the serial ones, update after update.
#[test]
fn parallel_checks_match_serial_order() {
    let settings =
        TrackerSettings::new(4, 100, &WorldRules::for_profile(Profile::Vanilla).tracking);
    let mut store = EntityStore::new();
    let mut seed = 7u64;
    let ids: Vec<EntityId> = (0..48u16)
        .map(|n| {
            let pos = Vec3::new(
                next(&mut seed) * 160.0 - 80.0,
                64.0,
                next(&mut seed) * 160.0 - 80.0,
            );
            let new = NewEntity::new(ids::PLAYER, NetworkId(i32::from(n) + 1), u128::from(n), pos);
            store.spawn(new, |_| u32::from(n))
        })
        .collect();
    let mut serial = (ChunkTracker::new(settings.clone()), SeenBy::default());
    let mut parallel = (ChunkTracker::new(settings), SeenBy::default());
    for round in 0..12 {
        for &id in &ids {
            if next(&mut seed) < 0.5 {
                let pos = store.get(id).map_or(Vec3::ZERO, |e| e.pos());
                let step = Vec3::new(
                    next(&mut seed) * 40.0 - 20.0,
                    0.0,
                    next(&mut seed) * 40.0 - 20.0,
                );
                if let Some(mut e) = store.get_mut(id) {
                    e.set_pos(pos + step);
                }
            }
        }
        let viewers: Vec<Viewer> = ids
            .iter()
            .enumerate()
            .filter(|(n, _)| (n + round) % 5 != 0)
            .map(|(_, &entity)| {
                let pos = store.get(entity).map_or(Vec3::ZERO, |e| e.pos());
                let view_center =
                    ChunkPos::new((pos.x.floor() as i32) >> 4, (pos.z.floor() as i32) >> 4);
                Viewer {
                    entity,
                    view_center,
                    view_distance: 4,
                    sent_radius: 2,
                }
            })
            .collect();
        let moved: Vec<EntityId> = ids.iter().copied().skip(round % 3).step_by(3).collect();
        let pending = |player: EntityId, chunk: ChunkPos| {
            (index(player) + chunk.x.unsigned_abs()).is_multiple_of(4)
        };
        let mut outputs = [TrackerOutput::default(), TrackerOutput::default()];
        for ((tracker, seen), (threads, out)) in [&mut serial, &mut parallel]
            .into_iter()
            .zip([1usize, 4].into_iter().zip(outputs.iter_mut()))
        {
            let fork: &Fork<'_> = if threads == 1 {
                &inline_fork
            } else {
                &reverse_fork
            };
            let input = TrackerInput {
                entities: &store,
                viewers: &viewers,
                chunk_pending: &pending,
                moved_viewers: &moved,
                shown: &|_, _| None,
                each_shown: &|_, _, _| true,
                update_scale: 1,
                threads,
                fork,
            };
            tracker.update(&input, seen, out);
            tracker.send_changes(&input, seen, out);
        }
        let [a, b] = &outputs;
        assert!(!a.messages.is_empty(), "round {round} sends nothing");
        assert_eq!(format!("{a:?}"), format!("{b:?}"), "round {round}");
        let resolved = |out: &TrackerOutput, seen: &SeenBy| {
            out.messages()
                .iter()
                .map(|m| out.viewers_of(m, seen).to_vec())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            resolved(a, &serial.1),
            resolved(b, &parallel.1),
            "round {round}"
        );
    }
}

/// `EntityFlags::POSITION_SYNC` sends the absolute position to the viewers on a tick the
/// update interval skips, and later moves are relative to it.
#[test]
fn position_sync_flag_sends_absolute_position() {
    let settings =
        TrackerSettings::new(4, 100, &WorldRules::for_profile(Profile::Vanilla).tracking);
    let mut store = EntityStore::new();
    let viewer = NewEntity::new(ids::PLAYER, NetworkId(1), 1, Vec3::new(0.0, 64.0, 0.0));
    let viewer = store.spawn(viewer, |_| 1);
    let ghast = NewEntity::new(ids::HAPPY_GHAST, NetworkId(2), 2, Vec3::new(3.0, 70.0, 3.0));
    let ghast = store.spawn(ghast, |_| 2);
    let mut tracker = ChunkTracker::new(settings);
    let mut seen = SeenBy::default();
    let viewers = [Viewer {
        entity: viewer,
        view_center: ChunkPos::new(0, 0),
        view_distance: 4,
        sent_radius: 4,
    }];
    let pending = |_: EntityId, _: ChunkPos| false;
    let mut run = |store: &EntityStore| {
        let mut out = TrackerOutput::default();
        let input = TrackerInput {
            entities: store,
            viewers: &viewers,
            chunk_pending: &pending,
            moved_viewers: &[],
            shown: &|_, _| None,
            each_shown: &|_, _, _| true,
            update_scale: 1,
            threads: 1,
            fork: &inline_fork,
        };
        tracker.update(&input, &mut seen, &mut out);
        tracker.send_changes(&input, &seen, &mut out);
        out.messages()
            .iter()
            .filter(|m| m.entity == ghast)
            .map(|m| m.update)
            .collect::<Vec<_>>()
    };
    assert!(matches!(run(&store)[..], [EntityUpdate::Spawn { .. }, ..]));
    run(&store);
    let moved = Vec3::new(3.0, 70.5, 3.0);
    if let Some(mut e) = store.get_mut(ghast) {
        e.set_pos(moved);
        e.set_flags(EntityFlags::POSITION_SYNC, true);
    }
    let sent = run(&store);
    assert!(
        sent.iter()
            .any(|u| matches!(u, EntityUpdate::Sync { pos, .. } if *pos == moved)),
        "{sent:?}"
    );
    store.clear_sync_flags();
    let sent = run(&store);
    assert!(
        !sent.iter().any(|u| matches!(u, EntityUpdate::Sync { .. })),
        "{sent:?}"
    );
}

/// Movement goes to the tracker's own viewer list of the entity instead of a copy per
/// update: a crowd's lists, one entry per viewer and entity, are not copied every tick.
#[test]
fn movement_shares_the_trackers_viewer_list() {
    fn step(
        (tracker, seen): (&mut ChunkTracker, &mut SeenBy),
        store: &EntityStore,
        viewers: &[Viewer],
    ) -> TrackerOutput {
        let mut out = TrackerOutput::default();
        let input = TrackerInput {
            entities: store,
            viewers,
            chunk_pending: &|_, _| false,
            moved_viewers: &[],
            shown: &|_, _| None,
            each_shown: &|_, _, _| true,
            update_scale: 1,
            threads: 1,
            fork: &inline_fork,
        };
        tracker.update(&input, seen, &mut out);
        tracker.send_changes(&input, seen, &mut out);
        out
    }
    let settings =
        TrackerSettings::new(4, 100, &WorldRules::for_profile(Profile::Balanced).tracking);
    let mut store = EntityStore::new();
    let players: Vec<EntityId> = (0..3u16)
        .map(|n| {
            let pos = Vec3::new(f64::from(n) * 2.0, 64.0, 0.0);
            let new = NewEntity::new(ids::PLAYER, NetworkId(i32::from(n) + 1), u128::from(n), pos);
            store.spawn(new, |_| u32::from(n))
        })
        .collect();
    let viewers: Vec<Viewer> = players
        .iter()
        .map(|&entity| Viewer {
            entity,
            view_center: ChunkPos::new(0, 0),
            view_distance: 4,
            sent_radius: 4,
        })
        .collect();
    let mut tracker = ChunkTracker::new(settings);
    let mut seen = SeenBy::default();
    step((&mut tracker, &mut seen), &store, &viewers);
    let mover = players[0];
    if let Some(mut e) = store.get_mut(mover) {
        e.set_pos(Vec3::new(0.5, 64.0, 0.5));
    }
    // The update interval of players sends every other tick.
    let outs = [0; 2].map(|_| step((&mut tracker, &mut seen), &store, &viewers));
    let (out, movement) = outs
        .iter()
        .find_map(|out| {
            let m = out
                .messages()
                .iter()
                .find(|m| m.entity == mover && matches!(m.update, EntityUpdate::Pos { .. }))?;
            Some((out, m))
        })
        .expect("the move");
    let viewers = out.viewers_of(movement, &seen);
    assert_eq!(viewers.len(), 2);
    assert!(std::ptr::eq(viewers, seen.get(mover)));
    assert!(out.viewers.is_empty(), "copied {:?}", out.viewers);
}

/// Synched data of an entity no one sees counts as sent (`packDirty` runs without viewers
/// too): the first update and a later change note it instead of dropping it, and a viewer
/// gets the change as data.
#[test]
fn data_without_viewers_is_noted_as_sent() {
    let settings =
        TrackerSettings::new(4, 100, &WorldRules::for_profile(Profile::Vanilla).tracking);
    let mut store = EntityStore::new();
    let viewer = NewEntity::new(ids::PLAYER, NetworkId(1), 1, Vec3::new(0.0, 64.0, 0.0));
    let viewer = store.spawn(viewer, |_| 1);
    let near = NewEntity::new(ids::BAT, NetworkId(2), 2, Vec3::new(3.0, 40.0, 3.0));
    let near = store.spawn(near, |_| 2);
    let far = NewEntity::new(ids::BAT, NetworkId(3), 3, Vec3::new(900.0, 40.0, 900.0));
    let far = store.spawn(far, |_| 3);
    let mut tracker = ChunkTracker::new(settings);
    let mut seen = SeenBy::default();
    let viewers = [Viewer {
        entity: viewer,
        view_center: ChunkPos::new(0, 0),
        view_distance: 4,
        sent_radius: 4,
    }];
    let pending = |_: EntityId, _: ChunkPos| false;
    let mut run = |store: &EntityStore| {
        let mut out = TrackerOutput::default();
        let input = TrackerInput {
            entities: store,
            viewers: &viewers,
            chunk_pending: &pending,
            moved_viewers: &[],
            shown: &|_, _| None,
            each_shown: &|_, _, _| true,
            update_scale: 1,
            threads: 1,
            fork: &inline_fork,
        };
        tracker.update(&input, &mut seen, &mut out);
        tracker.send_changes(&input, &seen, &mut out);
        let data = |id| {
            out.messages()
                .iter()
                .any(|m| m.entity == id && matches!(m.update, EntityUpdate::Data))
        };
        let (near_data, far_data) = (data(near), data(far));
        (near_data, far_data, out.data_packed().to_vec())
    };
    assert_eq!(run(&store), (true, false, vec![far]));
    store.clear_sync_flags();
    assert_eq!(run(&store), (false, false, vec![]));
    for id in [near, far] {
        if let Some(mut e) = store.get_mut(id) {
            e.mark_data_dirty();
        }
    }
    assert_eq!(run(&store), (true, false, vec![far]));
}

/// The checks of a crowd by groups of chunks give the messages of the checks of each pair, in
/// their order, with spectators, hidden players, chunks not sent yet and views that lag.
#[test]
fn checks_by_groups_match_the_checks_of_each_pair() {
    let settings =
        TrackerSettings::new(4, 100, &WorldRules::for_profile(Profile::Vanilla).tracking);
    let mut store = EntityStore::new();
    let mut seed = 23u64;
    let place = |seed: &mut u64| {
        let (x, z) = (next(seed) * 176.0 - 88.0, next(seed) * 176.0 - 88.0);
        Vec3::new(x, 64.0, z)
    };
    let ids: Vec<EntityId> = (0..260u16)
        .map(|n| {
            let kind = match n {
                0..180 => ids::PLAYER,
                180..230 => ids::ZOMBIE,
                _ => ids::ITEM,
            };
            let pos = place(&mut seed);
            let new = NewEntity::new(kind, NetworkId(i32::from(n) + 1), u128::from(n), pos);
            store.spawn(new, |_| u32::from(n))
        })
        .collect();
    let mut grouped = (ChunkTracker::new(settings.clone()), SeenBy::default());
    grouped.0.group_from = 1;
    let mut single = (ChunkTracker::new(settings), SeenBy::default());
    single.0.group_from = usize::MAX;
    let mut sight = Sight::default();
    for round in 0..60u16 {
        if round > 20 {
            sight.change(&mut store, &ids[..180], 260, round);
        }
        // Every other round only small steps: nearly every group stays as it was.
        for (n, &id) in ids.iter().enumerate() {
            let Some(mut e) = store.get_mut(id) else {
                continue;
            };
            let pos = e.as_ref().pos();
            if round % 2 == 0 {
                let mut step = || next(&mut seed) * 0.2 - 0.1;
                e.set_pos(pos + Vec3::new(step(), 0.0, step()));
            } else if next(&mut seed) < 0.3 {
                e.set_pos(place(&mut seed));
            }
            if round > 20 && n < 180 {
                let odd = next(&mut seed);
                e.set_flags(EntityFlags::SPECTATOR, odd < 0.02);
                e.set_flags(EntityFlags::HIDDEN_BY_DEFAULT, (0.02..0.04).contains(&odd));
            }
        }
        let viewers: Vec<Viewer> = (0u16..)
            .zip(&ids[..180])
            .filter(|(n, _)| (n + round / 8) % 9 != 0)
            .map(|(n, &entity)| {
                let pos = store.get(entity).map_or(Vec3::ZERO, |e| e.pos());
                let lag = i32::from(n % 7 == 0);
                let view_center = ChunkPos::new(
                    ((pos.x.floor() as i32) >> 4) + lag,
                    (pos.z.floor() as i32) >> 4,
                );
                Viewer {
                    entity,
                    view_center,
                    view_distance: 4 - i32::from(n % 11 == 0),
                    sent_radius: if n % 5 == 0 { 2 } else { 5 },
                }
            })
            .collect();
        let moved: Vec<EntityId> = ids[..180].iter().copied().skip(1).step_by(2).collect();
        let pending = |player: EntityId, chunk: ChunkPos| {
            (index(player) + chunk.x.unsigned_abs()).is_multiple_of(4)
        };
        let mut texts = Vec::new();
        for (tracker, seen) in [&mut grouped, &mut single] {
            let input = TrackerInput {
                entities: &store,
                viewers: &viewers,
                chunk_pending: &pending,
                moved_viewers: &moved,
                shown: &|player, uuid| sight.shown(player, uuid),
                each_shown: &|player, most, each| sight.each(player, most, each),
                update_scale: 1,
                threads: 1,
                fork: &inline_fork,
            };
            let mut out = TrackerOutput::default();
            tracker.update(&input, seen, &mut out);
            let grouped = tracker.groups(&input).is_some();
            assert_eq!(grouped, tracker.group_from == 1, "round {round}");
            tracker.send_changes(&input, seen, &mut out);
            let lists: Vec<_> = out
                .messages()
                .iter()
                .map(|m| out.viewers_of(m, seen).to_vec())
                .collect();
            texts.push(format!("{out:?} {lists:?}"));
        }
        assert!(texts[0] == texts[1], "round {round} differs");
        store.clear_changes();
    }
}

/// Chunks with many entities passed over as a whole give the messages of the checks of each
/// pair, in their order: while displays rest, move, get hidden, leave and come back, and while
/// players walk, teleport, leave, change their view and wait for chunks.
#[test]
fn dense_chunks_match_the_checks_of_each_pair() {
    let settings =
        TrackerSettings::new(4, 100, &WorldRules::for_profile(Profile::Balanced).tracking);
    let mut store = EntityStore::new();
    let mut seed = 31u64;
    let place = |seed: &mut u64| {
        let (x, z) = (next(seed) * 176.0 - 88.0, next(seed) * 176.0 - 88.0);
        Vec3::new(x, 64.0, z)
    };
    let mut network = 0u16;
    let mut spawn = |store: &mut EntityStore, pos| {
        let kind = match network {
            0..12 => ids::PLAYER,
            n if n % 9 == 0 => ids::COW,
            n if n % 9 == 1 => ids::ITEM_FRAME,
            _ => ids::BLOCK_DISPLAY,
        };
        network += 1;
        let n = network;
        let new = NewEntity::new(kind, NetworkId(i32::from(n)), u128::from(n), pos);
        store.spawn(new, |_| u32::from(n))
    };
    let mut ids: Vec<EntityId> = (0..1500)
        .map(|_| spawn(&mut store, place(&mut seed)))
        .collect();
    let mut dense = (ChunkTracker::new(settings.clone()), SeenBy::default());
    (dense.0.dense.from, dense.0.dense.viewers_from) = (1, 1);
    let mut single = (ChunkTracker::new(settings), SeenBy::default());
    single.0.dense.viewers_from = usize::MAX;
    let (mut passed, mut passed_told, mut sent) = (0, 0, 0);
    let mut sight = Sight::default();
    for round in 0..140u16 {
        if round > 30 {
            sight.change(&mut store, &ids[..12], 1500, round);
        }
        // Two displays with the UUID of another one for a while.
        for n in [20, 21] {
            let uuid = match round {
                100 => 900,
                110 => 5000 + n as u128,
                _ => break,
            };
            store.set_uuid(ids[n], uuid);
        }
        for (n, &id) in ids.iter().enumerate() {
            let odd = next(&mut seed);
            let Some(mut e) = store.get_mut(id) else {
                continue;
            };
            let pos = e.as_ref().pos();
            if n < 12 {
                let mut step = || next(&mut seed) * 0.6 - 0.3;
                e.set_pos(pos + Vec3::new(step(), 0.0, step()));
                if odd < 0.05 {
                    e.set_pos(place(&mut seed));
                }
            } else if round % 4 == 3 && odd < 0.02 {
                let near = Vec3::new(pos.x + 1.5, pos.y, pos.z);
                e.set_pos(if odd < 0.01 { near } else { place(&mut seed) });
            } else if round > 50 && odd > 0.995 {
                let hidden = e.as_ref().flags().contains(EntityFlags::HIDDEN_BY_DEFAULT);
                e.set_flags(EntityFlags::HIDDEN_BY_DEFAULT, !hidden);
            }
        }
        if round % 6 == 5 {
            for _ in 0..8 {
                let at = 12 + jump(next(&mut seed), ids.len() - 12);
                store.despawn(ids.swap_remove(at));
                ids.push(spawn(&mut store, place(&mut seed)));
            }
        }
        let viewers: Vec<Viewer> = (0u16..)
            .zip(&ids[..12])
            .filter(|(n, _)| (n + round / 8) % 9 != 0)
            .map(|(n, &entity)| {
                let pos = store.get(entity).map_or(Vec3::ZERO, |e| e.pos());
                let view_center =
                    ChunkPos::new((pos.x.floor() as i32) >> 4, (pos.z.floor() as i32) >> 4);
                Viewer {
                    entity,
                    view_center,
                    view_distance: if (round / 10 + n) % 3 == 0 { 2 } else { 4 },
                    sent_radius: if (round / 5 + n) % 4 == 0 { 1 } else { 6 },
                }
            })
            .collect();
        let pending = |player: EntityId, chunk: ChunkPos| {
            (index(player) + chunk.x.unsigned_abs() + u32::from(round / 3)).is_multiple_of(4)
        };
        let mut texts = Vec::new();
        for (tracker, seen) in [&mut dense, &mut single] {
            let input = TrackerInput {
                entities: &store,
                viewers: &viewers,
                chunk_pending: &pending,
                moved_viewers: &ids[..12],
                shown: &|player, uuid| sight.shown(player, uuid),
                each_shown: &|player, most, each| sight.each(player, most, each),
                update_scale: 1,
                threads: 1,
                fork: &inline_fork,
            };
            let mut out = TrackerOutput::default();
            tracker.update(&input, seen, &mut out);
            for state in tracker.viewers.iter().flatten() {
                let (mut told, mut left) = (ToldSets::default(), Vec::new());
                let (dense, by_chunk) = (&tracker.dense, &tracker.by_chunk);
                let square = (state.square.unwrap(), tracker.radius);
                let (tracked, told) = (&tracker.tracked, &mut told);
                dense::candidates(
                    &input,
                    tracked,
                    by_chunk,
                    (dense.viewers_from == 1).then_some(dense),
                    state,
                    square,
                    told,
                    &mut left,
                );
                let skipped = tracker.entity_map.len() - left.len();
                if state.filtered {
                    passed_told += skipped;
                } else {
                    passed += skipped;
                }
            }
            sent += out.messages().len();
            tracker.send_changes(&input, seen, &mut out);
            let lists: Vec<_> = out
                .messages()
                .iter()
                .map(|m| out.viewers_of(m, seen).to_vec())
                .collect();
            texts.push(format!("{out:?} {lists:?}"));
        }
        assert!(texts[0] == texts[1], "round {round} differs");
        store.clear_changes();
    }
    assert!(
        passed > 100_000 && passed_told > 100_000 && sent > 10_000,
        "{passed} {passed_told} {sent}"
    );
}

/// What plugins told the players, by player and UUID.
#[derive(Default)]
struct Sight(std::collections::BTreeMap<(EntityId, u128), bool>);

impl Sight {
    /// Some of the players are told about some of the `uuids`: nothing, a few, many, or about
    /// nearly all; in some rounds a plugin goes and takes back everything.
    fn change(&mut self, store: &mut EntityStore, players: &[EntityId], uuids: u128, round: u16) {
        let mut seed = u64::from(round) + 5;
        if round % 20 == 19 {
            self.0.clear();
        }
        for (n, &player) in players.iter().enumerate() {
            let changes = match n % 6 {
                0 => 0,
                1 | 2 => 1,
                3 => 3,
                4 => 20,
                _ => 300,
            };
            for _ in 0..changes {
                let uuid = u128::from((next(&mut seed) * 1e6) as u32) % uuids + 1;
                if next(&mut seed) < 0.3 {
                    self.0.remove(&(player, uuid));
                } else {
                    self.0.insert((player, uuid), next(&mut seed) < 0.5);
                }
            }
            if let Some(mut e) = store.get_mut(player) {
                let told = self.of(player).next().is_some();
                e.set_flags(EntityFlags::VIEW_FILTERED, told);
            }
        }
    }

    fn of(&self, player: EntityId) -> impl Iterator<Item = (u128, bool)> + '_ {
        let all = self.0.range((player, 0)..=(player, u128::MAX));
        all.map(|(&(_, uuid), &seen)| (uuid, seen))
    }

    fn shown(&self, player: EntityId, uuid: u128) -> Option<bool> {
        self.0.get(&(player, uuid)).copied()
    }

    fn each(&self, player: EntityId, most: usize, each: &mut dyn FnMut(u128, bool)) -> bool {
        let few = self.of(player).count() <= most;
        self.of(player)
            .filter(|_| few)
            .for_each(|(uuid, seen)| each(uuid, seen));
        few
    }
}

/// An index below `len` from a number in `0..1`.
#[allow(clippy::cast_sign_loss, reason = "the number is not negative")]
fn jump(at: f64, len: usize) -> usize {
    ((at * 1e6) as usize) % len
}
