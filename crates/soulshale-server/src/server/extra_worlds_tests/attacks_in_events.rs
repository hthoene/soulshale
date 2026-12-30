//! Players that a plugin hurts or kills in the damage event of another entity while they attack,
//! ride, leave or have a menu open, or in an event of their own tick: whatever runs then, every item
//! stays there once, and who survives never looks empty.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use soulshale_abi::BlockPos;
use soulshale_abi::entities::prop;
use soulshale_abi::events::effect_cause;
use soulshale_abi::inventories::{Holder, holder};
use soulshale_abi::menu_targets::{MenuTarget, menu_owner};
use soulshale_data::item::ids::{
    ARROW, BOW, CARROT_ON_A_STICK, DIAMOND, DIAMOND_BOOTS, DIAMOND_CHESTPLATE, DIAMOND_HELMET,
    DIAMOND_LEGGINGS, DIAMOND_SWORD, FISHING_ROD, TOTEM_OF_UNDYING, TRIDENT,
};
use soulshale_game::hooks::{DamageReductions, DamageWorld, DamagedBy};
use soulshale_game::item::ItemStack as Item;
use soulshale_game::level::{BlockEntity, Level};
use soulshale_plugin::{
    Concurrent, ConcurrentPlugin, Ctx, Damage, Event as _, ItemStack, Load, Owner, Player, Value,
    event, raw,
};
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_protocol::packets::play::serverbound::{
    AcceptTeleportation, Attack, DigAction, Hand, PlayerActionPacket, PlayerLoaded, UseItem,
    UseItemOn,
};
use soulshale_protocol::sets::ServerboundPlay;
use soulshale_protocol::{Inbound, InboundSender};
use soulshale_world::entity::EntityId;

use super::travel::on;
use super::*;

const PIG: u128 = 0x2_0000;
const CHEST: BlockPos = BlockPos {
    x: 8,
    y: 100,
    z: 12,
};
const OTHER_WORLD: WorldId = WorldId(1);

static FAR: Mutex<Option<Location>> = Mutex::new(None);

/// The level of each player that dies with experience, and what drops for it.
const LEVELS: i32 = 5;
const DROPPED: i32 = 2 * 7 * LEVELS;

