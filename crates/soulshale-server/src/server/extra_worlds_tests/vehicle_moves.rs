//! `entities.move_to`: a vehicle waits in its world until the other one has the chunks, then
//! it, its riders and what they carry are in the other world once, or nothing moves. The same
//! checks at a portal and for `entities.move_now`.

use super::super::refused_portals::step_until;
use super::super::*;
use super::{end_portal, on};
use soulshale_abi::events::teleport_cause;
use soulshale_data::item::ids::OAK_LOG;
use soulshale_game::hooks::{Event, EventKind, GameHooks, HookWorld};
use soulshale_game::item::ItemStack;
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_plugin_host::api::EntitiesWrite;

const BOAT: u128 = 1;
const PIG: u128 = 2;
const RIDER: u128 = 9;
const THE_BOAT: &str = "@e[type=minecraft:oak_chest_boat,limit=1]";
const THE_PIG: &str = "@e[type=minecraft:pig,limit=1]";
const HOME: WorldId = WorldId(0);
const NETHER: WorldId = WorldId(1);
const END: WorldId = WorldId(2);

#[derive(Clone, Copy, PartialEq)]
enum Answer {
    Go,
    Cancel,
    Redirect,
}

/// The causes of the teleport events, each answered the same way.
struct Asked(Mutex<Vec<u32>>, Answer);

impl GameHooks for Asked {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::PlayerTeleport
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        assert_eq!(event.entity, RIDER);
        // Getting off is a teleport of its own, on Paper too.
        if event.cause == teleport_cause::DISMOUNT {
            return;
        }
        self.0.lock().unwrap().push(event.cause);
        event.cancelled = self.1 == Answer::Cancel;
        if self.1 == Answer::Redirect {
            event.to.pos[1] += 3.0;
        }
    }
}

/// A chest boat with 9 diamonds, a pig and a player with 5 oak logs in the overworld.
struct Scene {
    dir: PathBuf,
    server: Server,
    asked: Arc<Asked>,
    /// Keeps the player connected.
    _inbound: soulshale_protocol::InboundSender,
}

fn scene(name: &str, answer: Answer) -> Scene {
    let (dir, mut server) = start(&format!("vehicle-{name}"), "");
    server.set_pause_when_empty(0);
    let inbound = server.join_unread("Rider", RIDER, None, 2);
    server.step_until_held(HOME, RIDER);
    let ready = step_until(&mut server, |s| {
        on(s, HOME, |w| {
            let entities = w.entities();
            let player = entities.player_by_uuid(RIDER).unwrap();
            let pos = entities.store.get(player).unwrap().pos();
            let at = soulshale_base::BlockPos::containing(pos.x, pos.y, pos.z);
            w.level().entities_loaded(at.chunk())
        })
    });
    assert!(ready, "the chunk takes entities");
    let asked = Arc::new(Asked(Mutex::default(), answer));
    on(&mut server, HOME, |w| {
        let level = w.level_mut();
        level.set_hooks(asked.clone());
        let player = level.entities.player_by_uuid(RIDER).unwrap();
        level.entities.player_mut(player).unwrap().inventory.items[0] =
            ItemStack::new(OAK_LOG.0, 5);
        let at = level.entities.store.get(player).unwrap().pos();
        load(
            level,
            BOAT,
            "oak_chest_boat",
            at,
            "Items:[{Slot:3b,id:\"minecraft:diamond\",count:9}]",
        );
        load(level, PIG, "pig", at, "NoAI:1b");
    });
    server.run_console_command(&format!("ride Rider mount {THE_BOAT}"));
    server.run_console_command(&format!("ride {THE_PIG} mount {THE_BOAT}"));
    Scene {
        dir,
        server,
        asked,
        _inbound: inbound,
    }
}

fn load(
    level: &mut soulshale_game::level::Level,
    uuid: u128,
    kind: &str,
    at: soulshale_base::Vec3,
    more: &str,
) {
    let data = soulshale_nbt::snbt::parse_compound(&format!(
        "{{id:\"minecraft:{kind}\",Pos:[{}d,{}d,{}d],NoGravity:1b,{more}}}",
        at.x, at.y, at.z
    ))
    .unwrap()
    .with("UUID", soulshale_nbt::Tag::uuid(uuid));
    assert!(level.load_entity(data));
}

impl Scene {
    /// Far from everything loaded in `world`.
    fn far(&self, world: WorldId) -> Location {
        let mut to = to(&self.server.services(), world);
        to.pos = Vec3 {
            x: 4000.5,
            y: 100.0,
            z: 8.5,
        };
        to
    }

