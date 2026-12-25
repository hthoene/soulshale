//! Entities plugins hold whose chunk is no longer loaded.

use soulshale_base::{BlockPos, ChunkPos};

use super::Level;
use super::tests::{flat_level, tick};

/// What a plugin removes stays removed when the entity's chunk is no longer loaded: until the
/// chunk leaves memory it goes out of the stored entities, once, with its passengers and
/// contents left behind; nothing else in the chunk changes, and an entity loaded again is
/// the same one for the plugins while the chunk was in memory (#2608).
#[test]
fn a_plugin_removes_an_entity_whose_chunk_is_not_loaded() {
    use crate::hooks::GameHooks;
    struct Watch;
    impl GameHooks for Watch {
        fn watches_removal(&self, uuid: u128) -> bool {
            uuid != uuid_of(6)
        }
    }
    fn uuid_of(n: u128) -> u128 {
        n << 96 | n << 64 | n << 32 | n
    }
    fn uuids(level: &Level, chunk: ChunkPos) -> Vec<u128> {
        let read = |record: &std::sync::Arc<[u8]>| {
            let mut budget = soulshale_nbt::Budget::record(record.len());
            match soulshale_nbt::read::read_network(&mut &record[..], &mut budget) {
                Ok(Some(soulshale_nbt::Tag::Compound(nbt))) => nbt.get_uuid("UUID").expect("UUID"),
                other => panic!("not an entity: {other:?}"),
            }
        };
        let mut all: Vec<u128> = level
            .chunks
            .stored_entities(chunk)
            .iter()
            .map(read)
            .collect();
        all.sort_unstable();
        all
    }

    let mut level = flat_level();
    level.set_hooks(std::sync::Arc::new(Watch));
    let far = ChunkPos::new(40, 0);
    let stand = |n: u128, more: &str| {
        format!(
            "{{id:\"minecraft:armor_stand\",Pos:[640.5d,-60.0d,4.5d],UUID:[I;{n},{n},{n},{n}]{more}}}"
        )
    };
    let cart = "{id:\"minecraft:chest_minecart\",Pos:[641.5d,-60.0d,4.5d],UUID:[I;5,5,5,5],\
                Items:[{Slot:3b,id:\"minecraft:diamond\",count:7}]}";
    let rider = stand(4, "");
    let vehicle = stand(3, &format!(",Passengers:[{rider}]"));
    for nbt in [&stand(1, ""), &stand(2, ""), &vehicle, cart, &stand(6, "")] {
        assert!(level.load_entity(soulshale_nbt::snbt::parse_compound(nbt).expect("snbt")));
    }
    assert!(!level.remove_unloaded(uuid_of(1)), "it is loaded");
    level.unload_hidden();
    assert_eq!(level.entities.store.ids().count(), 0);
    assert_eq!(uuids(&level, far), [1, 2, 3, 5, 6].map(uuid_of));

    assert_eq!(level.unloaded_in(uuid_of(1)), Some(far));
    assert!(level.remove_unloaded(uuid_of(1)));
    assert!(!level.remove_unloaded(uuid_of(1)), "it goes once");
    assert!(!level.remove_unloaded(uuid_of(6)), "no plugin watched it");
    assert!(level.remove_unloaded(uuid_of(3)));
    assert_eq!(uuids(&level, far), [2, 4, 5, 6].map(uuid_of));

    // A save between the unload and the removal has the entity, the next one not.
    level.save(false);
    assert!(level.remove_unloaded(uuid_of(5)));
    level.save(false);
    let left = uuids(&level, far);
    assert_eq!(
        left.len(),
        4,
        "the stands and one stack of diamonds: {left:x?}"
    );
    assert!(!left.contains(&uuid_of(5)));

    // Loaded again, they are the same entities for the plugins that held them.
    let ticket = level.chunks.player_ticket_level();
    level.chunks.add_ticket(far, ticket);
    let simulation = level.chunks.player_simulation_level();
    level.chunks.add_simulation_ticket(far, simulation);
    for _ in 0..8 {
        tick(&mut level);
    }
    assert!(level.chunks.entities_loaded(far));
    assert!(level.entities.store.by_uuid(uuid_of(1)).is_none());
    assert!(level.entities.store.by_uuid(uuid_of(2)).is_some());
    assert_eq!(level.entities.store.ids().count(), 4);
    assert_eq!(level.unloaded_in(uuid_of(2)), None);
    assert!(!level.remove_unloaded(uuid_of(2)));
    assert!(level.is_back(uuid_of(2)));
    assert!(!level.is_back(uuid_of(1)));
    let old = level.entities.store.by_uuid(uuid_of(2)).expect("it");
    level.entities.despawn(old);
    let another = soulshale_nbt::snbt::parse_compound(&stand(2, "")).expect("snbt");
    assert!(level.load_entity(another));
    assert!(!level.is_back(uuid_of(2)), "another one with its UUID");
}

/// The chunk of an entity a plugin made and holds stays in memory longer than others, but its
/// unload and load are told as without it (#2608).
#[test]
fn a_held_chunk_not_loaded_tells_its_unload_and_load() {
    use crate::hooks::{Event, EventKind, GameHooks, LentLevel};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Told(Mutex<Vec<EventKind>>);
    impl GameHooks for Told {
        fn wants(&self, kind: EventKind) -> bool {
            matches!(kind, EventKind::ChunkLoad | EventKind::ChunkUnload)
        }
        fn watches_removal(&self, _: u128) -> bool {
            true
        }
        fn event_level(&self, _: &mut LentLevel<'_>, event: &mut Event) {
            if event.pos == BlockPos::new(40, 0, 0) {
                self.0.lock().expect("told").push(event.kind);
            }
        }
    }

    let mut level = flat_level();
    let told = std::sync::Arc::new(Told::default());
    let far = ChunkPos::new(40, 0);
    level.set_hooks(told.clone());
    let visit = |level: &mut Level| {
        let ticket = level.chunks.add_ticket(far, 31);
        for _ in 0..8 {
            tick(level);
        }
        level.chunks.remove_ticket(ticket);
    };
    let ticket = level.chunks.add_ticket(far, 31);
    for _ in 0..8 {
        tick(&mut level);
    }
    let stand = "{id:\"minecraft:armor_stand\",Pos:[640.5d,-60.0d,4.5d],UUID:[I;1,1,1,1]}";
    assert!(level.load_entity(soulshale_nbt::snbt::parse_compound(stand).expect("snbt")));
    let uuid = 1 << 96 | 1 << 64 | 1 << 32 | 1;
    let id = level.entities.store.by_uuid(uuid).expect("stand");
    let reason = crate::hooks::codes::spawn_reason::PLUGIN;
    level.entities.record_spawn(id, reason);
    level.chunks.remove_ticket(ticket);
    for _ in 0..150 {
        tick(&mut level);
    }
    let kinds = || std::mem::take(&mut *told.0.lock().expect("told"));
    assert_eq!(kinds(), [EventKind::ChunkLoad, EventKind::ChunkUnload]);
    assert!(level.unloaded_in(uuid).is_some(), "still in memory");
    visit(&mut level);
    assert_eq!(kinds(), [EventKind::ChunkLoad]);
    assert!(level.is_back(uuid), "the same entity");
    for _ in 0..260 {
        tick(&mut level);
    }
    assert_eq!(kinds(), [EventKind::ChunkUnload]);
    assert!(!level.chunks.is_loaded_full(far) && level.unloaded_in(uuid).is_none());
}
