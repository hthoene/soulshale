//! Paper's `block-updates` settings ([`KeptStates`]): each block keeps the state it was given with
//! its setting on and changes as in Vanilla without, and nothing drops twice.

use soulshale_base::{BlockPos, Direction, Vec3};
use soulshale_block::{KeptStates, PosExt};
use soulshale_data::block::property::{
    ATTACHED, DOWN, EAST, FACING, INSTRUMENT, NOTE, POWERED, UP, WEST,
};
use soulshale_data::block::values::NoteBlockInstrument;
use soulshale_data::block::{BlockState, ids};
use soulshale_data::item::ItemId;

use super::{flat_level, tick};
use crate::block::UseContext;
use crate::block::place::{PlaceContext, state_for_placement};
use crate::state::level::Level;

/// Above the grass at Y -61.
const POS: BlockPos = BlockPos::new(2, -60, 2);

const ALL: KeptStates = KeptStates {
    chorus_plant: true,
    mushroom_block: true,
    note_block: true,
    tripwire: true,
};

fn level(kept: KeptStates) -> Level {
    let mut level = flat_level();
    let mut settings = level.settings.clone();
    settings.kept_states = kept;
    level.set_settings(settings);
    level
}

/// The state the item `name` gives on top of the block below `pos`.
fn placed(level: &Level, name: &str, pos: BlockPos) -> Option<BlockState> {
    let item = ItemId::by_name(&format!("minecraft:{name}")).expect("an item");
    let hit = Vec3::new(f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
    let below = pos.below();
    let ctx = PlaceContext::new(
        below,
        Direction::Up,
        hit,
        false,
        0.0,
        0.0,
        false,
        item,
        level,
    );
    state_for_placement(None, &ctx, level)
}

fn items(level: &Level) -> usize {
    let store = &level.entities.store;
    let item = |id: &_| {
        store
            .get(*id)
            .is_some_and(|e| e.kind() == soulshale_data::entity::ids::ITEM)
    };
    store.ids().filter(item).count()
}

#[test]
fn note_blocks_keep_instrument_note_and_power() {
    for (kept, instrument, note, powered) in [
        (
            KeptStates::default(),
            NoteBlockInstrument::Basedrum,
            1,
            true,
        ),
        (ALL, NoteBlockInstrument::Harp, 0, false),
    ] {
        let mut level = level(kept);
        level.set_block_and_update(POS.below(), ids::STONE.default_state());
        let state = placed(&level, "note_block", POS).expect("placeable");
        assert_eq!(state.get(INSTRUMENT), Some(instrument), "placed");
        let default = ids::NOTE_BLOCK.default_state();
        level.set_block(POS, default, crate::update::CLIENTS);
        level.set_block_and_update(POS.below(), ids::COBBLESTONE.default_state());
        assert_eq!(level.block(POS).get(INSTRUMENT), Some(instrument), "below");

        let player = crate::block::spawner_tests::add_player(
            &mut level,
            Vec3::new(2.0, -60.0, 4.0),
            soulshale_config::GameMode::Survival,
        );
        let ctx = UseContext {
            player,
            may_build: true,
            yaw: 0.0,
            face: Direction::North,
            hit: Vec3::default(),
            infinite: false,
            can_eat: false,
            game_master: false,
            main_hand: true,
            off_hand_item: 0,
            respawn_here: None,
        };
        level.output().block_events.clear();
        level.use_without_item(POS, &ctx);
        assert_eq!(level.block(POS).get(NOTE), Some(note));
        tick(&mut level);
        assert_eq!(level.output().block_events.len(), 1, "a use always plays");

        level.output().block_events.clear();
        let power = POS.relative(Direction::East);
        level.set_block_and_update(power, ids::REDSTONE_BLOCK.default_state());
        assert_eq!(level.block(POS).flag(POWERED), powered);
        tick(&mut level);
        assert_eq!(level.output().block_events.len(), usize::from(powered));
    }
}

#[test]
fn mushroom_blocks_keep_their_sides() {
    for (kept, open) in [(KeptStates::default(), false), (ALL, true)] {
        let mut level = level(kept);
        let cap = ids::RED_MUSHROOM_BLOCK.default_state();
        let east = POS.relative(Direction::East);
        level.set_block_and_update(POS, cap);
        let state = placed(&level, "red_mushroom_block", east).expect("placeable");
        assert_eq!(state.flag(WEST), open, "placed");
        level.set_block_and_update(east, cap);
        assert_eq!(level.block(POS).flag(EAST), open, "the neighbour");
    }
}

#[test]
fn chorus_plants_stay_as_they_are() {
    for (kept, drops) in [(KeptStates::default(), true), (ALL, false)] {
        let mut level = level(kept);
        level.set_block_and_update(POS.below(), ids::END_STONE.default_state());
        let state = placed(&level, "chorus_plant", POS).expect("placeable");
        assert_eq!(state.flag(DOWN), drops, "placed");
        level.set_block_and_update(POS, state);
        let above = POS.above();
        let top = ids::CHORUS_PLANT.default_state().set(DOWN, true);
        level.set_block_and_update(above, top);
        assert_eq!(level.block(POS).flag(UP), drops, "the neighbour");
        assert_eq!(
            placed(&level, "chorus_plant", BlockPos::new(8, -60, 8)).is_some(),
            !drops,
            "on grass"
        );

        level.set_block_and_update(POS.below(), BlockState::AIR);
        for _ in 0..4 {
            tick(&mut level);
        }
        let gone = [POS, above].map(|p| level.block(p).is_air());
        assert_eq!(gone, [drops; 2]);
        if !drops {
            assert_eq!(level.block(above), top);
            assert_eq!(items(&level), 0, "nothing drops from a plant that stays");
            // Broken, it is gone for good.
            level.destroy_block(POS, true, None);
            for _ in 0..4 {
                tick(&mut level);
            }
            assert!(level.block(POS).is_air());
            assert_eq!(level.block(above), top);
            assert!(items(&level) <= 1);
        }
    }
}

#[test]
fn tripwire_connects_and_triggers_nothing() {
    for (kept, works) in [(KeptStates::default(), true), (ALL, false)] {
        let mut level = level(kept);
        let y = -60;
        let string = ids::TRIPWIRE.default_state();
        for (x, facing) in [(0, Direction::East), (4, Direction::West)] {
            let wall = BlockPos::new(x, y, 0).relative(facing.opposite());
            level.set_block_and_update(wall, ids::STONE.default_state());
        }
        for x in 1..4 {
            level.set_block_and_update(BlockPos::new(x, y, 0), string);
        }
        let middle = BlockPos::new(2, y, 0);
        assert_eq!(level.block(middle).flag(EAST), works, "the neighbour");
        let beside = middle.relative(Direction::South);
        let state = placed(&level, "string", beside).expect("placeable");
        assert_eq!(state != string, works, "placed");

        for (x, facing) in [(0, Direction::East), (4, Direction::West)] {
            let hook = ids::TRIPWIRE_HOOK.default_state().set(FACING, facing);
            let pos = BlockPos::new(x, y, 0);
            level.set_block_and_update(pos, hook);
            crate::block::tripwire::hook_set_placed_by(&mut level, pos, hook);
        }
        let hook = BlockPos::new(0, y, 0);
        // Paper's hooks still find the string; the string itself does not change.
        assert!(level.block(hook).flag(ATTACHED));
        assert_eq!(level.block(middle).flag(ATTACHED), works);

        let player = crate::block::spawner_tests::add_player(
            &mut level,
            Vec3::new(2.5, f64::from(y), 0.5),
            soulshale_config::GameMode::Survival,
        );
        level.entity_inside(middle, player);
        assert_eq!(level.block(middle).flag(POWERED), works, "walked through");
        assert_eq!(level.block(hook).flag(POWERED), works);

        assert_eq!(items(&level), 0);
        level.destroy_block(middle, true, None);
        assert!(level.block(middle).is_air());
        assert!(items(&level) <= 1, "one string at most");
    }
}
