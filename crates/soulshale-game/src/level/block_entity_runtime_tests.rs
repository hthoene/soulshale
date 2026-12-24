//! Guard of `load_block_entity_nbt` on a live block entity: what Vanilla's `loadAdditional`
//! does not load keeps running.

use soulshale_base::BlockPos;
use soulshale_data::block::ids;

use super::block_entity::BlockEntity as E;
use super::tests::flat_level;
use super::update;

/// A loaded chunk whose chest and sign were saved without block entities (a generator or world
/// editor that writes only states) gets new ones; those it has keep their data, and a moving
/// piston gets none.
#[test]
fn loading_a_chunk_creates_missing_block_entities() {
    let mut level = flat_level();
    let [chest, sign, filled, piston] = [0, 2, 4, 6].map(|x| BlockPos::new(x, -60, 8));
    for (pos, block) in [
        (chest, ids::CHEST),
        (sign, ids::OAK_SIGN),
        (filled, ids::CHEST),
        (piston, ids::MOVING_PISTON),
    ] {
        assert!(level.set_block(pos, block.default_state(), update::ALL));
        level.block_entities.remove(pos);
    }
    let mut nbt = soulshale_nbt::Compound::new();
    nbt.insert("CustomName", soulshale_nbt::Tag::String("Kept".into()));
    level.set_block_entity(
        filled,
        super::block_entity::new_block_entity(ids::CHEST.default_state()).expect("a chest"),
    );
    assert!(level.load_block_entity_nbt(filled, &nbt));
    let chunk = chest.chunk();
    let list = level.block_entity_list(chunk).expect("a list");
    assert_eq!(list.len(), 1);
    level.put_block_entities(chunk, list);
    level.block_entities.remove(filled);

    level.load_block_entities(chunk);
    assert!(matches!(level.block_entity(chest), Some(E::Container(_))));
    assert!(matches!(level.block_entity(sign), Some(E::Sign(_))));
    let kept = level.block_entity_nbt(filled).expect("the stored chest");
    assert_eq!(kept.get("CustomName"), nbt.get("CustomName"));
    assert!(level.block_entity(piston).is_none());
}

/// Loading data into a live block entity (`/data merge block`, Paper's `BlockState.update`)
/// keeps what Vanilla's `loadAdditional` does not load: the ringing bell, the active conduit,
/// the creaking heart's signal and the chest's viewers.
#[test]
fn loading_block_entity_data_keeps_runtime_state() {
    let mut level = flat_level();
    let [bell, conduit, heart, chest] = [0, 2, 4, 6].map(|x| BlockPos::new(x, -60, 8));
    for (pos, block) in [
        (bell, ids::BELL),
        (conduit, ids::CONDUIT),
        (heart, ids::CREAKING_HEART),
        (chest, ids::CHEST),
    ] {
        assert!(level.set_block(pos, block.default_state(), update::ALL));
    }
    match level.block_entity_mut(bell) {
        Some(E::Bell(b)) => {
            b.shaking = true;
            b.ticks = 7;
            b.resonating = true;
            b.resonation_ticks = 12;
        }
        other => panic!("bell: {other:?}"),
    }
    match level.block_entity_mut(conduit) {
        Some(E::Conduit(c)) => {
            c.active = true;
            c.hunting = true;
            c.frame = 42;
        }
        other => panic!("conduit: {other:?}"),
    }
    match level.block_entity_mut(heart) {
        Some(E::CreakingHeart(h)) => {
            h.output_signal = 9;
            h.emitter = 3;
            h.ticker = 17;
        }
        other => panic!("creaking heart: {other:?}"),
    }
    match level.block_entity_mut(chest) {
        Some(E::Container(c)) => c.openers = 2,
        other => panic!("chest: {other:?}"),
    }
    for pos in [bell, conduit, heart, chest] {
        let mut nbt = level.block_entity_nbt(pos).expect("saved");
        let mut bukkit = soulshale_nbt::Compound::new();
        bukkit.insert("plugin:key", soulshale_nbt::Tag::Int(1));
        nbt.insert("PublicBukkitValues", soulshale_nbt::Tag::Compound(bukkit));
        assert!(level.load_block_entity_nbt(pos, &nbt));
        assert!(
            level
                .block_entity_nbt(pos)
                .expect("saved")
                .get("PublicBukkitValues")
                .is_some()
        );
    }
    assert!(matches!(level.block_entities.get(bell),
        Some(E::Bell(b)) if b.shaking && b.ticks == 7 && b.resonating && b.resonation_ticks == 12));
    assert!(matches!(level.block_entities.get(conduit),
        Some(E::Conduit(c)) if c.active && c.hunting && c.frame == 42));
    assert!(matches!(level.block_entities.get(heart),
        Some(E::CreakingHeart(h)) if h.output_signal == 9 && h.emitter == 3 && h.ticker == 17));
    assert!(matches!(level.block_entities.get(chest), Some(E::Container(c)) if c.openers == 2));
}