type Handler = fn(&Ctx<'_>, WorldHandle, [Uuid; 2]) -> soulshale_plugin::Result<()>;

/// What the next damage event of an entity does, with the round's two players.
static PLAN: Mutex<Option<(u128, Handler, [Uuid; 2])>> = Mutex::new(None);

/// Whose next damage event is cancelled.
static SPARED: Mutex<Option<Uuid>> = Mutex::new(None);

/// What a handler found otherwise than on Paper.
static FOUND: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Runs what is planned for an event about `entity`.
fn run_plan(ctx: &Ctx<'_>, entity: Uuid) -> soulshale_plugin::Result<()> {
    let plan = (PLAN.lock().unwrap()).take_if(|(of, ..)| *of == entity.to_u128());
    match (plan, ctx.owner()?) {
        (Some((_, handler, players)), Owner::World(world)) => handler(ctx, world, players),
        _ => Ok(()),
    }
}

struct Killer;

impl ConcurrentPlugin for Killer {
    fn load(load: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        load.on::<event::EntityDamage>()
            .nested()
            .handle(|_, ctx, event| {
                let entity = event.entity().to_u128();
                let spared = (SPARED.lock().unwrap()).take_if(|of| of.to_u128() == entity);
                if spared.is_some() {
                    event.cancel();
                }
                run_plan(ctx, event.entity())
            })?;
        load.on::<event::EntityRegainHealth>()
            .handle(|_, ctx, event| run_plan(ctx, event.entity()))?;
        load.on::<event::ItemDamage>()
            .handle(|_, ctx, event| run_plan(ctx, event.entity()))?;
        load.on::<event::EntityPickupItem>()
            .handle(|_, ctx, event| run_plan(ctx, event.entity()))?;
        load.on::<event::EntityPotionEffect>()
            .handle(|_, ctx, event| match event.cause() {
                effect_cause::EXPIRATION => run_plan(ctx, event.entity()),
                _ => Ok(()),
            })?;
        // The menus of the dead close for this listener.
        load.on::<event::InventoryClose>()
            .handle(|_, _, _| Ok(()))?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Killer>>()
}

/// Puts a copy of what is in `slot` of `player` into the chest.
fn copy(
    ctx: &Ctx<'_>,
    world: WorldHandle,
    player: Uuid,
    slot: &str,
) -> soulshale_plugin::Result<()> {
    let stack = ctx.entity(player).slot(slot)?;
    let chest = ctx.world(world).block_entity_at(CHEST);
    chest.set_contents(0, &[stack])
}

/// Puts `stack` into the chest at `slot`.
fn put(
    ctx: &Ctx<'_>,
    world: WorldHandle,
    slot: u32,
    stack: ItemStack,
) -> soulshale_plugin::Result<()> {
    let chest = ctx.world(world).block_entity_at(CHEST);
    chest.set_contents(slot, &[stack])
}

/// Kills `who`, then puts copies of all a plugin still finds on it into the chest.
fn die_and_copy_all(ctx: &Ctx<'_>, world: WorldHandle, who: Uuid) -> soulshale_plugin::Result<()> {
    ctx.entity(who).set_health(0.0)?;
    let menu = ctx.player(who).menu();
    let mut found = vec![menu.cursor()?];
    for slot in 0..36 {
        found.push(ctx.entity(who).slot(&format!("container.{slot}"))?);
    }
    for (slot, stack) in (9..).zip(found.into_iter().filter(|s| !s.is_empty())) {
        put(ctx, world, slot, stack)?;
    }
    Ok(())
}

/// The slot of an open chest menu that shows the slot 1 of its player.
const SHOWN: u32 = 27 + 27 + 1;

fn die_and_copy(ctx: &Ctx<'_>, world: WorldHandle, who: Uuid) -> soulshale_plugin::Result<()> {
    ctx.entity(who).set_health(0.0)?;
    copy(ctx, world, who, "container.1")
}

/// Notes when the living `who` does not have its diamonds where a plugin reads.
fn see_all(ctx: &Ctx<'_>, who: Uuid, when: &str) -> soulshale_plugin::Result<()> {
    let dead = ctx.entity(who).nbt()?.contains("Health:0.0f");
    let seen = ctx.entity(who).slot("container.1")?;
    let count = if seen.is_empty() { 0 } else { seen.count()? };
    if count != 10 || dead {
        let text = format!("{when}: {count} diamonds, dead: {dead}");
        FOUND.lock().unwrap().push(text);
    }
    Ok(())
}

/// Hits `who` with `amount`, which it survives, then gives it a stack and hits it again.
fn survive(ctx: &Ctx<'_>, who: Uuid, amount: f32) -> soulshale_plugin::Result<()> {
    let hit = Damage::of(soulshale_plugin::Key::of("minecraft:player_attack")?);
    ctx.entity(who).damage(amount, &hit)?;
    see_all(ctx, who, "after a hit")?;
    let gift = ItemStack::of("minecraft:emerald", 3)?;
    ctx.entity(who).set_slot("container.4", &gift)?;
    // Without the pause the second hit counts in full.
    ctx.entity(who).set(prop::NO_DAMAGE_TICKS, &Value::Int(0))?;
    let health = || Ok(ctx.entity(who).get(prop::HEALTH)?.as_f64().unwrap_or(0.0));
    let before: soulshale_plugin::Result<f64> = health();
    ctx.entity(who).damage(amount + 1.0, &hit)?;
    let lost = before? - health()?;
    if lost < 5.0 {
        let text = format!("another hit took {lost} health");
        FOUND.lock().unwrap().push(text);
    }
    see_all(ctx, who, "after another hit")?;
    if ctx.entity(who).slot("container.4")?.is_empty() {
        FOUND.lock().unwrap().push("the gift is gone".to_owned());
    }
    Ok(())
}

/// Hits `who` in its armour with what would kill it without.
fn hit_in_armour(ctx: &Ctx<'_>, who: Uuid) -> soulshale_plugin::Result<()> {
    let hit = Damage::of(soulshale_plugin::Key::of("minecraft:player_attack")?);
    ctx.entity(who).damage(20.0, &hit)?;
    see_all(ctx, who, "after a hit")
}

/// Hits `who` with what would kill it, had no plugin cancelled it.
fn cancelled_hit(ctx: &Ctx<'_>, who: Uuid) -> soulshale_plugin::Result<()> {
    *SPARED.lock().unwrap() = Some(who);
    ctx.entity(who).damage(1000.0, &Damage::generic())?;
    see_all(ctx, who, "after a cancelled hit")
}

/// Puts what `who` has in each slot there again, slot by slot.
fn write_all_again(ctx: &Ctx<'_>, who: Uuid) -> soulshale_plugin::Result<()> {
    for slot in 0..36 {
        let name = format!("container.{slot}");
        let stack = ctx.entity(who).slot(&name)?;
        ctx.entity(who).set_slot(&name, &stack)?;
    }
    Ok(())
}

/// [`write_all_again`] by one write of all slots.
fn write_at_once_again(ctx: &Ctx<'_>, who: Uuid) -> soulshale_plugin::Result<()> {
    let mut all = [soulshale_abi::item_stack::EMPTY; 46];
    raw::inventories::slots(ctx, &all_of(who), 0, &mut all)?;
    raw::inventories::set_slots(ctx, &all_of(who), 0, &all)
}

/// Wears diamond armour, which leaves a player alive that a hit would kill without.
fn in_armour(level: &mut Level, [player, _]: [EntityId; 2]) {
    let inventory = &mut level.entities.player_mut(player).unwrap().inventory;
    let armour = [
        DIAMOND_BOOTS,
        DIAMOND_LEGGINGS,
        DIAMOND_CHESTPLATE,
        DIAMOND_HELMET,
    ];
    for (slot, item) in (36..).zip(armour) {
        *inventory.get_mut(slot).unwrap() = Item::new(item.0, 1);
    }
}

/// What hurts the entity whose event the handler answers, or which event of the first player's own
/// tick it answers.
#[derive(Clone, Copy, PartialEq)]
enum How {
    /// The pig burns in its own tick.
    Burn,
    /// The first player attacks the pig.
    Attack,
    /// The first player attacks another pig; the sword sweeps the pig.
    Sweep,
    /// The first player attacks the second, whose armour hurts the first.
    Thorns,
    /// An explosion next to all of them.
    Explosion,
    /// The first player regains health.
    Regain,
    /// An effect of the first player ends.
    Effect,
    /// The first player picks an item up.
    Pickup,
    /// The sword of the first player wears by its attack.
    Wear,
    /// The sword of the first player wears by a block it breaks.
    Dig,
    /// The bow of the first player wears by a shot.
    Shoot,
    /// The trident of the first player wears by its throw.
    Throw,
    /// The fishing rod of the first player wears as it reels in.
    Reel,
    /// The carrot on a stick of the first player wears as it steers the pig.
    Boost,
}

impl How {
    /// Whether the event is one of the first player's own.
    fn is_own(self) -> bool {
        !matches!(self, How::Burn | How::Attack | How::Sweep | How::Explosion)
    }

    /// The item the first player uses for it instead of its sword.
    fn tool(self) -> Option<u16> {
        match self {
            How::Shoot => Some(BOW.0),
            How::Throw => Some(TRIDENT.0),
            How::Reel => Some(FISHING_ROD.0),
            How::Boost => Some(CARROT_ON_A_STICK.0),
            _ => None,
        }
    }
}

struct Case {
    name: &'static str,
    how: How,
    setup: fn(&mut Level, [EntityId; 2]),
    handler: Handler,
    /// Whether the players are dead afterwards.
    dead: [bool; 2],
}

fn empty() -> ItemStack {
    ItemStack::from_handle(soulshale_abi::item_stack::EMPTY)
}

/// A place in the other world.
fn far() -> Location {
    FAR.lock().unwrap().unwrap()
}

fn nothing(_: &mut Level, _: [EntityId; 2]) {}

/// All slots of a player as a holder, its cursor and its crafting grid with them.
fn all_of(player: Uuid) -> Holder {
    Holder {
        size: soulshale_abi::size_of::<Holder>(),
        kind: holder::PLAYER,
        entity: player,
        pos: CHEST,
        world: WorldHandle {
            index: 0,
            generation: 0,
        },
        container: 0,
    }
}

/// Moves the diamonds of `who` to another slot by one write of all its slots, which has to wait for
/// the whole level.
fn sort_at_once(ctx: &Ctx<'_>, who: Uuid) -> soulshale_plugin::Result<()> {
    let sword = ctx.entity(who).slot("container.0")?;
    let diamonds = ctx.entity(who).slot("container.1")?;
    let mut all = [soulshale_abi::item_stack::EMPTY; 46];
    (all[0], all[5]) = (sword.handle(), diamonds.handle());
    raw::inventories::set_slots(ctx, &all_of(who), 0, &all)
}

/// Copies what reads by any name find on the dead `who` into the chest, and then gives it a stack.
fn copy_all_ways(ctx: &Ctx<'_>, world: WorldHandle, who: Uuid) -> soulshale_plugin::Result<()> {
    let mut found = [soulshale_abi::item_stack::EMPTY; 46];
    raw::inventories::slots(ctx, &all_of(who), 0, &mut found)?;
    for (slot, handle) in (0..).zip(found) {
        let stack = ItemStack::from_handle(handle);
        if !stack.is_empty() {
            put(ctx, world, slot, stack)?;
        }
    }
    // The recipes it knows name diamonds too.
    if ctx.entity(who).nbt()?.contains("id:\"minecraft:diamond") {
        put(ctx, world, 8, ItemStack::of("minecraft:diamond", 1)?)?;
    }
    copy(ctx, world, who, "player.cursor")?;
    die_and_copy_all(ctx, world, who)?;
    let gift = ItemStack::of("minecraft:emerald", 3)?;
    ctx.entity(who).set_slot("container.4", &gift)?;
    assert!(!ctx.entity(who).slot("container.4")?.is_empty());
    Ok(())
}

/// Kills `who`, then [`copy_all_ways`].
fn copy_all_ways_dead(
    ctx: &Ctx<'_>,
    world: WorldHandle,
    who: Uuid,
) -> soulshale_plugin::Result<()> {
    ctx.entity(who).set_health(0.0)?;
    copy_all_ways(ctx, world, who)
}

/// How deep the hurts of [`nest`] are.
static DEPTH: AtomicU32 = AtomicU32::new(1);

/// Hurts the first player in its own damage event as deep as calls into plugins nest, then kills
/// it there.
fn nest(ctx: &Ctx<'_>, world: WorldHandle, [a, b]: [Uuid; 2]) -> soulshale_plugin::Result<()> {
    if DEPTH.fetch_add(1, Ordering::Relaxed) < soulshale_abi::limits::MAX_CALL_DEPTH {
        *PLAN.lock().unwrap() = Some((a.to_u128(), nest, [a, b]));
        ctx.entity(a).damage(0.01, &Damage::generic())?;
        return Ok(());
    }
    die_and_copy_all(ctx, world, a)
}

/// Holds the diamonds on the cursor.
fn on_cursor(level: &mut Level, [player, _]: [EntityId; 2]) {
    let inventory = &mut level.entities.player_mut(player).unwrap().inventory;
    let diamonds = std::mem::take(&mut inventory.items[1]);
    *inventory.carried_mut() = diamonds;
}

const CASES: &[Case] = &[
    Case {
        name: "the attacker dies",
        how: How::Attack,
        setup: nothing,
        handler: |ctx, world, [a, _]| die_and_copy(ctx, world, a),
        dead: [true, false],
    },
    Case {
        name: "another player dies of an attack",
        how: How::Attack,
        setup: nothing,
        handler: |ctx, world, [_, b]| die_and_copy(ctx, world, b),
        dead: [false, true],
    },
    Case {
        name: "both die of an attack",
        how: How::Attack,
        setup: nothing,
        handler: |ctx, world, [a, b]| {
            die_and_copy(ctx, world, b)?;
            die_and_copy(ctx, world, a)
        },
        dead: [true, true],
    },
    Case {
        name: "the attacker dies in its sweep",
        how: How::Sweep,
        setup: nothing,
        handler: |ctx, world, [a, _]| die_and_copy(ctx, world, a),
        dead: [true, false],
    },
    Case {
        name: "both die by thorns",
        how: How::Thorns,
        setup: nothing,
        handler: |ctx, world, [a, b]| {
            die_and_copy(ctx, world, b)?;
            die_and_copy(ctx, world, a)
        },
        dead: [true, true],
    },
    Case {
        name: "both die in an explosion",
        how: How::Explosion,
        setup: nothing,
        handler: |ctx, world, [a, b]| {
            die_and_copy(ctx, world, b)?;
            die_and_copy(ctx, world, a)
        },
        dead: [true, true],
    },
    Case {
        name: "with a stack on the cursor and no menu",
        how: How::Burn,
        setup: on_cursor,
        handler: |ctx, _, [a, _]| ctx.entity(a).set_health(0.0),
        dead: [true, false],
    },
    Case {
        name: "with a stack on the cursor of a chest, only killed",
        how: How::Burn,
        setup: on_cursor,
        handler: |ctx, _, [a, _]| ctx.entity(a).set_health(0.0),
        dead: [true, false],
    },
    Case {
        name: "with a stack on the cursor of a chest",
        how: How::Burn,
        setup: on_cursor,
        handler: |ctx, world, [a, _]| {
            ctx.entity(a).set_health(0.0)?;
            copy(ctx, world, a, "player.cursor")
        },
        dead: [true, false],
    },
    Case {
        name: "with a stack on the cursor of a chest, after a teleport to another world",
        how: How::Burn,
        setup: on_cursor,
        handler: |ctx, world, [a, _]| {
            ctx.entity(a).teleport(&far())?;
            ctx.entity(a).set_health(0.0)?;
            copy(ctx, world, a, "player.cursor")
        },
        dead: [true, false],
    },
    Case {
        name: "keeps its inventory",
        how: How::Attack,
        setup: nothing,
        handler: |ctx, _, [a, b]| {
            ctx.entity(a).set_health(0.0)?;
            ctx.entity(b).set_health(0.0)?;
            assert!(!ctx.entity(a).slot("container.1")?.is_empty());
            Ok(())
        },
        dead: [true, true],
    },
    Case {
        name: "with experience",
        how: How::Attack,
        setup: |level, [a, b]| {
            for id in [a, b] {
                let survival = &mut level.entities.player_mut(id).unwrap().survival;
                survival.xp.level = LEVELS;
            }
        },
        handler: |ctx, world, [a, b]| {
            die_and_copy(ctx, world, b)?;
            die_and_copy(ctx, world, b)?;
            die_and_copy(ctx, world, a)
        },
        dead: [true, true],
    },
    Case {
        name: "and leaves",
        how: How::Burn,
        setup: on_cursor,
        handler: |ctx, world, [a, b]| {
            ctx.entity(a).set_health(0.0)?;
            copy(ctx, world, a, "player.cursor")?;
            Player::new(a).kick("out")?;
            Player::new(b).kick("out")?;
            die_and_copy(ctx, world, b)
        },
        dead: [true, true],
    },
    Case {
        name: "riding",
        how: How::Burn,
        setup: |level, [a, b]| {
            let pig = level.entities.store.by_uuid(PIG).unwrap();
            level.entities.add_passenger(a, pig, true);
            level.entities.add_passenger(b, pig, false);
        },
        handler: |ctx, world, [a, b]| {
            die_and_copy(ctx, world, a)?;
            die_and_copy(ctx, world, b)
        },
        dead: [true, true],
    },
    Case {
        name: "with the cursor of a chest moved into it before",
        how: How::Burn,
        setup: on_cursor,
        handler: |ctx, world, [a, _]| {
            let menu = ctx.player(a).menu();
            put(ctx, world, 0, menu.cursor()?)?;
            menu.set_cursor(&empty())?;
            die_and_copy_all(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "with the cursor of a chest moved into a slot before",
        how: How::Burn,
        setup: on_cursor,
        handler: |ctx, world, [a, _]| {
            let menu = ctx.player(a).menu();
            menu.set_slot(SHOWN, &menu.cursor()?)?;
            menu.set_cursor(&empty())?;
            die_and_copy_all(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "with a slot moved to the cursor of a chest before",
        how: How::Burn,
        setup: on_cursor,
        handler: |ctx, world, [a, _]| {
            // First back into the slot, then on the cursor again.
            let menu = ctx.player(a).menu();
            let diamonds = menu.cursor()?;
            menu.set_cursor(&empty())?;
            ctx.entity(a).set_slot("container.1", &diamonds)?;
            ctx.entity(a).set_slot("container.1", &empty())?;
            menu.set_cursor(&diamonds)?;
            die_and_copy_all(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "with the cursor moved without a menu before",
        how: How::Burn,
        setup: on_cursor,
        handler: |ctx, world, [a, _]| {
            let menu = ctx.player(a).menu();
            put(ctx, world, 0, menu.cursor()?)?;
            menu.set_cursor(&empty())?;
            die_and_copy_all(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "with the cursor of a chest changed by damage and a teleport before",
        how: How::Burn,
        setup: on_cursor,
        handler: |ctx, world, [a, _]| {
            let menu = ctx.player(a).menu();
            put(ctx, world, 0, menu.cursor()?)?;
            menu.set_cursor(&empty())?;
            ctx.entity(a).teleport(&far())?;
            assert!(ctx.entity(a).damage(1000.0, &Damage::generic())?);
            die_and_copy_all(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "in a menu of another world",
        how: How::Burn,
        setup: nothing,
        handler: |ctx, world, [a, _]| die_and_copy_all(ctx, world, a),
        dead: [true, false],
    },
    Case {
        name: "in a menu of another world, its cursor moved before",
        how: How::Burn,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            let menu = ctx.player(a).menu();
            put(ctx, world, 0, menu.cursor()?)?;
            menu.set_cursor(&empty())?;
            die_and_copy_all(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "a totem saves",
        how: How::Burn,
        setup: |level, [a, _]| {
            let inventory = &mut level.entities.player_mut(a).unwrap().inventory;
            inventory.offhand = Item::new(TOTEM_OF_UNDYING.0, 1);
        },
        handler: |ctx, world, [a, _]| {
            assert!(ctx.entity(a).damage(1000.0, &Damage::generic())?);
            copy(ctx, world, a, "weapon.offhand")
        },
        dead: [false, false],
    },
    Case {
        name: "twice",
        how: How::Burn,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            die_and_copy(ctx, world, a)?;
            die_and_copy(ctx, world, a)?;
            assert!(!ctx.entity(a).damage(1000.0, &Damage::generic())?);
            Ok(())
        },
        dead: [true, false],
    },
    Case {
        name: "with its data loaded before",
        how: How::Burn,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            raw::players::load_data(ctx, a)?;
            ctx.entity(a).set_health(0.0)?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "by a hit with its data loaded before",
        how: How::Burn,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            raw::players::load_data(ctx, a)?;
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "with its inventory sorted at once before",
        how: How::Burn,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            sort_at_once(ctx, a)?;
            ctx.entity(a).set_health(0.0)?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "in the deepest hurt of its own",
        how: How::Burn,
        setup: nothing,
        handler: nest,
        dead: [true, false],
    },
    Case {
        name: "a hit with its data loaded before is cancelled",
        how: How::Burn,
        setup: nothing,
        handler: |ctx, _, [a, _]| {
            raw::players::load_data(ctx, a)?;
            *SPARED.lock().unwrap() = Some(a);
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            see_all(ctx, a, "after a cancelled hit")
        },
        dead: [false, false],
    },
    Case {
        name: "a hit with its data loaded after another write is cancelled",
        how: How::Burn,
        setup: nothing,
        handler: |ctx, _, [a, _]| {
            ctx.entity(a).teleport(&far())?;
            raw::players::load_data(ctx, a)?;
            *SPARED.lock().unwrap() = Some(a);
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            // It only looks empty: the write must not replace the diamonds.
            let gift = ItemStack::of("minecraft:emerald", 3)?;
            ctx.entity(a).set_slot("container.1", &gift)
        },
        dead: [false, false],
    },
    Case {
        name: "after a teleport to another world",
        how: How::Burn,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            ctx.entity(a).teleport(&far())?;
            die_and_copy(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "before a teleport to another world",
        how: How::Burn,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            die_and_copy(ctx, world, a)?;
            let _ = ctx.entity(a).teleport(&far());
            Ok(())
        },
        dead: [true, false],
    },
    Case {
        name: "survives in armour while it regains health",
        how: How::Regain,
        setup: in_armour,
        handler: |ctx, _, [a, _]| survive(ctx, a, 20.0),
        dead: [false, false],
    },
    Case {
        name: "a cancelled hit while it regains health",
        how: How::Regain,
        setup: nothing,
        handler: |ctx, _, [a, _]| {
            *SPARED.lock().unwrap() = Some(a);
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            see_all(ctx, a, "after a cancelled hit")
        },
        dead: [false, false],
    },
    Case {
        name: "its data loaded before, survives in armour while it regains health",
        how: How::Regain,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            raw::players::load_data(ctx, a)?;
            survive(ctx, a, 20.0)
        },
        dead: [false, false],
    },
    Case {
        name: "its data loaded before, dies of a hit while it regains health",
        how: How::Regain,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            raw::players::load_data(ctx, a)?;
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "dies of a hit while it regains health",
        how: How::Regain,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "dies while it regains health",
        how: How::Regain,
        setup: nothing,
        handler: |ctx, world, [a, _]| copy_all_ways_dead(ctx, world, a),
        dead: [true, false],
    },
    Case {
        name: "dies after a write while it regains health",
        how: How::Regain,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            let diamonds = ctx.entity(a).slot("container.1")?;
            ctx.entity(a).set_slot("container.1", &empty())?;
            ctx.entity(a).set_slot("container.7", &diamonds)?;
            copy_all_ways_dead(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "survives in armour while its effect ends",
        how: How::Effect,
        setup: in_armour,
        handler: |ctx, _, [a, _]| survive(ctx, a, 20.0),
        dead: [false, false],
    },
    Case {
        name: "a cancelled hit while its effect ends",
        how: How::Effect,
        setup: nothing,
        handler: |ctx, _, [a, _]| {
            *SPARED.lock().unwrap() = Some(a);
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            see_all(ctx, a, "after a cancelled hit")
        },
        dead: [false, false],
    },
    Case {
        name: "its data loaded before, survives in armour while its effect ends",
        how: How::Effect,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            raw::players::load_data(ctx, a)?;
            survive(ctx, a, 20.0)
        },
        dead: [false, false],
    },
    Case {
        name: "its data loaded before, dies of a hit while its effect ends",
        how: How::Effect,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            raw::players::load_data(ctx, a)?;
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "dies of a hit while its effect ends",
        how: How::Effect,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "dies while its effect ends",
        how: How::Effect,
        setup: nothing,
        handler: |ctx, world, [a, _]| copy_all_ways_dead(ctx, world, a),
        dead: [true, false],
    },
    Case {
        name: "dies after a write while its effect ends",
        how: How::Effect,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            let diamonds = ctx.entity(a).slot("container.1")?;
            ctx.entity(a).set_slot("container.1", &empty())?;
            ctx.entity(a).set_slot("container.7", &diamonds)?;
            copy_all_ways_dead(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "survives in armour while it picks up",
        how: How::Pickup,
        setup: in_armour,
        handler: |ctx, _, [a, _]| survive(ctx, a, 20.0),
        dead: [false, false],
    },
    Case {
        name: "a cancelled hit while it picks up",
        how: How::Pickup,
        setup: nothing,
        handler: |ctx, _, [a, _]| {
            *SPARED.lock().unwrap() = Some(a);
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            see_all(ctx, a, "after a cancelled hit")
        },
        dead: [false, false],
    },
    Case {
        name: "its data loaded before, survives in armour while it picks up",
        how: How::Pickup,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            raw::players::load_data(ctx, a)?;
            survive(ctx, a, 20.0)
        },
        dead: [false, false],
    },
    Case {
        name: "its data loaded before, dies of a hit while it picks up",
        how: How::Pickup,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            raw::players::load_data(ctx, a)?;
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "dies of a hit while it picks up",
        how: How::Pickup,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "dies while it picks up",
        how: How::Pickup,
        setup: nothing,
        handler: |ctx, world, [a, _]| copy_all_ways_dead(ctx, world, a),
        dead: [true, false],
    },
    Case {
        name: "dies after a write while it picks up",
        how: How::Pickup,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            let diamonds = ctx.entity(a).slot("container.1")?;
            ctx.entity(a).set_slot("container.1", &empty())?;
            ctx.entity(a).set_slot("container.7", &diamonds)?;
            copy_all_ways_dead(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "survives in armour while its sword wears",
        how: How::Wear,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            let hit = Damage::of(soulshale_plugin::Key::of("minecraft:player_attack")?);
            ctx.entity(a).damage(20.0, &hit)?;
            see_all(ctx, a, "after a hit")
        },
        dead: [false, false],
    },
    Case {
        name: "a cancelled hit while its sword wears",
        how: How::Wear,
        setup: nothing,
        handler: |ctx, _, [a, _]| {
            *SPARED.lock().unwrap() = Some(a);
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            see_all(ctx, a, "after a cancelled hit")
        },
        dead: [false, false],
    },
    Case {
        name: "dies of a hit while its sword wears",
        how: How::Wear,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "dies while its sword wears",
        how: How::Wear,
        setup: nothing,
        handler: |ctx, world, [a, _]| copy_all_ways_dead(ctx, world, a),
        dead: [true, false],
    },
    Case {
        name: "survives in armour while its sword wears by a block",
        how: How::Dig,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            let hit = Damage::of(soulshale_plugin::Key::of("minecraft:player_attack")?);
            ctx.entity(a).damage(20.0, &hit)?;
            see_all(ctx, a, "after a hit")
        },
        dead: [false, false],
    },
    Case {
        name: "a cancelled hit while its sword wears by a block",
        how: How::Dig,
        setup: nothing,
        handler: |ctx, _, [a, _]| {
            *SPARED.lock().unwrap() = Some(a);
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            see_all(ctx, a, "after a cancelled hit")
        },
        dead: [false, false],
    },
    Case {
        name: "dies of a hit while its sword wears by a block",
        how: How::Dig,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "dies while its sword wears by a block",
        how: How::Dig,
        setup: nothing,
        handler: |ctx, world, [a, _]| copy_all_ways_dead(ctx, world, a),
        dead: [true, false],
    },
    Case {
        name: "survives in armour with its data loaded before",
        how: How::Attack,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            raw::players::load_data(ctx, a)?;
            survive(ctx, a, 20.0)
        },
        dead: [false, false],
    },
    Case {
        name: "dies of a hit in its attack with its data loaded before",
        how: How::Attack,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            raw::players::load_data(ctx, a)?;
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "survives in armour while its bow wears",
        how: How::Shoot,
        setup: in_armour,
        handler: |ctx, _, [a, _]| hit_in_armour(ctx, a),
        dead: [false, false],
    },
    Case {
        name: "a cancelled hit while its bow wears",
        how: How::Shoot,
        setup: nothing,
        handler: |ctx, _, [a, _]| cancelled_hit(ctx, a),
        dead: [false, false],
    },
    Case {
        name: "dies of a hit while its bow wears",
        how: How::Shoot,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "dies while its bow wears",
        how: How::Shoot,
        setup: nothing,
        handler: |ctx, world, [a, _]| copy_all_ways_dead(ctx, world, a),
        dead: [true, false],
    },
    Case {
        name: "survives in armour while its trident wears",
        how: How::Throw,
        setup: in_armour,
        handler: |ctx, _, [a, _]| hit_in_armour(ctx, a),
        dead: [false, false],
    },
    Case {
        name: "a cancelled hit while its trident wears",
        how: How::Throw,
        setup: nothing,
        handler: |ctx, _, [a, _]| cancelled_hit(ctx, a),
        dead: [false, false],
    },
    Case {
        name: "dies of a hit while its trident wears",
        how: How::Throw,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "dies while its trident wears",
        how: How::Throw,
        setup: nothing,
        handler: |ctx, world, [a, _]| copy_all_ways_dead(ctx, world, a),
        dead: [true, false],
    },
    Case {
        name: "survives in armour while its fishing rod wears",
        how: How::Reel,
        setup: in_armour,
        handler: |ctx, _, [a, _]| hit_in_armour(ctx, a),
        dead: [false, false],
    },
    Case {
        name: "a cancelled hit while its fishing rod wears",
        how: How::Reel,
        setup: nothing,
        handler: |ctx, _, [a, _]| cancelled_hit(ctx, a),
        dead: [false, false],
    },
    Case {
        name: "dies of a hit while its fishing rod wears",
        how: How::Reel,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "dies while its fishing rod wears",
        how: How::Reel,
        setup: nothing,
        handler: |ctx, world, [a, _]| copy_all_ways_dead(ctx, world, a),
        dead: [true, false],
    },
    Case {
        name: "survives in armour while its carrot on a stick wears",
        how: How::Boost,
        setup: in_armour,
        handler: |ctx, _, [a, _]| hit_in_armour(ctx, a),
        dead: [false, false],
    },
    Case {
        name: "a cancelled hit while its carrot on a stick wears",
        how: How::Boost,
        setup: nothing,
        handler: |ctx, _, [a, _]| cancelled_hit(ctx, a),
        dead: [false, false],
    },
    Case {
        name: "dies of a hit while its carrot on a stick wears",
        how: How::Boost,
        setup: nothing,
        handler: |ctx, world, [a, _]| {
            ctx.entity(a).damage(1000.0, &Damage::generic())?;
            copy_all_ways(ctx, world, a)
        },
        dead: [true, false],
    },
    Case {
        name: "dies while its carrot on a stick wears",
        how: How::Boost,
        setup: nothing,
        handler: |ctx, world, [a, _]| copy_all_ways_dead(ctx, world, a),
        dead: [true, false],
    },
    Case {
        name: "its data loaded before, survives in armour while its sword wears",
        how: How::Wear,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            raw::players::load_data(ctx, a)?;
            hit_in_armour(ctx, a)
        },
        dead: [false, false],
    },
    Case {
        name: "its slots written before, survives in armour while its sword wears",
        how: How::Wear,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            write_all_again(ctx, a)?;
            hit_in_armour(ctx, a)
        },
        dead: [false, false],
    },
    Case {
        name: "its slots written before, a cancelled hit while its sword wears",
        how: How::Wear,
        setup: nothing,
        handler: |ctx, _, [a, _]| {
            write_all_again(ctx, a)?;
            cancelled_hit(ctx, a)
        },
        dead: [false, false],
    },
    Case {
        name: "its data loaded before, survives in armour while its sword wears by a block",
        how: How::Dig,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            raw::players::load_data(ctx, a)?;
            hit_in_armour(ctx, a)
        },
        dead: [false, false],
    },
    Case {
        name: "its slots written before, survives in armour while its sword wears by a block",
        how: How::Dig,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            write_all_again(ctx, a)?;
            hit_in_armour(ctx, a)
        },
        dead: [false, false],
    },
    Case {
        name: "its slots written before, a cancelled hit while its sword wears by a block",
        how: How::Dig,
        setup: nothing,
        handler: |ctx, _, [a, _]| {
            write_all_again(ctx, a)?;
            cancelled_hit(ctx, a)
        },
        dead: [false, false],
    },
    Case {
        name: "its data loaded before, survives in armour while its bow wears",
        how: How::Shoot,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            raw::players::load_data(ctx, a)?;
            hit_in_armour(ctx, a)
        },
        dead: [false, false],
    },
    Case {
        name: "its slots written before, survives in armour while its bow wears",
        how: How::Shoot,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            write_all_again(ctx, a)?;
            hit_in_armour(ctx, a)
        },
        dead: [false, false],
    },
    Case {
        name: "its slots written before, a cancelled hit while its bow wears",
        how: How::Shoot,
        setup: nothing,
        handler: |ctx, _, [a, _]| {
            write_all_again(ctx, a)?;
            cancelled_hit(ctx, a)
        },
        dead: [false, false],
    },
    Case {
        name: "its slots written at once before, survives in armour while it regains health",
        how: How::Regain,
        setup: in_armour,
        handler: |ctx, _, [a, _]| {
            write_at_once_again(ctx, a)?;
            hit_in_armour(ctx, a)
        },
        dead: [false, false],
    },
];

fn send(inbound: &InboundSender, packet: ServerboundPlay) {
    assert!(inbound.try_send(Inbound { seq: 0, packet }));
}

/// A player standing at `at`, whose client loaded the world.
fn join(server: &mut Server, uuid: u128, at: [f64; 3]) -> InboundSender {
    let place = ("minecraft:overworld", at, [0.0, 0.0]);
    let client: Arc<joint_input::Client> = Arc::default();
    let inbound = server.join_new_at(&format!("P{uuid}"), uuid, Some(client), 2, place);
    server.step_until_held(WorldId(0), uuid);
    let pending = on(server, WorldId(0), |w| {
        let id = w.entities().player_by_uuid(uuid).unwrap();
        let player = w.entities().player(id).unwrap();
        player.connection.movement.pending_teleport()
    });
    if let Some((id, to)) = pending {
        let packet = AcceptTeleportation {
            id,
            x: to.x,
            y: to.y,
            z: to.z,
            y_rot: 0.0,
            x_rot: 0.0,
        };
        send(&inbound, ServerboundPlay::AcceptTeleportation(packet));
    }
    send(&inbound, ServerboundPlay::PlayerLoaded(PlayerLoaded));
    server.step_once();
    inbound
}

/// How many of `item` are in both worlds: on the ground, in the chest and with players.
fn count(server: &mut Server, item: u16) -> i32 {
    let of = move |s: &Item| if s.item == item { s.count } else { 0 };
    let mut all = 0;
    for world in [WorldId(0), OTHER_WORLD] {
        all += on(server, world, |w| {
            let level = w.level();
            let mut n: i32 = (level.entities.all_items())
                .map(|(_, i)| of(&i.stack))
                .sum();
            for (_, p) in level.entities.all_players() {
                n += (0..=40).map(|i| of(p.inventory.get(i))).sum::<i32>();
                n += of(p.inventory.carried());
            }
            let pos = soulshale_base::BlockPos::new(CHEST.x, CHEST.y, CHEST.z);
            if let Some(BlockEntity::Container(chest)) = level.block_entity(pos) {
                n += chest.items.iter().map(of).sum::<i32>();
            }
            n
        });
    }
    all
}

fn start_server(name: &str) -> (PathBuf, Server) {
    let dir = new_dir(name);
    let mut server = plugin_data_packs_tests::start_vanilla(&dir);
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"killer\"\nname = \"killer\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"killer\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let switched = host.enable_linked("killer", &mut lent::LentWorlds::new(&mut server));
    assert_eq!(
        switched,
        soulshale_plugin_host::Switched::On { pack: false }
    );
    drop(std::panic::take_hook());
    for line in [
        "forceload add 0 0 15 15",
        "execute in the_nether run forceload add 0 0 15 15",
        "gamerule spawn_mobs false",
        "gamerule natural_health_regeneration false",
    ] {
        server.run_console_command(line);
    }
    for world in [WorldId(0), OTHER_WORLD] {
        let deadline = Instant::now() + WAIT;
        let pos = soulshale_base::ChunkPos::new(0, 0);
        while on(&mut server, world, |w| {
            w.level().chunks.chunk(pos).is_none()
        }) {
            assert!(Instant::now() < deadline, "the chunk loads");
            server.step_once();
        }
    }
    for line in [
        "fill 0 99 0 15 99 15 obsidian",
        "execute in the_nether run fill 4 99 4 13 99 13 stone",
        "execute in the_nether run fill 4 100 4 13 103 13 air",
    ] {
        server.run_console_command(line);
    }
    (dir, server)
}

/// The player opens the chest and holds its diamonds on the cursor.
fn take_up_at_chest(server: &mut Server, player: u128, inbound: &InboundSender) {
    let click = UseItemOn {
        hand: Hand::MainHand,
        pos: soulshale_base::BlockPos::new(CHEST.x, CHEST.y, CHEST.z),
        face: 1,
        cursor_x: 0.5,
        cursor_y: 0.9,
        cursor_z: 0.5,
        inside: false,
        world_border_hit: false,
        sequence: 1,
    };
    send(inbound, ServerboundPlay::UseItemOn(click));
    server.step_once();
    on_menu_cursor(server, player);
}

/// Holds the player's diamonds on the cursor of its open menu.
fn on_menu_cursor(server: &mut Server, player: u128) {
    on(server, WorldId(0), |w| {
        let entities = w.entities_mut();
        let id = entities.player_by_uuid(player).unwrap();
        let inventory = &mut entities.player_mut(id).unwrap().inventory;
        assert!(inventory.container.is_some(), "the chest opens");
        for i in 0..=40 {
            if inventory.get(i).item == DIAMOND.0 {
                *inventory.get_mut(i).unwrap() = Item::EMPTY;
            }
        }
        // The inventory's own menu kept it.
        inventory.menu.carried = Item::EMPTY;
        *inventory.carried_mut() = Item::new(DIAMOND.0, 10);
    });
}

/// Opens a chest of the other world for the player, whose diamonds are on the cursor.
fn open_far_chest(server: &mut Server, player: u128) {
    let world = to(&server.services(), OTHER_WORLD).world;
    let at = soulshale_base::BlockPos::new(8, 100, 12);
    let identity = on(server, OTHER_WORLD, |w| {
        let level = w.level_mut();
        let chest = soulshale_data::block::ids::CHEST.default_state();
        level.set_block(at, chest, soulshale_game::level::update::ALL);
        level.block_entity_identity(at).unwrap()
    });
    let pos = BlockPos {
        x: at.x,
        y: at.y,
        z: at.z,
    };
    let spec = MenuTarget {
        size: soulshale_abi::size_of::<MenuTarget>(),
        kind: menu_owner::BLOCK,
        world,
        entity: Uuid::from_u128(0),
        pos,
        other: pos,
        first: identity,
        second: 0,
        reachable: 0,
        session: 1,
    };
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    let title = soulshale_plugin_host::Text::Plain("Chest");
    let opened = worlds.open_remote(player, &spec, "minecraft:generic_9x3", title);
    opened.expect("the menu opens");
    drop(worlds);
    on_menu_cursor(server, player);
}

/// Removes what is left of a round.
fn clear(server: &mut Server) {
    for world in [WorldId(0), OTHER_WORLD] {
        on(server, world, |w| {
            let level = w.level_mut();
            let ids: Vec<_> = level.entities.store.ids().collect();
            for id in ids {
                level.entities.remove_by_plugin(id);
            }
        });
    }
}

/// Makes the event of `how` come, for the player with the network ids of what it may attack.
fn trigger(
    server: &mut Server,
    how: How,
    (player, inbound): (u128, &InboundSender),
    network: [i32; 3],
) {
    let target = match how {
        How::Attack | How::Wear => Some(network[0]),
        How::Sweep => Some(network[1]),
        How::Thorns => Some(network[2]),
        _ => None,
    };
    if let Some(entity_id) = target {
        send(inbound, ServerboundPlay::Attack(Attack { entity_id }));
    }
    match how {
        How::Explosion => server.run_console_command("summon tnt 9.6 101 7.5 {fuse:1s}"),
        How::Dig => {
            server.run_console_command("setblock 7 100 9 oak_leaves[persistent=true]");
            for action in [DigAction::StartDestroyBlock, DigAction::StopDestroyBlock] {
                let pos = soulshale_base::BlockPos::new(7, 100, 9);
                let packet = PlayerActionPacket {
                    action,
                    pos,
                    direction: 1,
                    sequence: 2,
                };
                send(inbound, ServerboundPlay::PlayerAction(packet));
                for _ in 0..10 {
                    server.step_once();
                }
            }
        }
        How::Pickup => {
            let line = "summon item 8.5 100 8.5 {Item:{id:dirt},PickupDelay:0s}";
            server.run_console_command(line);
        }
        How::Effect => {
            server.run_console_command(&format!("effect give P{player} speed 1"));
        }
        How::Regain => {
            server.run_console_command("gamerule natural_health_regeneration true");
            on(server, WorldId(0), |w| {
                let entities = w.entities_mut();
                let id = entities.player_by_uuid(player).unwrap();
                let survival = &mut entities.player_mut(id).unwrap().survival;
                (survival.health, survival.food.saturation) = (19.0, 5.0);
            });
        }
        How::Shoot | How::Throw => {
            send(inbound, ServerboundPlay::UseItem(use_held(1)));
            for _ in 0..25 {
                server.step_once();
            }
            let packet = PlayerActionPacket {
                action: DigAction::ReleaseUseItem,
                pos: soulshale_base::BlockPos::new(0, 0, 0),
                direction: 0,
                sequence: 0,
            };
            send(inbound, ServerboundPlay::PlayerAction(packet));
        }
        How::Reel => {
            send(inbound, ServerboundPlay::UseItem(use_held(1)));
            // The hook lands on the ground, which costs the rod when it comes back.
            for _ in 0..40 {
                server.step_once();
            }
            send(inbound, ServerboundPlay::UseItem(use_held(2)));
        }
        How::Boost => {
            on(server, WorldId(0), |w| {
                let entities = w.entities_mut();
                let id = entities.player_by_uuid(player).unwrap();
                let pig = entities.store.by_uuid(PIG).unwrap();
                assert!(entities.add_passenger(id, pig, true));
            });
            send(inbound, ServerboundPlay::UseItem(use_held(1)));
        }
        _ => {}
    }
}

/// Uses the item in the main hand, looking down.
fn use_held(sequence: i32) -> UseItem {
    UseItem {
        hand: Hand::MainHand,
        sequence,
        y_rot: 180.0,
        x_rot: 60.0,
    }
}

fn run(server: &mut Server, round: u128, case: &Case) -> Vec<String> {
    let name = case.name;
    let mut wrong = Vec::new();
    let ids = [0x1000 + round * 2, 0x1001 + round * 2];
    server.run_console_command("setblock 8 100 12 air");
    server.run_console_command("setblock 8 100 12 chest");
    let inbound = [
        join(server, ids[0], [8.5, 100.0, 8.5]),
        join(server, ids[1], [8.5, 100.0, 6.5]),
    ];
    let far = to(&server.services(), OTHER_WORLD);
    *FAR.lock().unwrap() = Some(Location {
        pos: Vec3 {
            x: 8.5,
            y: 100.0,
            z: 8.5,
        },
        ..far
    });
    let burns = case.how == How::Burn;
    let network = on(server, WorldId(0), |w| {
        let level = w.level_mut();
        for (at, uuid) in [(9.6, PIG), (10.4, PIG + 1)] {
            let fire = if burns && uuid == PIG {
                "Fire:200s,"
            } else {
                ""
            };
            let pig = format!(
                "{{id:\"minecraft:pig\",NoAI:1b,Health:1000f,{fire}attributes:[{{id:max_health,\
                 base:1000}}],equipment:{{saddle:{{id:saddle}}}},Pos:[{at}d,100d,9.5d]}}"
            );
            let pig = soulshale_nbt::snbt::parse_compound(&pig).unwrap();
            assert!(level.load_entity(pig.with("UUID", soulshale_nbt::Tag::uuid(uuid))));
        }
        let players = ids.map(|u| level.entities.player_by_uuid(u).unwrap());
        for id in players {
            let p = level.entities.player_mut(id).unwrap();
            p.inventory.items[0] = Item::new(DIAMOND_SWORD.0, 1);
            p.inventory.items[1] = Item::new(DIAMOND.0, 10);
            p.survival.attack_ticker = 100;
            p.survival.damage_cooldown = 0;
            p.survival.abilities.invulnerable = false;
            p.connection.movement.mark_client_loaded();
        }
        if let Some(tool) = case.how.tool() {
            let inventory = &mut level.entities.player_mut(players[0]).unwrap().inventory;
            inventory.items[2] = Item::new(tool, 1);
            inventory.items[3] = Item::new(ARROW.0, 1);
            inventory.selected = 2;
        }
        (case.setup)(level, players);
        let network = |uuid| {
            let id = level.entities.store.by_uuid(uuid).unwrap();
            level.entities.store.get(id).unwrap().network_id().0
        };
        [network(PIG), network(PIG + 1), network(ids[1])]
    });
    if name.contains("its data loaded") {
        let global = Arc::clone(&server.global);
        on(server, WorldId(0), |w| {
            assert!(w.save_player_data(&global, ids[0]).unwrap());
        });
    }
    let (keeps, leaves) = (name == "keeps its inventory", name == "and leaves");
    server.run_console_command(&format!("gamerule keep_inventory {keeps}"));
    if leaves || name.contains("cursor of a chest") {
        take_up_at_chest(server, ids[0], &inbound[0]);
    }
    if name.contains("a menu of another world") {
        open_far_chest(server, ids[0]);
    }
    if case.how == How::Thorns {
        let line = format!(
            "item replace entity P{} armor.chest with diamond_chestplate[enchantments={{thorns:255}}]",
            ids[1]
        );
        server.run_console_command(&line);
        server.step_once();
    }
    let before = [DIAMOND, DIAMOND_SWORD].map(|i| count(server, i.0));
    if before != [20, 2] {
        wrong.push(format!("{name}: starts with {before:?}"));
    }
    if name.contains("armour") {
        server.step_once();
    }
    let about = if case.how.is_own() { ids[0] } else { PIG };
    let players = ids.map(Uuid::from_u128);
    *PLAN.lock().unwrap() = Some((about, case.handler, players));
    trigger(server, case.how, (ids[0], &inbound[0]), network);
    let deadline = Instant::now() + WAIT / 4;
    while PLAN.lock().unwrap().is_some() && Instant::now() < deadline {
        server.step_once();
    }
    if PLAN.lock().unwrap().take().is_some() {
        wrong.push(format!("{name}: the event never came"));
    }
    server.run_console_command("gamerule natural_health_regeneration false");
    for _ in 0..3 {
        server.step_once();
    }
    let found = std::mem::take(&mut *FOUND.lock().unwrap());
    wrong.extend(found.into_iter().map(|f| format!("{name}: {f}")));
    for (uuid, dead) in ids.into_iter().zip(case.dead) {
        let is = [WorldId(0), OTHER_WORLD].map(|world| {
            on(server, world, |w| {
                let id = w.entities().player_by_uuid(uuid)?;
                Some(w.entities().player(id)?.survival.is_dead_or_dying())
            })
        });
        let want = if leaves { vec![] } else { vec![dead] };
        if is.into_iter().flatten().collect::<Vec<_>>() != want {
            wrong.push(format!("{name}: {uuid:x} is dead: {is:?}"));
        }
    }
    // The explosion may destroy what already lies there, never add to it.
    let after = [DIAMOND, DIAMOND_SWORD].map(|i| count(server, i.0));
    if after != before {
        wrong.push(format!("{name}: {before:?} became {after:?}"));
    }
    if let Some(tool) = case.how.tool() {
        // A trident that flies is no item, and nobody gets it when its thrower's death dropped one.
        let flies = case.how == How::Throw && !case.dead[0];
        let tools = count(server, tool);
        if tools != i32::from(!flies) {
            wrong.push(format!("{name}: {tools} tools"));
        }
        let free = on(server, WorldId(0), |w| {
            let tridents = w.entities().all_missiles();
            tridents
                .filter(|(_, d)| d.item.item == TRIDENT.0 && d.pickup != 0)
                .count()
        });
        if free != usize::from(flies) {
            wrong.push(format!("{name}: {free} tridents to pick up"));
        }
    }
    if count(server, TOTEM_OF_UNDYING.0) != 0 {
        wrong.push(format!("{name}: the used totem is still there"));
    }
    let orbs = on(server, WorldId(0), |w| {
        let orbs = w.entities().all_orbs();
        orbs.map(|(_, o)| o.value * o.count).sum::<i32>()
    });
    if orbs != i32::from(name == "with experience") * DROPPED {
        wrong.push(format!("{name}: {orbs} experience"));
    }
    // They leave: what they still hold drops or is saved, once.
    drop(inbound);
    let deadline = Instant::now() + WAIT;
    while server.global.roster.players.count() > 0 && Instant::now() < deadline {
        server.step_once();
    }
    let left = count(server, DIAMOND.0);
    let kept: i32 = case
        .dead
        .iter()
        .map(|&d| if d && !keeps { 0 } else { 10 })
        .sum();
    if left != before[0] - kept {
        wrong.push(format!("{name}: {left} diamonds after they left"));
    }
    clear(server);
    server.step_once();
    wrong
}

#[test]
fn players_killed_during_attacks_keep_every_item_once() {
    if !own_process::is_own(
        module_path!(),
        "players_killed_during_attacks_keep_every_item_once",
    ) {
        return;
    }
    let (dir, mut server) = start_server("attacks-in-events");
    let mut wrong = Vec::new();
    for (round, case) in (0..).zip(CASES) {
        wrong.extend(run(&mut server, round, case));
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The player a plugin killed is out of its level while its packets are handled: what is left of
/// the death waits until it is back.
#[test]
fn the_drops_of_a_death_wait_for_the_players_data() {
    const PLAYER: u128 = 0x3000;
    if !own_process::is_own(
        module_path!(),
        "the_drops_of_a_death_wait_for_the_players_data",
    ) {
        return;
    }
    let (dir, mut server) = start_server("drops-that-wait");
    let _inbound = join(&mut server, PLAYER, [8.5, 100.0, 8.5]);
    let handler: Handler = |ctx, _, [a, _]| ctx.entity(a).set_health(0.0);
    *PLAN.lock().unwrap() = Some((PIG, handler, [Uuid::from_u128(PLAYER); 2]));
    let global = Arc::clone(&server.global);
    on(&mut server, WorldId(0), |w| {
        let level = w.level_mut();
        let pig = "{id:\"minecraft:pig\",NoAI:1b,Pos:[9.6d,100d,9.5d]}";
        let pig = soulshale_nbt::snbt::parse_compound(pig).unwrap();
        assert!(level.load_entity(pig.with("UUID", soulshale_nbt::Tag::uuid(PIG))));
        let player = level.entities.player_by_uuid(PLAYER).unwrap();
        let data = level.entities.player_mut(player).unwrap();
        data.inventory.items[1] = Item::new(DIAMOND.0, 10);
        let hooks = level.hooks().cloned().unwrap();
        level.with_lent_entities(|level, entities| {
            hooks.entity_damage(
                DamageWorld::Split(Some(level), entities),
                PIG,
                "minecraft:pig",
                "minecraft:generic",
                1.0,
                &DamageReductions::default(),
                &DamagedBy::default(),
            )
        });
        assert!(PLAN.lock().unwrap().is_none(), "the event came");
        let lying = |level: &Level| -> i32 {
            let items = level.entities.all_items();
            items.map(|(_, i)| i.stack.count).sum()
        };
        let data = level.entities.take_player(player).unwrap();
        assert!(data.data.inventory.items[1].is_empty());
        w.apply_waiting_writes(&global);
        assert_eq!(lying(w.level()), 0);
        w.level_mut().entities.return_player(data);
        for _ in 0..2 {
            w.apply_waiting_writes(&global);
            assert_eq!(lying(w.level()), 10);
        }
    });
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
