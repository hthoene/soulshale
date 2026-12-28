//! What plugins set on a player stays with it as long as on Paper: through a change of worlds and
//! a respawn all of it, through a reconfiguration (a new player from the saved data) what Paper
//! saves.

use soulshale_abi::entities::prop;
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_plugin_host::api::{EntitiesRead as _, EntitiesWrite as _};
use soulshale_storage::player_data::PlayerDataStore;
use soulshale_world::entity::Pose;

use super::*;

const ALEX: u128 = 0x2828;
const FRIEND: u128 = 0x2829;
const NETHER: WorldId = WorldId(1);

/// Each property with the value a plugin sets, and whether Paper saves it.
const SET: [(u32, i64, bool); 12] = [
    (prop::COLLIDABLE, 0, false),
    (prop::PLAYER_AFFECTS_SPAWNING, 0, false),
    (prop::POSE_FIXED, 1, false),
    (prop::MAX_NO_DAMAGE_TICKS, 7, false),
    (prop::NO_GRAVITY, 1, true),
    (prop::GLOWING, 1, true),
    (prop::CUSTOM_NAME_VISIBLE, 1, true),
    (prop::FREEZE_LOCKED, 1, true),
    (prop::INVISIBLE, 1, true),
    (prop::FRICTION_STATE, 0, true),
    (prop::VISIBLE_BY_DEFAULT, 0, true),
    (prop::INVULNERABLE, 1, true),
];

fn with<R>(
    server: &mut Server,
    world: WorldId,
    f: impl FnOnce(&mut crate::plugins::PluginWorld<'_>) -> R,
) -> R {
    let frame = Arc::clone(&server.frame);
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    let index = world.index();
    f(&mut crate::plugins::PluginWorld(
        worlds.world(index).unwrap(),
        &*frame,
    ))
}

fn read(server: &mut Server, world: WorldId) -> Vec<i64> {
    let id = soulshale_abi::Uuid::from_u128(ALEX);
    with(server, world, |w| {
        SET.iter().map(|s| w.get(id, s.0).unwrap().i).collect()
    })
}

/// The exemptions, the pose, the frozen ticks and the speeds.
fn rest(server: &mut Server, world: WorldId) -> (Vec<u128>, Pose, i32, [f32; 2]) {
    travel::on(server, world, |w| {
        let entities = &w.level().entities;
        let id = entities.player_by_uuid(ALEX).unwrap();
        let survival = &entities.player(id).unwrap().survival;
        let speeds = [
            survival.abilities.walking_speed,
            survival.abilities.flying_speed,
        ];
        (
            (entities.paper(id)).map_or_else(Vec::new, |p| p.exemptions.clone()),
            entities.store.get(id).unwrap().pose(),
            survival.ticks_frozen,
            speeds,
        )
    })
}

#[test]
fn plugin_state_stays_as_long_as_on_paper() {
    let (dir, mut server) = start("plugin-marks", "");
    let alex = server.join_unread("Alex", ALEX, None, 2);
    server.step_until_held(WorldId(0), ALEX);
    let fresh = read(&mut server, WorldId(0));
    let id = soulshale_abi::Uuid::from_u128(ALEX);
    with(&mut server, WorldId(0), |w| {
        for (prop, i, _) in SET {
            let value = w.get(id, prop).unwrap();
            w.set(id, prop, &soulshale_abi::Value { i, ..value })
                .unwrap_or_else(|e| panic!("{prop}: {e:?}"));
        }
    });
    travel::on(&mut server, WorldId(0), |w| {
        let entities = &mut w.level_mut().entities;
        let id = entities.player_by_uuid(ALEX).unwrap();
        entities.change_paper(id, |p| p.exemptions.push(FRIEND));
        let mut entity = entities.store.get_mut(id).unwrap();
        entity.set_fixed_pose(Pose::Sitting);
        let survival = &mut entities.player_mut(id).unwrap().survival;
        survival.ticks_frozen = 90;
        survival.abilities.walking_speed = 0.3;
        survival.abilities.flying_speed = 0.4;
    });
    let set: Vec<i64> = SET.iter().map(|s| s.1).collect();
    let others = (vec![FRIEND], Pose::Sitting, 90, [0.3, 0.4]);
    assert!(fresh.iter().zip(&set).all(|(a, b)| a != b), "{fresh:?}");
    assert_eq!(read(&mut server, WorldId(0)), set);

    server.run_console_command("execute in minecraft:the_nether run tp Alex 0 100 0");
    server.step_until_held(NETHER, ALEX);
    assert_eq!(read(&mut server, NETHER), set, "another world");
    assert_eq!(rest(&mut server, NETHER), others, "another world");

    // Effects that change do not end the invisibility.
    server.run_console_command("effect give Alex minecraft:speed 1");
    server.step_once();
    server.step_once();
    assert_eq!(read(&mut server, NETHER), set);

    travel::on(&mut server, NETHER, |w| {
        let id = w.entities().player_by_uuid(ALEX).unwrap();
        let player = w.entities_mut().player_mut(id).unwrap();
        player.survival.health = 0.0;
        w.players.request_respawn(id, true);
    });
    server.step_until_held(WorldId(0), ALEX);
    assert_eq!(read(&mut server, WorldId(0)), set, "a respawn");
    assert_eq!(rest(&mut server, WorldId(0)), others, "a respawn");

    // A reconfiguration goes through the saved data, as another login does.
    let files = server.global.world.level.data.dir().to_owned();
    server.shutdown();
    drop(alex);
    let saved = PlayerDataStore::files(&files).load(ALEX).unwrap();
    let _ = fs::remove_dir_all(&dir);
    let (dir, mut server) = start("plugin-marks-back", "");
    let _alex = server.join_saved("Alex", ALEX, None, 2, saved, None);
    server.step_until_held(WorldId(0), ALEX);
    let expected: Vec<i64> = (SET.iter().zip(fresh))
        .map(|(s, fresh)| if s.2 { s.1 } else { fresh })
        .collect();
    assert_eq!(read(&mut server, WorldId(0)), expected, "saved");
    let hidden = server.global.roster.players.hidden_by_default();
    assert_eq!(hidden, [crate::player_list::Uuid(ALEX)]);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
