//! What plugins see of a player in its own events as on Paper: attacks and arm swings in the
//! client's order, the item in use while it moves, the parrot they let go in an attack, and the effects it died with when it
//! respawns.

use soulshale_plugin::Action;
use soulshale_protocol::packets::play::serverbound::{MoveFlags, MovePlayerRot, Punch};

#[allow(
    clippy::wildcard_imports,
    reason = "the handlers and types of the parent module"
)]
use super::*;

const PARROT: u128 = 0x3_0000;
const OWNER: u128 = 0x3114;

static LOGS_MOVES: AtomicBool = AtomicBool::new(false);
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// The event in which the next plugin call lets the parrot go or puts it back.
static RELEASES: Mutex<&str> = Mutex::new("");
static SEATS: Mutex<&str> = Mutex::new("");
static REFUSES: AtomicBool = AtomicBool::new(false);
static REFUSES_HITS: AtomicBool = AtomicBool::new(false);

fn log(line: String) {
    LOG.lock().unwrap().push(line);
}

/// Lets go what sits on the owner's shoulders, or puts the parrot there, once it is asked for
/// in the event `at`.
fn act(ctx: &Ctx<'_>, at: &str) -> soulshale_plugin::Result<()> {
    let asked = |what: &Mutex<&str>| *what.lock().unwrap() == at;
    let owner = ctx.entity(Uuid::from_u128(OWNER));
    if asked(&SEATS) {
        *SEATS.lock().unwrap() = "";
        let put = Action::set_shoulder().arg(0);
        owner.act(&put.target(Uuid::from_u128(PARROT)))?;
    }
    if asked(&RELEASES) {
        *RELEASES.lock().unwrap() = "";
        // Nothing sits on the right one.
        for shoulder in [0, 1] {
            let Value::Uuid(u) = owner.act(&Action::release_shoulder().arg(shoulder))? else {
                panic!("no UUID");
            };
            log(format!("released {:x}", u.to_u128()));
        }
    }
    Ok(())
}

struct Watcher;

impl ConcurrentPlugin for Watcher {
    fn load(load: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        load.on::<event::EntityDamage>()
            .nested()
            .handle(|_, ctx, e| {
                if e.entity().to_u128() == OWNER {
                    if REFUSES_HITS.load(Ordering::Relaxed) {
                        log("hit refused".to_owned());
                        e.cancel();
                    }
                    return Ok(());
                }
                log(format!("hit {}", e.entity().to_u128() - PIG));
                act(ctx, "hit")
            })?;
        load.on::<event::PlayerAttackEntity>()
            .handle(|_, ctx, _| act(ctx, "attack"))?;
        load.on::<event::PlayerArmSwing>().handle(|_, ctx, _| {
            log("swing".to_owned());
            act(ctx, "swing")
        })?;
        load.on::<event::PlayerMove>().handle(|_, ctx, e| {
            if LOGS_MOVES.load(Ordering::Relaxed) {
                let hand = ctx.entity(e.player()).item_use_hand()?;
                log(format!("moves, hand {hand}"));
            }
            Ok(())
        })?;
        load.on::<event::EntitySpawn>().nested().handle(|_, _, e| {
            if e.entity().to_u128() == PARROT {
                log(format!("spawn {} {:x}", e.reason(), e.parent().to_u128()));
                if REFUSES.load(Ordering::Relaxed) {
                    e.cancel();
                }
            }
            Ok(())
        })?;
        load.on::<event::PlayerRespawnLocation>()
            .handle(|_, ctx, e| {
                let effects = ctx.entity(e.player()).effects()?;
                log(format!("respawns with {}", effects.len()));
                Ok(())
            })?;
        Ok(Self)
    }
}

extern "C" fn watcher() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Watcher>>()
}

/// Whether the parrot sits on the owner's left shoulder, and how many of it are in the world.
fn parrot(server: &mut Server) -> (bool, usize) {
    on(server, WorldId(0), |w| {
        let entities = w.entities();
        let id = entities.player_by_uuid(OWNER).unwrap();
        let sits = !entities
            .player(id)
            .unwrap()
            .survival
            .shoulders
            .left
            .is_empty();
        (sits, in_world(entities))
    })
}

