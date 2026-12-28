//! Turned block states and the plugins' block writes.

use super::*;
use soulshale_abi::structures::{mirror, rotation};

fn turned(states: &[BlockState], rotation: u32, mirror: u32) -> Vec<BlockState> {
    let mut out = vec![0; states.len()];
    transform_states(
        states,
        rotation,
        mirror,
        soulshale_block::KeptStates::default(),
        &mut out,
    )
    .expect("known states");
    out
}

/// Only mushroom blocks that keep their state are not turned.
#[test]
fn kept_mushroom_blocks_are_not_turned() {
    let kept = soulshale_block::KeptStates {
        mushroom_block: true,
        ..Default::default()
    };
    let state = |text| parse_state(text).map(|s| u32::from(s.0)).expect("a state");
    let cap = state("minecraft:mushroom_stem[north=false]");
    let wire = state("minecraft:tripwire[north=true]");
    let mut out = [0; 2];
    transform_states(
        &[cap, wire],
        rotation::CLOCKWISE_90,
        mirror::FRONT_BACK,
        kept,
        &mut out,
    )
    .expect("known states");
    assert_eq!(out, [cap, state("minecraft:tripwire[east=true]")]);
    let turned = turned(&[cap], rotation::CLOCKWISE_90, mirror::NONE);
    assert_eq!(turned, [state("minecraft:mushroom_stem[east=false]")]);
}

/// Every state of every block: four quarter turns and two mirrorings give the state back,
/// a half turn is two quarter turns, and the block stays the same.
#[test]
fn all_states_turn_back() {
    let all: Vec<BlockState> = (0..=u32::from(u16::MAX))
        .take_while(|&id| plugin_state(id).is_some())
        .collect();
    assert!(all.len() > 20_000);
    let quarter = |s: &[BlockState]| turned(s, rotation::CLOCKWISE_90, mirror::NONE);
    let once = quarter(&all);
    let half = quarter(&once);
    let back = quarter(&half);
    assert_eq!(half, turned(&all, rotation::CLOCKWISE_180, mirror::NONE));
    assert_eq!(
        back,
        turned(&all, rotation::COUNTERCLOCKWISE_90, mirror::NONE)
    );
    assert_eq!(quarter(&back), all);
    let block = |id: &BlockState| plugin_state(*id).expect("a state").block();
    for mirrored in [mirror::LEFT_RIGHT, mirror::FRONT_BACK] {
        let flipped = turned(&all, rotation::NONE, mirrored);
        assert_eq!(turned(&flipped, rotation::NONE, mirrored), all);
        assert!(flipped.iter().map(block).eq(all.iter().map(block)));
    }
    assert!(once.iter().map(block).eq(all.iter().map(block)));
}

#[test]
fn states_turn_as_in_vanilla() {
    let quarter = (rotation::CLOCKWISE_90, mirror::NONE);
    let left_right = (rotation::NONE, mirror::LEFT_RIGHT);
    let front_back = (rotation::NONE, mirror::FRONT_BACK);
    // Mirrored first: the other order would face east.
    let both = (rotation::CLOCKWISE_90, mirror::LEFT_RIGHT);
    for (from, (rotation, mirror), to) in [
        (
            "oak_stairs[facing=north,shape=outer_left]",
            quarter,
            "oak_stairs[facing=east,shape=outer_left]",
        ),
        (
            "oak_stairs[facing=north,shape=outer_left]",
            left_right,
            "oak_stairs[facing=south,shape=outer_right]",
        ),
        ("oak_stairs[facing=north]", both, "oak_stairs[facing=west]"),
        ("rail[shape=north_east]", quarter, "rail[shape=south_east]"),
        (
            "rail[shape=north_east]",
            front_back,
            "rail[shape=north_west]",
        ),
        (
            "powered_rail[shape=ascending_north]",
            quarter,
            "powered_rail[shape=ascending_east]",
        ),
        (
            "oak_door[facing=north,hinge=left]",
            quarter,
            "oak_door[facing=east,hinge=left]",
        ),
        (
            "oak_door[facing=north,hinge=left]",
            left_right,
            "oak_door[facing=south,hinge=right]",
        ),
        ("oak_sign[rotation=3]", quarter, "oak_sign[rotation=7]"),
        ("oak_sign[rotation=3]", front_back, "oak_sign[rotation=13]"),
        (
            "oak_wall_sign[facing=west]",
            quarter,
            "oak_wall_sign[facing=north]",
        ),
        ("oak_log[axis=x]", quarter, "oak_log[axis=z]"),
        ("oak_log[axis=y]", quarter, "oak_log[axis=y]"),
        (
            "chest[facing=north,type=left]",
            quarter,
            "chest[facing=east,type=left]",
        ),
    ] {
        let id = |text| u32::from(parse_state(text).expect("a state").0);
        assert_eq!(turned(&[id(from)], rotation, mirror), [id(to)], "{from}");
    }
}