    /// `entities.move_to` as a plugin on the overworld calls it.
    fn send(&mut self, entity: u128, to: Location) -> Result<(), i32> {
        on(&mut self.server, HOME, |w| {
            let frame = Arc::clone(w.frame());
            let entity = soulshale_abi::Uuid::from_u128(entity);
            crate::plugins::PluginWorld(w, &*frame)
                .move_to(entity, &to, 0)
                .map_err(|e| e.code)
        })
    }

    /// How often `world` has the boat, the pig and the player.
    fn count(&mut self, world: WorldId) -> [usize; 3] {
        on(&mut self.server, world, |w| {
            let store = &w.entities().store;
            [BOAT, PIG, RIDER].map(|uuid| {
                let is = |&id: &_| store.get(id).is_some_and(|e| e.uuid() == uuid);
                store.ids().filter(is).count()
            })
        })
    }

    /// Whether the boat in `world` has its diamonds, and the pig and the player, with its logs,
    /// ride it.
    fn whole(&mut self, world: WorldId) -> bool {
        on(&mut self.server, world, |w| {
            let entities = w.entities();
            let id = |uuid| entities.store.by_uuid(uuid);
            let player = entities.player_by_uuid(RIDER).unwrap();
            let logs = &entities.player(player).unwrap().inventory.items[0];
            let boat = w.level().save_entity(id(BOAT).unwrap()).unwrap();
            let items = format!("{:?}", boat.get("Items"));
            entities.vehicle_of(player) == id(BOAT)
                && entities.vehicle_of(id(PIG).unwrap()) == id(BOAT)
                && (logs.item, logs.count) == (OAK_LOG.0, 5)
                && items.matches("minecraft:diamond").count() == 1
                && items.contains('9')
        })
    }

    /// Keeps the chunk of [`Self::far`] loaded: nobody else is there.
    fn hold_far(&mut self) {
        let line = "execute in minecraft:the_nether run forceload add 4000 8";
        self.server.run_console_command(line);
    }

    /// Ticks until no departure waits any more.
    fn settle(&mut self) {
        let settled = step_until(&mut self.server, |s| s.global.departures.count() == 0);
        assert!(settled, "the move is over");
    }

    /// Nothing moved and all still ride.
    #[track_caller]
    fn assert_home(&mut self) {
        assert_eq!(self.count(HOME), [1, 1, 1]);
        assert!(self.whole(HOME));
    }

    fn causes(&self) -> Vec<u32> {
        self.asked.0.lock().unwrap().clone()
    }