fn in_world(entities: &soulshale_game::entities::Entities) -> usize {
    let store = &entities.store;
    let kinds = store.ids().filter_map(|id| Some(store.get(id)?.kind()));
    kinds
        .filter(|&k| k == soulshale_data::entity::ids::PARROT)
        .count()
}

/// Puts the parrot, which is in no world, on the owner's left shoulder.
fn seat(server: &mut Server) {
    on(server, WorldId(0), |w| {
        let entities = w.entities_mut();
        let id = entities.player_by_uuid(OWNER).unwrap();
        let parrot = "{id:\"minecraft:parrot\",NoAI:1b,Pos:[0d,0d,0d]}";
        let parrot = soulshale_nbt::snbt::parse_compound(parrot).unwrap();
        entities.player_mut(id).unwrap().survival.shoulders.left =
            parrot.with("UUID", soulshale_nbt::Tag::uuid(PARROT));
    });
}

#[test]
fn a_players_own_events_tell_what_paper_tells() {
    if !own_process::is_own(module_path!(), "a_players_own_events_tell_what_paper_tells") {
        return;
    }
    let (dir, mut server) = start("differences-in-events", "");
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"watcher\"\nname = \"watcher\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"watcher\"\n";
    host.load_linked(manifest, watcher)
        .expect("the plugin loads");
    host.enable_linked("watcher", &mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    server.run_console_command("gamerule spawn_mobs false");
    let inbound = join(&mut server, OWNER, [8.5, 100.0, 8.5]);
    server.run_console_command("fill 4 99 4 12 99 12 stone");
    let network = on(&mut server, WorldId(0), |w| {
        let level = w.level_mut();
        let pigs = [(9.6, PIG), (10.4, PIG + 1)].map(|(at, uuid)| {
            let pig = format!("{{id:\"minecraft:pig\",NoAI:1b,Pos:[{at}d,100d,9.5d]}}");
            let pig = soulshale_nbt::snbt::parse_compound(&pig).unwrap();
            assert!(level.load_entity(pig.with("UUID", soulshale_nbt::Tag::uuid(uuid))));
            let id = level.entities.store.by_uuid(uuid).unwrap();
            level.entities.store.get(id).unwrap().network_id().0
        });
        let id = level.entities.player_by_uuid(OWNER).unwrap();
        let player = level.entities.player_mut(id).unwrap();
        player.connection.movement.mark_client_loaded();
        pigs
    });
    let attack = |entity_id| send(&inbound, ServerboundPlay::Attack(Attack { entity_id }));
    let logged = || std::mem::take(&mut *LOG.lock().unwrap());

    logged();
    for entity_id in network {
        attack(entity_id);
        send(&inbound, ServerboundPlay::Punch(Punch));
    }
    server.step_once();
    assert_eq!(logged(), ["hit 0", "swing", "hit 1", "swing"]);

    // A move after the start or the end of an item use, in the same tick, knows of it.
    server.run_console_command("item replace entity @a weapon.mainhand with shield");
    server.step_once();
    LOGS_MOVES.store(true, Ordering::Relaxed);
    let turn = |y_rot| {
        let flags = MoveFlags::default();
        let (x_rot, turn) = (0.0, ServerboundPlay::MovePlayerRot);
        send(
            &inbound,
            turn(MovePlayerRot {
                y_rot,
                x_rot,
                flags,
            }),
        );
    };
    turn(10.0);
    send(&inbound, ServerboundPlay::UseItem(use_held(1)));
    turn(20.0);
    let release = PlayerActionPacket {
        action: DigAction::ReleaseUseItem,
        pos: soulshale_base::BlockPos::new(0, 0, 0),
        direction: 0,
        sequence: 0,
    };
    send(&inbound, ServerboundPlay::PlayerAction(release));
    turn(30.0);
    server.step_once();
    LOGS_MOVES.store(false, Ordering::Relaxed);
    assert_eq!(
        logged(),
        ["moves, hand -1", "moves, hand 0", "moves, hand -1"]
    );

    // In the events of the hit and the swing the spawn is done and its refusal known; before the
    // attack it comes right after the event. A refused one keeps the parrot where it is.
    for (at, refused) in ["hit", "swing", "attack"]
        .into_iter()
        .flat_map(|at| [(at, true), (at, false)])
    {
        server.run_console_command("kill @e[type=parrot]");
        for _ in 0..30 {
            server.step_once();
        }
        seat(&mut server);
        assert_eq!(parrot(&mut server), (true, 0));
        logged();
        REFUSES.store(refused, Ordering::Relaxed);
        *RELEASES.lock().unwrap() = at;
        if at == "swing" {
            send(&inbound, ServerboundPlay::Punch(Punch));
        } else {
            attack(network[0]);
        }
        server.step_once();
        server.step_once();
        let what = format!("{at}, refused: {refused}");
        let known = refused && at != "attack";
        let answer = if known {
            "released 0"
        } else {
            "released 30000"
        };
        let mut lines = logged();
        lines.retain(|l| l.starts_with("released"));
        assert_eq!(lines, [answer, "released 0"], "{what}");
        let after = if refused { (true, 0) } else { (false, 1) };
        assert_eq!(parrot(&mut server), after, "{what}");
    }

    // Put back before an attack, it is neither lost nor there twice.
    *SEATS.lock().unwrap() = "attack";
    attack(network[0]);
    server.step_once();
    server.step_once();
    assert_eq!(parrot(&mut server), (true, 0));
    logged();

    server.run_console_command("effect give @a speed 100 1");
    let effects = |server: &mut Server| {
        on(server, WorldId(0), |w| {
            let id = w.entities().player_by_uuid(OWNER)?;
            let survival = &w.entities().player(id)?.survival;
            (!survival.is_dead_or_dying()).then(|| !survival.effects.is_empty())
        })
    };
    assert_eq!(effects(&mut server), Some(true));
    on(&mut server, WorldId(0), |w| {
        let id = w.entities().player_by_uuid(OWNER).unwrap();
        w.entities_mut().player_mut(id).unwrap().survival.health = 0.0;
        w.players.request_respawn(id, true);
    });
    let deadline = Instant::now() + WAIT;
    while effects(&mut server).is_none() && Instant::now() < deadline {
        server.step_once();
    }
    assert_eq!(effects(&mut server), Some(false));
    assert_eq!(logged(), ["respawns with 1"]);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// The game itself lets the parrot go (a hit, a death, a fall): plugins hear its spawn, and
/// whatever they answer it is on the shoulder or in the world, once, also when the player dies or
/// leaves in the same tick.
#[test]
fn a_parrot_that_leaves_the_shoulder_is_neither_lost_nor_doubled() {
    if !own_process::is_own(
        module_path!(),
        "a_parrot_that_leaves_the_shoulder_is_neither_lost_nor_doubled",
    ) {
        return;
    }
    let (dir, mut server) = start("shoulder-spawns", "");
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"watcher\"\nname = \"watcher\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"watcher\"\n";
    host.load_linked(manifest, watcher)
        .expect("the plugin loads");
    host.enable_linked("watcher", &mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    let disk = soulshale_storage::player_data::PlayerDataStore::files(
        server.global.world.level.data.dir(),
    );
    server.run_console_command("gamerule spawn_mobs false");
    let logged = || std::mem::take(&mut *LOG.lock().unwrap());
    let seated = |server: &mut Server| {
        server.run_console_command("kill @e[type=parrot]");
        for _ in 0..30 {
            server.step_once();
        }
        seat(server);
        assert_eq!(parrot(server), (true, 0));
        logged();
    };
    let spawn = format!(
        "spawn {} {OWNER:x}",
        soulshale_plugin::abi::events::spawn_reason::SHOULDER
    );
    let mut inbound = join(&mut server, OWNER, [8.5, 100.0, 8.5]);
    server.run_console_command("fill 4 99 4 12 99 12 stone");
    let loaded = |server: &mut Server| {
        on(server, WorldId(0), |w| {
            let entities = w.entities_mut();
            let id = entities.player_by_uuid(OWNER).unwrap();
            let player = entities.player_mut(id).unwrap();
            player.connection.movement.mark_client_loaded();
        });
    };
    loaded(&mut server);

    // A hit that a plugin refuses does not reach the parrot.
    seated(&mut server);
    REFUSES_HITS.store(true, Ordering::Relaxed);
    server.run_console_command("damage @p 1");
    server.step_once();
    REFUSES_HITS.store(false, Ordering::Relaxed);
    assert_eq!(logged(), ["hit refused"]);
    assert_eq!(parrot(&mut server), (true, 0));

    for refused in [true, false] {
        let after = if refused { (true, 0) } else { (false, 1) };
        for way in ["hit", "fall", "death"] {
            let what = format!("{way}, refused: {refused}");
            seated(&mut server);
            REFUSES.store(refused, Ordering::Relaxed);
            match way {
                "hit" => server.run_console_command("damage @p 1"),
                "death" => server.run_console_command("kill @a"),
                _ => on(&mut server, WorldId(0), |w| {
                    let entities = w.entities_mut();
                    let id = entities.player_by_uuid(OWNER).unwrap();
                    entities.player_mut(id).unwrap().survival.flying = true;
                }),
            }
            server.step_once();
            on(&mut server, WorldId(0), |w| {
                let entities = w.entities_mut();
                let id = entities.player_by_uuid(OWNER).unwrap();
                entities.player_mut(id).unwrap().survival.flying = false;
            });
            assert_eq!(logged().first(), Some(&spawn), "{what}");
            assert_eq!(parrot(&mut server), after, "{what}");
            if way == "death" {
                on(&mut server, WorldId(0), |w| {
                    let id = w.entities().player_by_uuid(OWNER).unwrap();
                    w.players.request_respawn(id, true);
                });
                let alive = |server: &mut Server| {
                    on(server, WorldId(0), |w| {
                        let id = w.entities().player_by_uuid(OWNER)?;
                        let survival = &w.entities().player(id)?.survival;
                        (!survival.is_dead_or_dying()).then_some(())
                    })
                };
                let deadline = Instant::now() + WAIT;
                while alive(&mut server).is_none() && Instant::now() < deadline {
                    server.step_once();
                }
                assert_eq!(parrot(&mut server), after, "{what}, respawned");
                loaded(&mut server);
            }
        }
    }

    // Its UUID is in the world already.
    seated(&mut server);
    let taken = "{id:\"minecraft:parrot\",NoAI:1b,Pos:[6.5d,100d,6.5d]}";
    let taken = soulshale_nbt::snbt::parse_compound(taken).unwrap();
    on(&mut server, WorldId(0), |w| {
        let taken = taken.with("UUID", soulshale_nbt::Tag::uuid(PARROT));
        assert!(w.level_mut().load_entity(taken));
    });
    server.run_console_command("damage @p 1");
    server.step_once();
    assert_eq!(parrot(&mut server), (true, 1));

    // The player dies and leaves in the same tick.
    for refused in [true, false] {
        seated(&mut server);
        REFUSES.store(refused, Ordering::Relaxed);
        server.run_console_command("kill @a");
        drop(inbound);
        let deadline = Instant::now() + WAIT;
        while (server.holds_player(WorldId(0), OWNER) || !server.player_store.on_disk(OWNER))
            && Instant::now() < deadline
        {
            server.step_once();
        }
        let saved = disk.load(OWNER).unwrap().unwrap().other;
        let sits = saved.get("ShoulderEntityLeft").is_some();
        assert_eq!(sits, refused, "left, refused: {refused}");
        // The parrot in the world was saved with its chunk, which this loads again.
        inbound = join(&mut server, OWNER, [8.5, 100.0, 8.5]);
        loaded(&mut server);
        for _ in 0..30 {
            server.step_once();
        }
        let there = parrot(&mut server).1;
        assert_eq!(there, usize::from(!refused), "left, refused: {refused}");
    }
    drop(inbound);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