#[test]
fn a_refused_turn_writes_nothing() {
    let stone = u32::from(parse_state("stone").expect("stone").0);
    let states = [stone, block_state::NONE];
    assert_eq!(
        turned(&states, rotation::CLOCKWISE_90, mirror::FRONT_BACK),
        states
    );
    let unknown = [stone, u32::MAX - 1];
    for (states, rotation, mirror, len) in [
        (&unknown, rotation::NONE, mirror::NONE, 2),
        (&states, 4, mirror::NONE, 2),
        (&states, rotation::NONE, 3, 2),
        (&states, rotation::NONE, mirror::NONE, 1),
        (&states, rotation::NONE, mirror::NONE, 3),
    ] {
        let mut out = vec![7; len];
        let refused = transform_states(
            states,
            rotation,
            mirror,
            soulshale_block::KeptStates::default(),
            &mut out,
        );
        assert_eq!(refused.map_err(|e| e.code), Err(status::INVALID_ARGUMENT));
        assert_eq!(out, vec![7; len]);
    }
}

/// The states are those a template placed with the same rotation and mirror leaves.
#[test]
fn states_turn_as_a_placed_template() {
    use soulshale_worldgen::template::structure::StructureTemplate;
    use soulshale_worldgen::template::transform::transform;
    let blocks = [
        "oak_stairs[facing=west,shape=inner_left]",
        "rail[shape=south_west]",
        "oak_sign[rotation=5]",
        "oak_log[axis=x]",
        "chest[facing=south,type=right]",
        "vine[north=true,up=true]",
        "glow_lichen[east=true,down=true]",
        "cobblestone_wall[north=tall,east=low]",
        "crafter[orientation=north_up]",
    ];
    let states: Vec<_> = blocks.map(|b| parse_state(b).expect("a state")).into();
    let start = soulshale_base::BlockPos::new(0, -50, 0);
    let mut level = crate::test_level::flat_level();
    for (x, &state) in (0..).zip(&states) {
        // Every second block: none touches another.
        level.set_block(
            start.offset(2 * x, 0, 0),
            state,
            update::CLIENTS | update::KNOWN_SHAPE,
        );
    }
    let size = soulshale_base::BlockPos::new(2 * 9, 1, 1);
    let template: StructureTemplate = level.capture_structure(start, size, false, &[]);
    let ids: Vec<BlockState> = states.iter().map(|s| u32::from(s.0)).collect();
    for rotation in 0..4 {
        for mirror in 0..3 {
            let mut level = crate::test_level::flat_level();
            let settings = soulshale_game::block::PlaceSettings {
                mirror: super::super::structures::mirror_of(mirror).expect("a mirror"),
                rotation: super::super::structures::rotation_of(rotation).expect("a rotation"),
                ignore_entities: true,
                integrity: 1.0,
                seed: 1,
                strict: true,
                palette: None,
            };
            assert!(level.place_structure(&template, start, &settings));
            let placed: Vec<BlockState> = (0..)
                .zip(&states)
                .map(|(x, _)| {
                    let at = transform(
                        soulshale_base::BlockPos::new(2 * x, 0, 0),
                        settings.mirror,
                        settings.rotation,
                        soulshale_base::BlockPos::ZERO,
                    );
                    u32::from(level.block(start.offset(at.x, at.y, at.z)).0)
                })
                .collect();
            assert_eq!(
                turned(&ids, rotation, mirror),
                placed,
                "{rotation} {mirror}"
            );
        }
    }
}