    fn end(self) {
        self.server.shutdown();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_sent_vehicle_waits_and_arrives_once_with_all_it_carries() {
    let mut scene = scene("arrives", Answer::Go);
    let to = scene.far(NETHER);
    assert_eq!(scene.send(RIDER, to), Err(status::INVALID_ARGUMENT));
    let mut stale = to;
    stale.world.generation += 1;
    assert_eq!(scene.send(BOAT, stale), Err(status::NOT_FOUND));
    let here = scene.far(HOME);
    assert_eq!(scene.send(BOAT, here), Err(status::INVALID_ARGUMENT));
    assert_eq!(scene.send(77, to), Err(status::NOT_FOUND));
    assert_eq!(scene.server.global.departures.count(), 0);

    assert_eq!(scene.send(BOAT, to), Ok(()));
    // The newer one counts.
    let mut newer = to;
    newer.pos.x += 64.0;
    assert_eq!(scene.send(BOAT, newer), Ok(()));
    assert_eq!(scene.server.global.departures.count(), 1);
    scene.assert_home();

    let disk = PlayerDataStore::files(scene.server.global.world.level.data.dir());
    let main = handle(&scene.server.services(), HOME);
    let save = |scene: &mut Scene| {
        let mut worlds = lent::LentWorlds::new(&mut scene.server);
        worlds.lend();
        worlds.save_now(main, true).unwrap();
        drop(worlds);
        assert!(scene.server.global.world.level.writer().barrier());
        let saved = disk.load(RIDER).unwrap().unwrap();
        (saved.dimension, saved.other.get("RootVehicle").is_some())
    };
    // A save while it waits has all of it where it still is.
    assert_eq!(save(&mut scene), ("minecraft:overworld".to_owned(), true));
    scene.assert_home();

    scene.settle();
    assert_eq!(scene.count(HOME), [0, 0, 0]);
    assert_eq!(scene.count(NETHER), [1, 1, 1]);
    assert!(scene.whole(NETHER));
    assert_eq!(scene.causes(), [teleport_cause::PLUGIN]);
    let x = on(&mut scene.server, NETHER, |w| {
        let store = &w.entities().store;
        store.get(store.by_uuid(BOAT).unwrap()).unwrap().pos().x
    });
    assert!((x - newer.pos.x).abs() < 1.0, "{x}");
    assert_eq!(save(&mut scene), ("minecraft:the_nether".to_owned(), true));
    scene.end();
}

#[test]
fn who_gets_off_while_the_vehicle_waits_stays() {
    let mut scene = scene("gets-off", Answer::Go);
    let to = scene.far(NETHER);
    assert_eq!(scene.send(BOAT, to), Ok(()));
    on(&mut scene.server, HOME, |w| {
        let player = w.entities().player_by_uuid(RIDER).unwrap();
        soulshale_game::riding::stop_riding_in_level(w.level_mut(), player);
    });
    scene.asked.0.lock().unwrap().clear();
    scene.settle();
    assert_eq!(scene.count(HOME), [0, 0, 1]);
    scene.hold_far();
    let there = |s: &mut Server| on(s, NETHER, |w| w.entities().store.by_uuid(PIG).is_some());
    assert!(step_until(&mut scene.server, there));
    assert_eq!(scene.count(NETHER), [1, 1, 0]);
    assert_eq!(scene.causes(), [0; 0]);
    scene.end();
}

/// The vehicle of a player that quits goes with the player's data, as on Vanilla: nothing is
/// left to move.
#[test]
fn a_rider_that_logs_out_takes_its_vehicle_along() {
    let mut scene = scene("logs-out", Answer::Go);
    let to = scene.far(NETHER);
    assert_eq!(scene.send(BOAT, to), Ok(()));
    let global = scene.server.global.clone();
    on(&mut scene.server, HOME, |w| {
        let how = crate::players::Leave::Disconnected;
        let leaving = w.leave_start(&global, RIDER, how).unwrap();
        w.leave_end(&global, leaving, None);
    });
    scene.settle();
    assert_eq!(scene.count(HOME), [0, 0, 0]);
    assert_eq!(scene.count(NETHER), [0, 0, 0]);
    let disk = PlayerDataStore::files(global.world.level.data.dir());
    let dir = scene.dir.clone();
    scene.server.shutdown();
    let saved = disk.load(RIDER).unwrap().unwrap();
    assert_eq!(saved.dimension, "minecraft:overworld");
    let vehicle = format!("{:?}", saved.other.get("RootVehicle"));
    assert!(vehicle.contains("diamond") && vehicle.contains("minecraft:pig"));
    let _ = fs::remove_dir_all(&dir);
}

/// A dying mob is still in its world for a second: it does not go, nor does its rider.
#[test]
fn a_vehicle_that_dies_while_it_waits_stays() {
    let mut scene = scene("dies", Answer::Go);
    let to = scene.far(NETHER);
    for line in [
        format!("ride {THE_PIG} dismount"),
        "ride Rider dismount".to_owned(),
        format!("ride Rider mount {THE_PIG}"),
    ] {
        scene.server.run_console_command(&line);
    }
    // The other side is ready, so the step comes at once.
    on(&mut scene.server, NETHER, |w| {
        for (x, z) in (249..=251).flat_map(|x| (-1..=1).map(move |z| (x, z))) {
            w.level_mut()
                .load_chunk(soulshale_base::ChunkPos::new(x, z));
        }
    });
    assert_eq!(scene.send(PIG, to), Ok(()));
    on(&mut scene.server, HOME, |w| {
        let entities = w.entities_mut();
        let pig = entities.store.by_uuid(PIG).unwrap();
        entities.mob_mut(pig).unwrap().health = 0.0;
    });
    scene.settle();
    assert_eq!(scene.count(NETHER), [0, 0, 0]);
    assert_eq!(scene.count(HOME)[2], 1);
    assert_eq!(scene.causes(), [0; 0]);

    // One that is gone altogether.
    assert_eq!(scene.send(BOAT, to), Ok(()));
    scene
        .server
        .run_console_command("kill @e[type=minecraft:oak_chest_boat]");
    scene.settle();
    assert_eq!(scene.count(NETHER), [0, 0, 0]);
    scene.end();
}

#[test]
fn a_vehicle_stays_when_its_target_unloads() {
    let mut scene = scene("target-unloads", Answer::Go);
    let arena = open(&scene.server.services(), "Arena", 0).unwrap();
    let id = WorldId(u16::try_from(arena.index).unwrap());
    scene.server.step_until_loaded(id);
    let to = scene.far(id);
    assert_eq!(scene.send(BOAT, to), Ok(()));
    let mut worlds = lent::LentWorlds::new(&mut scene.server);
    worlds.lend();
    worlds.unload_now(arena, true).unwrap();
    drop(worlds);
    scene.settle();
    scene.assert_home();
    scene.end();
}

#[test]
fn a_vehicle_stays_when_a_rider_may_not_go() {
    for (name, answer) in [
        ("refused", Answer::Cancel),
        ("redirected", Answer::Redirect),
    ] {
        let mut scene = scene(name, answer);
        let to = scene.far(NETHER);
        assert_eq!(scene.send(BOAT, to), Ok(()));
        scene.settle();
        assert_eq!(scene.causes(), [teleport_cause::PLUGIN]);
        assert_eq!(scene.count(NETHER), [0, 0, 0]);
        scene.assert_home();
        scene.end();
    }
}

/// On Paper only the rider whose event is cancelled stays, the vehicle goes.
#[test]
fn a_refused_rider_of_move_now_and_of_a_portal_stays_alone() {
    let mut now = scene("now-refused", Answer::Cancel);
    let to = now.far(NETHER);
    let mut worlds = lent::LentWorlds::new(&mut now.server);
    worlds.lend();
    worlds.move_entity_now(BOAT, &to, 0).unwrap();
    drop(worlds);
    assert_eq!(now.causes(), [teleport_cause::PLUGIN]);
    assert_eq!(now.count(HOME), [0, 0, 1]);
    assert_eq!(now.count(NETHER), [1, 1, 0]);
    now.end();

    for (name, answer) in [("portal-refused", Answer::Cancel), ("portal", Answer::Go)] {
        let mut scene = scene(name, answer);
        enter_end(&mut scene);
        let went = step_until(&mut scene.server, |s| {
            on(s, END, |w| w.entities().store.by_uuid(BOAT).is_some())
        });
        assert!(went, "through the portal");
        assert_eq!(scene.causes()[0], teleport_cause::END_PORTAL);
        if answer == Answer::Go {
            assert_eq!(scene.causes().len(), 1);
            assert_eq!(scene.count(END), [1, 1, 1]);
            assert!(scene.whole(END));
        } else {
            assert_eq!(scene.count(HOME), [0, 0, 1]);
            assert_eq!(scene.count(END), [1, 1, 0]);
        }
        scene.end();
    }
}

/// An End portal where the boat is.
fn enter_end(scene: &mut Scene) {
    enter_portal_at(scene, BOAT);
}

fn enter_portal_at(scene: &mut Scene, uuid: u128) {
    let at = on(&mut scene.server, HOME, |w| {
        let store = &w.entities().store;
        store.get(store.by_uuid(uuid).unwrap()).unwrap().pos()
    });
    let at = soulshale_base::BlockPos::containing(at.x, at.y, at.z);
    end_portal(&mut scene.server, at);
}

/// Vanilla loses an entity that arrives where its UUID is in use; here all stay, however
/// they go: sent by a plugin, through a portal with a rider, or through it alone.
#[test]
fn nothing_goes_where_one_of_its_uuids_is_in_use() {
    let mut scene = scene("uuid-in-use", Answer::Go);
    for world in [NETHER, END] {
        on(&mut scene.server, world, |w| {
            let at = soulshale_base::Vec3::new(8.5, 100.0, 8.5);
            w.level_mut()
                .load_chunk(soulshale_base::ChunkPos::new(0, 0));
            load(
                w.level_mut(),
                PIG,
                "pig",
                at,
                "NoAI:1b,PersistenceRequired:1b",
            );
        });
        // Its chunk stays loaded.
        let name = scene.server.global.world.dimensions.clone();
        let name = name.name(world).unwrap();
        let line = format!("execute in {name} run forceload add 8 8");
        scene.server.run_console_command(&line);
    }
    let to = scene.far(NETHER);
    assert_eq!(scene.send(BOAT, to), Ok(()));
    scene.settle();
    scene.assert_home();
    assert_eq!(scene.causes(), [0; 0]);
    let mut worlds = lent::LentWorlds::new(&mut scene.server);
    worlds.lend();
    assert_eq!(worlds.move_entity_now(BOAT, &to, 0), Err(status::DENIED));
    drop(worlds);
    scene.assert_home();

    enter_end(&mut scene);
    let tried = |uuid| {
        move |s: &mut Server| {
            s.global.departures.count() == 0
                && on(s, HOME, |w| {
                    let entities = w.entities();
                    let id = entities.store.by_uuid(uuid)?;
                    let portals = &entities.kinds_of(id)?.portals;
                    Some(portals.get(&id)?.cooldown > 0)
                }) == Some(true)
        }
    };
    assert!(step_until(&mut scene.server, tried(BOAT)));
    scene.assert_home();
    // The pig alone.
    let line = format!("ride {THE_PIG} dismount");
    scene.server.run_console_command(&line);
    enter_portal_at(&mut scene, PIG);
    assert!(step_until(&mut scene.server, tried(PIG)));
    assert_eq!(scene.count(HOME), [1, 1, 1]);
    for world in [NETHER, END] {
        assert_eq!(scene.count(world), [0, 1, 0]);
    }
    scene.end();
}
