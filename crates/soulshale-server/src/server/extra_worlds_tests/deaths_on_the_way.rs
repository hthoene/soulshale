//! A plugin hurts or kills a player that joins, leaves, is kicked, moves, teleports or goes to
//! another world, in the event of it: its items lie on the ground once, and its saved data has
//! none of them. The same for a player near a hopper, a piston or another block of an event.

#[allow(
    clippy::wildcard_imports,
    reason = "the handlers and types of the parent module"
)]
use super::*;
use soulshale_protocol::packets::play::serverbound::{Interact, MoveFlags, MovePlayerPos};
use soulshale_protocol::types::LpVec3;

/// The event in which the plugin strikes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    Leave,
    Kick,
    Join,
    ChangeWorld,
    Teleport,
    TeleportAway,
    Move,
    Portal,
    /// A hopper takes an item from the chest above it.
    Hopper,
    /// With `keep_inventory`.
    HopperKeep,
    /// The player holds a totem.
    HopperTotem,
    /// The plugin cancels the death.
    HopperCancel,
    Piston,
    Redstone,
    Note,
    Border,
    /// It swaps its hands.
    Swap,
    /// It puts one of its diamonds into an item frame.
    Frame,
    /// A pig spawns.
    Spawn,
    /// A snowball hits the ground.
    Hit,
}

/// How it does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Blow {
    Damage,
    Zero,
    /// It writes a slot, then hits.
    AfterWrite,
}

/// The next blow.
static NEXT: Mutex<Option<(When, u128, Blow)>> = Mutex::new(None);

/// Whether the player still had its items after the blow.
static LATE: AtomicBool = AtomicBool::new(false);

fn strike(ctx: &Ctx<'_>, when: &[When], of: Option<Uuid>) -> soulshale_plugin::Result<()> {
    let next = (NEXT.lock().unwrap())
        .take_if(|(at, who, ..)| when.contains(at) && of.is_none_or(|of| of.to_u128() == *who));
    let Some((_, who, blow)) = next else {
        return Ok(());
    };
    let player = ctx.entity(Uuid::from_u128(who));
    if blow == Blow::AfterWrite {
        let diamonds = player.slot("container.1")?;
        player.set_slot("container.1", &empty())?;
        player.set_slot("container.6", &diamonds)?;
    }
    if blow == Blow::Zero {
        player.set_health(0.0)?;
    } else {
        player.damage(1000.0, &Damage::generic())?;
    }
    for slot in ["container.0", "container.1", "container.6"] {
        if !player.slot(slot)?.is_empty() {
            LATE.store(true, Ordering::Relaxed);
        }
    }
    Ok(())
}

struct Striker;

impl ConcurrentPlugin for Striker {
    fn load(load: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        use When::{
            Border, ChangeWorld, Frame, Hit, Hopper, HopperCancel, HopperKeep, HopperTotem, Join,
            Kick, Leave, Move, Note, Piston, Portal, Redstone, Spawn, Swap, Teleport, TeleportAway,
        };
        load.on::<event::PlayerLeave>()
            .handle(|_, ctx, e| strike(ctx, &[Leave], Some(e.player())))?;
        load.on::<event::PlayerKick>()
            .handle(|_, ctx, e| strike(ctx, &[Kick], Some(e.player())))?;
        load.on::<event::PlayerJoin>()
            .handle(|_, ctx, e| strike(ctx, &[Join], Some(e.player())))?;
        load.on::<event::PlayerChangeWorld>()
            .handle(|_, ctx, e| strike(ctx, &[ChangeWorld], Some(e.player())))?;
        load.on::<event::PlayerTeleport>()
            .handle(|_, ctx, e| strike(ctx, &[Teleport, TeleportAway], Some(e.player())))?;
        load.on::<event::PlayerMove>()
            .handle(|_, ctx, e| strike(ctx, &[Move], Some(e.player())))?;
        load.on::<event::EntityPortal>()
            .handle(|_, ctx, e| strike(ctx, &[Portal], Some(e.entity())))?;
        load.on::<event::InventoryMoveItem>().handle(|_, ctx, _| {
            strike(ctx, &[Hopper, HopperKeep, HopperTotem, HopperCancel], None)
        })?;
        load.on::<event::PlayerDeath>()
            .nested()
            .handle(|_, _, event| {
                let revived = (REVIVED.lock().unwrap()).take_if(|p| *p == event.player());
                if revived.is_some() {
                    event.cancel();
                }
                Ok(())
            })?;
        load.on::<event::BlockPiston>()
            .handle(|_, ctx, _| strike(ctx, &[Piston], None))?;
        load.on::<event::BlockRedstone>()
            .handle(|_, ctx, _| strike(ctx, &[Redstone], None))?;
        load.on::<event::NotePlay>()
            .handle(|_, ctx, _| strike(ctx, &[Note], None))?;
        load.on::<event::BorderSizeChange>()
            .handle(|_, ctx, _| strike(ctx, &[Border], None))?;
        load.on::<event::PlayerSwapHands>()
            .handle(|_, ctx, _| strike(ctx, &[Swap], None))?;
        load.on::<event::PlayerItemFrameChange>()
            .handle(|_, ctx, _| strike(ctx, &[Frame], None))?;
        load.on::<event::EntitySpawn>()
            .handle(|_, ctx, _| strike(ctx, &[Spawn], None))?;
        load.on::<event::ProjectileHit>()
            .handle(|_, ctx, _| strike(ctx, &[Hit], None))?;
        Ok(Self)
    }
}