#[test]
fn block_state_and_inventory_commit_together() {
    use soulshale_abi::blocks::BlockUpdate;
    use soulshale_data::block::ids;
    let mut level = crate::test_level::flat_level();
    let stacks = super::super::items::Stacks::default();
    let world = WorldHandle {
        index: 0,
        generation: 0,
    };
    let pos = BlockPos { x: 2, y: -59, z: 2 };
    let at = soulshale_base::BlockPos::new(2, -59, 2);
    let before = level.block(at);
    let chest = ids::CHEST.default_state();
    let mut view = LevelView::new(soulshale_game::hooks::HookWorld::NONE, 0, 0, &stacks);
    view.level_mut = Some(&mut level);
    let write = |v: &mut LevelView<'_>, slot: i8, force: u32, identity: u32, mode: u32| {
        let fields = snbt(&format!(r#"{{Items:[{{Slot:{slot}b,id:"minecraft:stone",count:12}}],PublicBukkitValues:{{test:1}}}}"#)).expect("fields");
        let bytes = super::super::items::named_nbt(&fields).expect("nbt");
        let spec = BlockUpdate {
            size: soulshale_abi::size_of::<BlockUpdate>(),
            state: u32::from(chest.0),
            mode,
            force,
            identity,
            nbt: soulshale_abi::Bytes::new(&bytes),
            remove: soulshale_abi::Items::new(&[]),
        };
        v.update_state(world, pos, &spec)
            .map_err(|e| e.message().to_owned())
    };
    let lost = "minecraft:chest does not keep `Items` as given";
    assert_eq!(write(&mut view, 0, 0, 0, set_mode::UPDATE), Ok(false));
    assert_eq!(
        write(&mut view, 27, 1, 0, set_mode::UPDATE),
        Err(lost.into())
    );
    assert_eq!(view.level().expect("level").block(at), before);
    assert_eq!(write(&mut view, 0, 1, 0, set_mode::NO_PHYSICS), Ok(true));
    let level = view.level().expect("level");
    let id = level.block_entity_identity(at).expect("identity");
    let saved = level.block_entity_nbt(at).expect("chest");
    assert!(saved.get("PublicBukkitValues").is_some());
    assert_eq!(write(&mut view, 2, 1, id + 1, set_mode::UPDATE), Ok(false));
    assert_eq!(
        write(&mut view, 30, 1, id, set_mode::UPDATE),
        Err(lost.into())
    );
    assert_eq!(
        view.level().expect("level").block_entity_nbt(at).as_ref(),
        Some(&saved)
    );
    assert_eq!(write(&mut view, 2, 0, id, set_mode::UPDATE), Ok(true));
    let level = view.level().expect("level");
    assert_eq!(level.block_entity_identity(at), Some(id));
    assert_ne!(level.block_entity_nbt(at).as_ref(), Some(&saved));
}

/// Block writes of an event's handlers: `WRONG_OWNER` in a read-only view; applied at once
/// and counted on the level ([`Level::plugin_writes`]) where the hook site lends its level.
#[test]
fn lent_level_takes_block_writes() {
    use soulshale_data::block::BlockId;
    use soulshale_game::hooks::HookWorld;
    let mut level = crate::test_level::flat_level();
    let stacks = super::super::items::Stacks::default();
    let stone = BlockId::by_name("minecraft:stone")
        .expect("block")
        .default_state();
    let world = WorldHandle {
        index: 0,
        generation: 0,
    };
    let pos = BlockPos { x: 2, y: -59, z: 2 };
    let at = soulshale_base::BlockPos::new(2, -59, 2);
    let mut read_only = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
    let refused = read_only.set(world, pos, u32::from(stone.0), set_mode::UPDATE);
    assert_eq!(refused.map_err(|e| e.code), Err(status::WRONG_OWNER));
    let before = level.plugin_writes();
    let lent = soulshale_game::hooks::LentLevel::of(&mut level);
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.level_mut = Some(&mut *lent.level);
    assert_eq!(
        view.set(world, pos, u32::from(stone.0), set_mode::UPDATE)
            .map_err(|e| e.code),
        Ok(true)
    );
    // The handler reads its own write back.
    assert_eq!(
        view.get(world, pos).map_err(|e| e.code),
        Ok(u32::from(stone.0))
    );
    assert_eq!(level.block(at), stone);
    assert_eq!(level.plugin_writes(), before + 1);
}

/// A level lent for chunk plugin data only (block change and fluid flow events): the
/// chunk's data takes the write at once, uncounted; block writes stay `WRONG_OWNER`.
#[test]
fn plugin_data_lending_takes_chunk_data_only() {
    use soulshale_abi::worlds::data_scope;
    use soulshale_data::block::BlockId;
    use soulshale_game::hooks::HookWorld;
    use soulshale_plugin_host::api::{WorldsRead, WorldsWrite};
    let mut level = crate::test_level::flat_level();
    let stacks = super::super::items::Stacks::default();
    let stone = BlockId::by_name("minecraft:stone")
        .expect("block")
        .default_state();
    let world = WorldHandle {
        index: 0,
        generation: 0,
    };
    let mut data = Vec::new();
    let mut marker = soulshale_nbt::Compound::new();
    marker.insert("eco:placed", soulshale_nbt::Tag::Byte(1));
    soulshale_nbt::write::write_named("", &marker, &mut data).expect("nbt");
    let mut read_only = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
    let refused = read_only.set_plugin_data(world, data_scope::CHUNK, 0, 0, &data);
    assert_eq!(refused.map_err(|e| e.code), Err(status::WRONG_OWNER));
    let before = level.plugin_writes();
    let lent = soulshale_game::hooks::LentLevel::plugin_data(&mut level);
    let mut view = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.level_mut = Some(&mut *lent.level);
    view.writes = lent.writes;
    let pos = BlockPos { x: 2, y: -59, z: 2 };
    let block = view.set(world, pos, u32::from(stone.0), set_mode::UPDATE);
    assert_eq!(block.map_err(|e| e.code), Err(status::WRONG_OWNER));
    assert!(
        view.set_plugin_data(world, data_scope::CHUNK, 0, 0, &data)
            .is_ok()
    );
    assert_eq!(
        view.plugin_data(world, data_scope::CHUNK, 0, 0)
            .map_err(|e| e.code),
        Ok(data.clone())
    );
    // Removing it again (the marker of a block a fluid flows into).
    assert!(
        view.set_plugin_data(world, data_scope::CHUNK, 0, 0, &[])
            .is_ok()
    );
    let world_scope = view.set_plugin_data(world, data_scope::WORLD, 0, 0, &data);
    assert_eq!(world_scope.map_err(|e| e.code), Err(status::WRONG_OWNER));
    let chunk = level.chunks.chunk(soulshale_base::ChunkPos::new(0, 0));
    assert!(chunk.is_some_and(|c| c.extra.is_none()));
    assert_eq!(level.plugin_writes(), before);
}

/// The section fast path of `get_box` gives what one `loaded_block` per position gives:
/// paletted and single-value sections, the lowest and highest section of the build
/// height and a chunk that is not loaded.
#[test]
fn section_box_matches_block_reads() {
    use soulshale_data::block::BlockId;
    let mut level = crate::test_level::flat_level();
    let stone = BlockId::by_name("minecraft:stone")
        .expect("block")
        .default_state();
    level.set_block(
        soulshale_base::BlockPos::new(3, -60, 5),
        stone,
        set_flags(SetMode::NoPhysics),
    );
    let (min, max) = (level.min_y(), level.max_y());
    let corners = [
        [0, -64, 0],
        [0, min, 16],
        [16, max - 15, 0],
        [0, 0, 0],
        [16_000, 0, 16_000],
    ];
    for [x, y, z] in corners {
        let area = soulshale_plugin_host::BlockBox {
            min: [x, y, z],
            max: [x + 15, y + 15, z + 15],
        };
        let mut fast = vec![0; 4096];
        assert!(section_box(&level, &area, &mut fast), "{area:?}");
        let slow: Vec<BlockState> = area
            .positions()
            .map(|[x, y, z]| {
                level
                    .loaded_block(soulshale_base::BlockPos::new(x, y, z))
                    .map_or(block_state::NONE, |s| u32::from(s.0))
            })
            .collect();
        assert_eq!(fast, slow, "{area:?}");
    }
    let mut out = vec![0; 4096];
    let unaligned = soulshale_plugin_host::BlockBox {
        min: [1, 0, 0],
        max: [16, 15, 15],
    };
    assert!(!section_box(&level, &unaligned, &mut out));
    let above = soulshale_plugin_host::BlockBox {
        min: [0, max + 1, 0],
        max: [15, max + 16, 15],
    };
    assert!(!section_box(&level, &above, &mut out));
}

/// `set` without physics leaves the new block's `onPlace` out: a sponge beside water stays
/// dry and TNT beside a redstone block stays unprimed, while `UPDATE` runs both.
#[test]
fn no_physics_skips_on_place() {
    use soulshale_data::block::BlockId;
    let mut level = crate::test_level::flat_level();
    let block = |name: &str| BlockId::by_name(name).expect("block").default_state();
    let (sponge, tnt) = (block("minecraft:sponge"), block("minecraft:tnt"));
    let mut place = |x: i32, mode: u32, beside: &str, new| {
        let (at, next) = (
            soulshale_base::BlockPos::new(x, -59, 8),
            soulshale_base::BlockPos::new(x + 1, -59, 8),
        );
        level.set_block(next, block(beside), set_flags(SetMode::NoPhysics));
        assert!(level.set_block(at, new, mode_flags(mode).expect("mode")));
        (level.block(at), level.block(next))
    };
    let water = block("minecraft:water");
    let redstone = block("minecraft:redstone_block");
    let quiet = set_mode::NO_PHYSICS;
    assert_eq!(place(2, quiet, "minecraft:water", sponge), (sponge, water));
    assert_eq!(
        place(6, quiet, "minecraft:redstone_block", tnt),
        (tnt, redstone)
    );
    let (soaked, drained) = place(10, set_mode::UPDATE, "minecraft:water", sponge);
    assert_eq!(soaked, block("minecraft:wet_sponge"));
    assert_ne!(drained.block(), water.block());
    let (primed, _) = place(14, set_mode::UPDATE, "minecraft:redstone_block", tnt);
    assert_ne!(primed, tnt);
}

/// `set` replacing a filled chest: with [`set_mode::SKIP_BLOCK_ENTITY_DROPS`] the contents
/// are lost as on Bukkit's `Block.setType` (#834), without it they drop as in Vanilla.
#[test]
fn skip_block_entity_drops_bit() {
    use soulshale_data::block::BlockId;
    let mut level = crate::test_level::flat_level();
    let chest = BlockId::by_name("minecraft:chest").expect("block");
    let air = BlockId::by_name("minecraft:air").expect("block");
    let nbt =
        soulshale_nbt::snbt::parse_compound("{Items:[{Slot:0b,id:\"minecraft:stone\",count:64}]}")
            .expect("snbt");
    let mut dropped = |at: soulshale_base::BlockPos, mode: u32| {
        level.set_block(at, chest.default_state(), set_flags(SetMode::Update));
        assert_eq!(block_spawn::merge_into(&mut level, at, &nbt), Ok(true));
        let flags = mode_flags(mode).expect("mode");
        assert!(level.set_block(at, air.default_state(), flags));
        let around = soulshale_base::Aabb::new(
            f64::from(at.x) - 2.0,
            f64::from(at.y) - 2.0,
            f64::from(at.z) - 2.0,
            f64::from(at.x) + 3.0,
            f64::from(at.y) + 3.0,
            f64::from(at.z) + 3.0,
        );
        soulshale_game::block::count_entities(&level, &around, false)
    };
    let skip = set_mode::UPDATE | set_mode::SKIP_BLOCK_ENTITY_DROPS;
    assert_eq!(dropped(soulshale_base::BlockPos::new(2, -59, 2), skip), 0);
    let no_physics = set_mode::NO_PHYSICS | set_mode::SKIP_BLOCK_ENTITY_DROPS;
    assert_eq!(
        dropped(soulshale_base::BlockPos::new(6, -59, 2), no_physics),
        0
    );
    assert!(dropped(soulshale_base::BlockPos::new(10, -59, 2), set_mode::UPDATE) > 0);
    // Vanilla's flags as they are, alone in the upper half of the mode.
    let vanilla = |flags: u32| set_mode::VANILLA_FLAGS | flags << 16;
    assert_eq!(mode_flags(vanilla(818)).ok(), Some(818));
    assert_eq!(
        mode_flags(vanilla(3) | set_mode::LOAD_EDGE_CHUNKS).ok(),
        Some(update::ALL)
    );
    assert_eq!(
        dropped(soulshale_base::BlockPos::new(2, -59, 6), vanilla(256 | 3)),
        0
    );
    for bad in [
        vanilla(1 << 10),
        vanilla(3) | set_mode::NO_PHYSICS,
        vanilla(3) | set_mode::SKIP_BLOCK_ENTITY_DROPS,
        3 << 16,
    ] {
        assert!(mode_flags(bad).is_err(), "{bad:#x}");
    }
    assert!(mode_flags(2 | set_mode::SKIP_BLOCK_ENTITY_DROPS).is_err());
}

/// [`set_mode::LOAD_EDGE_CHUNKS`] loads the chunks beside a position near a chunk's edge
/// (the diagonal one only on both edges) and nothing inside a chunk.
#[test]
fn load_edge_chunks_loads_the_chunks_beside() {
    use soulshale_base::{BlockPos, ChunkPos};
    use soulshale_world::chunks::Visibility;
    let mut level = crate::test_level::flat_level();
    let loaded = |level: &soulshale_game::level::Level, x: i32, z: i32| {
        level.chunks.visibility(ChunkPos::new(x, z)) != Visibility::Hidden
    };
    assert!(!loaded(&level, 19, 0) && !loaded(&level, 21, 0));
    load_edge_chunks(&mut level, BlockPos::new(20 * 16 + 8, 0, 8));
    assert!(!loaded(&level, 19, 0) && !loaded(&level, 21, 0));
    load_edge_chunks(&mut level, BlockPos::new(20 * 16 + 14, 0, 8));
    assert!(loaded(&level, 21, 0) && !loaded(&level, 20, 1));
    load_edge_chunks(&mut level, BlockPos::new(30 * 16 + 1, 0, 1));
    assert!(loaded(&level, 29, 0) && loaded(&level, 30, -1));
    assert!(!loaded(&level, 29, -1));
    load_edge_chunks(&mut level, BlockPos::new(40 * 16, 0, 0));
    assert!(loaded(&level, 39, 0) && loaded(&level, 40, -1) && loaded(&level, 39, -1));
}
