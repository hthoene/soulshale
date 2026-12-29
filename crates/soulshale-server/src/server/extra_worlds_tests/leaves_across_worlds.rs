//! What a command of another world reported as done to a player, or sent to it, is in the player's
//! save, however soon the player leaves.

use super::*;

/// Pays for the diamond it takes, takes all logs and gives something.
const LINES: &str = "scoreboard objectives add t dummy
execute store success score paid t run item replace entity Visitor hotbar.0 with minecraft:air
clear Visitor minecraft:oak_log
execute store success score given t run give Visitor minecraft:emerald 2";

#[derive(Clone, Copy, PartialEq)]
enum Leaves {
    /// The client is gone when its world handles its input.
    Quits,
    /// The server stops.
    Stops,
}

/// The commands of the overworld ran beside the player's world, which did not get to them yet:
/// what the save has then.
fn leaves(name: &str, parallel: bool, how: Leaves) -> String {
    let (dir, mut server, inbound) = start_cases(name, parallel);
    let far = handle(&server.services(), FAR);
    reset(&mut server);
    go_now(&mut server, far);
    let global = Arc::clone(&server.global);
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        for line in LINES.lines() {
            run_alone(&mut worlds, &global, line);
        }
        assert!(global.held_commands.waiting(), "{name}: the changes wait");
        if how == Leaves::Quits {
            drop(inbound);
            worlds.input_part(FAR.index(), &mut Vec::new(), ServerWorld::input_ahead);
        }
    }
    if how == Leaves::Quits {
        let deadline = Instant::now() + WAIT;
        while global.roster.players.taken() > 0 {
            assert!(Instant::now() < deadline, "{name}: the player leaves");
            server.step_once();
        }
    }
    let told = ["paid", "given"].map(|name| {
        let board = global.systems.game.scoreboard();
        board.score(name, "t").map_or(0, |s| s.value)
    });
    assert_eq!(told, [1, 1], "{name}: reported");
    let world = global.world.level.data.dir().to_owned();
    server.shutdown();
    let saved = PlayerDataStore::files(&world).load(VISITOR);
    let saved = format!("{:?}", saved.unwrap().unwrap());
    let _ = fs::remove_dir_all(&dir);
    let has = ["diamond", "oak_log", "dirt", "emerald"].map(|item| {
        format!(
            "{} {item}",
            saved.matches(&format!("minecraft:{item}")).count()
        )
    });
    format!("{name}: {}", has.join(", "))
}

#[test]
fn a_reported_change_is_saved_with_a_player_that_leaves() {
    let saved = [
        ("quits-sequential", false, Leaves::Quits),
        ("quits-parallel", true, Leaves::Quits),
        ("stops-sequential", false, Leaves::Stops),
        ("stops-parallel", true, Leaves::Stops),
    ];
    let right = saved.map(|(name, ..)| format!("{name}: 0 diamond, 0 oak_log, 1 dirt, 1 emerald"));
    assert_eq!(
        saved.map(|(name, parallel, how)| leaves(name, parallel, how)),
        right
    );
}

/// A player that changes worlds before the command's turn dies and respawns as the command told.
#[test]
fn a_reported_change_follows_a_player_to_its_next_world() {
    let (dir, mut server, _inbound) = start_cases("told-and-moved", false);
    let [home, far] = [HOME, FAR].map(|w| handle(&server.services(), w));
    console(&mut server, "gamemode survival Visitor");
    let lines = ["spawnpoint Visitor 7 100 9", "kill Visitor"];
    for line in lines {
        go_now(&mut server, far);
        late(&mut server, line, |worlds, _| {
            go(worlds, home);
            // Nothing hurts it before.
            let entities = worlds.world(HOME.index()).unwrap().entities_mut();
            let id = entities.player_by_uuid(VISITOR).unwrap();
            let movement = &mut entities.player_mut(id).unwrap().connection.movement;
            movement.clear_changing_dimension();
            movement.mark_client_loaded();
        });
    }
    let (respawn, dead) = on(&mut server, HOME, |w| {
        let id = w.entities().player_by_uuid(VISITOR).unwrap();
        let survival = &w.entities().player(id).unwrap().survival;
        let respawn = survival.respawn.as_ref().map(|r| r.pos);
        (respawn, survival.is_dead_or_dying())
    });
    assert_eq!((respawn, dead), (Some(BlockPos::new(7, 100, 9)), true));
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