extern "C" fn striker() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Striker>>()
}

/// Ticks until nobody is on the server and all are saved.
fn wait_until_gone(server: &mut Server) {
    let deadline = Instant::now() + WAIT;
    while server.global.roster.players.count() > 0 && Instant::now() < deadline {
        server.step_once();
    }
}

/// Ticks until the player is in one of the worlds.
fn wait_until_here(server: &mut Server, uuid: u128) {
    let deadline = Instant::now() + WAIT;
    let worlds = [WorldId(0), OTHER_WORLD];
    while !worlds.iter().any(|&w| server.holds_player(w, uuid)) {
        assert!(Instant::now() < deadline, "{uuid:x} is in a world");
        server.step_once();
    }
}

/// The player joins again with what the server saved of it.
fn rejoin(server: &mut Server, uuid: u128) -> InboundSender {
    let saved = (server.player_store.load(uuid)).expect("its data reads");
    server.join_saved(&format!("P{uuid}"), uuid, None, 2, saved, None)
}

fn ready(server: &mut Server, uuid: u128) {
    on(server, WorldId(0), |w| {
        let entities = w.entities_mut();
        let id = entities.player_by_uuid(uuid).unwrap();
        let p = entities.player_mut(id).unwrap();
        p.inventory.items[1] = Item::new(DIAMOND.0, 10);
        p.survival.damage_cooldown = 0;
        p.survival.abilities.invulnerable = false;
        p.connection.movement.mark_client_loaded();
    });
}

/// An item frame before the player, which holds its diamonds: its network id.
fn framed(server: &mut Server, uuid: u128) -> i32 {
    server.run_console_command("setblock 8 101 10 stone");
    server.run_console_command("summon item_frame 8 101 9 {Facing:2b}");
    server.step_once();
    on(server, WorldId(0), |w| {
        let entities = w.entities_mut();
        let id = entities.player_by_uuid(uuid).unwrap();
        let inventory = &mut entities.player_mut(id).unwrap().inventory;
        inventory.items.swap(0, 1);
        let frame = soulshale_data::entity::ids::ITEM_FRAME;
        let ids: Vec<_> = entities.store.ids().collect();
        (ids.into_iter())
            .filter_map(|id| entities.store.get(id))
            .find(|e| e.kind() == frame)
            .map(|e| e.network_id().0)
            .expect("the frame is there")
    })
}

/// What is wrong after `blow` in the event of `when`.
fn blow(server: &mut Server, uuid: u128, when: When, blow: Blow) -> Option<String> {
    let mut inbound = Some(join(server, uuid, [8.5, 100.0, 8.5]));
    ready(server, uuid);
    if when == When::Join {
        inbound = None;
        wait_until_gone(server);
    }
    let frame = (when == When::Frame).then(|| framed(server, uuid));
    LATE.store(false, Ordering::Relaxed);
    *NEXT.lock().unwrap() = Some((when, uuid, blow));
    match when {
        When::Leave => inbound = None,
        When::Kick => server.run_console_command(&format!("kick P{uuid}")),
        When::Join => inbound = Some(rejoin(server, uuid)),
        When::ChangeWorld | When::TeleportAway => {
            server
                .run_console_command(&format!("execute in the_nether run tp P{uuid} 8.5 100 8.5"));
        }
        When::Teleport => server.run_console_command(&format!("tp P{uuid} 9.5 100 8.5")),
        When::Move => {
            let packet = MovePlayerPos {
                x: 8.7,
                y: 100.0,
                z: 8.5,
                flags: MoveFlags {
                    on_ground: true,
                    horizontal_collision: false,
                },
            };
            send(
                inbound.as_ref().unwrap(),
                ServerboundPlay::MovePlayerPos(packet),
            );
        }
        When::Portal => server.run_console_command("setblock 8 100 8 end_portal"),
        When::Hopper | When::HopperKeep | When::HopperTotem | When::HopperCancel => {
            match when {
                When::HopperKeep => server.run_console_command("gamerule keep_inventory true"),
                When::HopperTotem => on(server, WorldId(0), |w| {
                    let entities = w.entities_mut();
                    let id = entities.player_by_uuid(uuid).unwrap();
                    let inventory = &mut entities.player_mut(id).unwrap().inventory;
                    inventory.set(
                        soulshale_game::inventory::OFFHAND,
                        Item::new(TOTEM_OF_UNDYING.0, 1),
                    );
                }),
                When::HopperCancel => {
                    *REVIVED.lock().unwrap() = Some(Uuid::from_u128(uuid));
                }
                _ => {}
            }
            server.run_console_command("setblock 4 100 4 hopper");
            server.run_console_command("setblock 4 101 4 chest{Items:[{Slot:0b,id:dirt}]}");
        }
        When::Piston => {
            server.run_console_command("setblock 4 100 4 piston[facing=up]");
            server.run_console_command("setblock 5 100 4 redstone_block");
        }
        When::Redstone => {
            server.run_console_command("setblock 4 100 4 redstone_wire");
            server.run_console_command("setblock 5 100 4 redstone_block");
        }
        When::Note => {
            server.run_console_command("setblock 4 100 4 note_block");
            server.run_console_command("setblock 5 100 4 redstone_block");
        }
        When::Border => server.run_console_command("worldborder set 1000"),
        When::Swap => {
            let packet = PlayerActionPacket {
                action: DigAction::SwapItemWithOffhand,
                pos: soulshale_base::BlockPos::new(0, 0, 0),
                direction: 0,
                sequence: 0,
            };
            send(
                inbound.as_ref().unwrap(),
                ServerboundPlay::PlayerAction(packet),
            );
        }
        When::Frame => {
            let packet = Interact {
                entity_id: frame.unwrap(),
                hand: Hand::MainHand,
                location: LpVec3(soulshale_protocol::types::Vec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                }),
                using_secondary_action: false,
            };
            send(inbound.as_ref().unwrap(), ServerboundPlay::Interact(packet));
        }
        When::Spawn => server.run_console_command("summon pig 4 100 4"),
        When::Hit => server.run_console_command("summon snowball 4 101 4"),
    }
    let deadline = Instant::now() + WAIT / 4;
    while NEXT.lock().unwrap().is_some() && Instant::now() < deadline {
        server.step_once();
    }
    let came = NEXT.lock().unwrap().take().is_none();
    for _ in 0..5 {
        server.step_once();
    }
    drop(inbound);
    wait_until_gone(server);
    if when == When::Frame {
        // It drops what is in it.
        server.run_console_command("kill @e[type=item_frame]");
        server.step_once();
    }
    let ground = count(server, DIAMOND.0);
    let again = rejoin(server, uuid);
    wait_until_here(server, uuid);
    let all = count(server, DIAMOND.0);
    drop(again);
    wait_until_gone(server);
    for line in [
        "kill @e[type=!player,type=!item]",
        "gamerule keep_inventory false",
        "fill 4 100 4 5 102 4 air",
        "setblock 8 101 10 air",
        "setblock 8 100 8 air",
        "worldborder set 59999968",
    ] {
        server.run_console_command(line);
    }
    clear(server);
    server.step_once();
    let late = LATE.load(Ordering::Relaxed);
    let right = expected(when, blow);
    let is = (came, ground, all, late);
    (is != right).then(|| {
        format!("{when:?} {blow:?}: (came, on the ground, with the player too, late) {is:?}, not {right:?}")
    })
}

/// Whether the event came, the items on the ground after the player left, these and the ones it has
/// after joining again, and whether the plugin still found them after the blow.
fn expected(when: When, blow: Blow) -> (bool, i32, i32, bool) {
    match when {
        // Nothing hurts a player whose client loads the world, only `set_health` kills it.
        When::Join | When::ChangeWorld if blow != Blow::Zero => (true, 0, 10, true),
        // The player keeps its items, or lives. A totem does not save it from `set_health(0)`.
        When::HopperKeep | When::HopperCancel => (true, 0, 10, true),
        When::HopperTotem if blow != Blow::Zero => (true, 0, 10, true),
        _ => (true, 10, 10, false),
    }
}

#[test]
fn a_player_killed_on_its_way_drops_its_items_once() {
    if !own_process::is_own(
        module_path!(),
        "a_player_killed_on_its_way_drops_its_items_once",
    ) {
        return;
    }
    let (dir, mut server) = start_server_with("killed-on-its-way", striker);
    let mut wrong = Vec::new();
    let mut uuid = 0x5000;
    for when in [
        When::Leave,
        When::Kick,
        When::Join,
        When::ChangeWorld,
        When::Teleport,
        When::TeleportAway,
        When::Move,
        When::Portal,
        When::Hopper,
        When::HopperKeep,
        When::HopperTotem,
        When::HopperCancel,
        When::Piston,
        When::Redstone,
        When::Note,
        When::Border,
        When::Swap,
        When::Frame,
        When::Spawn,
        When::Hit,
    ] {
        for how in [Blow::Damage, Blow::Zero, Blow::AfterWrite] {
            wrong.extend(blow(&mut server, uuid, when, how));
            uuid += 1;
        }
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
