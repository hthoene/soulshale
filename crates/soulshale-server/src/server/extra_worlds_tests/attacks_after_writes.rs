//! A plugin writes the inventory of a player, loads its data or moves its items in an event, then
//! hurts or kills the player there: the hit finds what the write left, and every item stays there
//! once, also the one that wears in the event.

#[allow(
    clippy::wildcard_imports,
    reason = "the handlers and types of the parent module"
)]
use super::*;

/// How the plugin writes the inventory before the hit.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Write {
    Load,
    /// All 41 slots with what they hold (`setContents`).
    Contents,
    /// All slots of the player with its cursor.
    WithCursor,
    /// The first slots, and the tool in use with them, to others.
    Moved,
}

/// What happens to the player after it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fate {
    /// It dies of a hit; the plugin copies what it still finds.
    Hit,
    /// It dies by `setHealth(0)`; the plugin copies what it still finds.
    Killed,
    /// It dies of a hit; the plugin empties its slots.
    Cleared,
    /// It dies and keeps its inventory.
    Keeps,
    /// It dies of a hit, and a plugin adds an emerald to its drops.
    Redropped,
    /// It dies of a hit, but a plugin cancels the death.
    Revived,
    /// It would die by `setHealth(0)`, but a plugin cancels the death.
    RevivedAtZero,
    /// Its armour saves it.
    Armour,
    /// A plugin cancels the hit.
    Spared,
}

static DOES: Mutex<(Write, Fate)> = Mutex::new((Write::Load, Fate::Hit));

/// The 41 slots of a player.
fn slots_of(player: Uuid) -> Holder {
    Holder {
        kind: holder::ENTITY,
        ..all_of(player)
    }
}

fn write(ctx: &Ctx<'_>, who: Uuid, how: Write) -> soulshale_plugin::Result<()> {
    if how == Write::Load {
        return raw::players::load_data(ctx, who);
    }
    if how == Write::WithCursor {
        return write_at_once_again(ctx, who);
    }
    let mut all = [soulshale_abi::item_stack::EMPTY; 41];
    raw::inventories::slots(ctx, &slots_of(who), 0, &mut all)?;
    if how == Write::Moved {
        for slot in 0..4 {
            all.swap(slot, slot + 10);
        }
    }
    raw::inventories::set_slots(ctx, &slots_of(who), 0, &all)
}

/// Notes when the diamonds of `who` are not on it, or it is not as `dead` as it should be.
fn see(ctx: &Ctx<'_>, who: Uuid, dead: bool) -> soulshale_plugin::Result<()> {
    let mut diamonds = 0;
    for slot in 0..36 {
        let stack = ctx.entity(who).slot(&format!("container.{slot}"))?;
        if !stack.is_empty() && stack.count()? == 10 {
            diamonds += 10;
        }
    }
    let is_dead = ctx.entity(who).get(prop::HEALTH)?.as_f64() == Some(0.0);
    if diamonds != 10 || is_dead != dead {
        let text = format!("{diamonds} diamonds after the hit, dead: {is_dead}");
        FOUND.lock().unwrap().push(text);
    }
    Ok(())
}

fn write_then_hit(
    ctx: &Ctx<'_>,
    world: WorldHandle,
    [who, _]: [Uuid; 2],
) -> soulshale_plugin::Result<()> {
    let (how, fate) = *DOES.lock().unwrap();
    write(ctx, who, how)?;
    let player = ctx.entity(who);
    match fate {
        Fate::Killed | Fate::RevivedAtZero => {
            *REVIVED.lock().unwrap() = (fate != Fate::Killed).then_some(who);
            player.set_health(0.0)?;
        }
        Fate::Armour => return hit_and_see(ctx, who),
        _ => {
            *REVIVED.lock().unwrap() = (fate == Fate::Revived).then_some(who);
            *REDROPPED.lock().unwrap() = (fate == Fate::Redropped).then_some(who);
            *SPARED.lock().unwrap() = (fate == Fate::Spared).then_some(who);
            player.damage(1000.0, &Damage::generic())?;
        }
    }
    match fate {
        Fate::Hit | Fate::Killed => {
            if player.get(prop::HEALTH)?.as_f64() != Some(0.0) {
                FOUND.lock().unwrap().push("it lives on".to_owned());
            }
            copy_all_ways(ctx, world, who)
        }
        Fate::Redropped => die_and_copy_all(ctx, world, who),
        Fate::Cleared => {
            let nothing = [soulshale_abi::item_stack::EMPTY; 41];
            raw::inventories::set_slots(ctx, &slots_of(who), 0, &nothing)
        }
        _ => see(ctx, who, fate == Fate::Keeps),
    }
}

fn hit_and_see(ctx: &Ctx<'_>, who: Uuid) -> soulshale_plugin::Result<()> {
    let hit = Damage::of(soulshale_plugin::Key::of("minecraft:player_attack")?);
    ctx.entity(who).damage(20.0, &hit)?;
    see(ctx, who, false)
}

/// Every write and fate in the events `hows`; `test` is the name of the test, which runs alone in
/// its process.
fn hits_after_writes(test: &str, hows: &[How]) {
    const WRITES: [Write; 4] = [
        Write::Load,
        Write::Contents,
        Write::WithCursor,
        Write::Moved,
    ];
    const FATES: [Fate; 9] = [
        Fate::Hit,
        Fate::Killed,
        Fate::Cleared,
        Fate::Keeps,
        Fate::Redropped,
        Fate::Revived,
        Fate::RevivedAtZero,
        Fate::Armour,
        Fate::Spared,
    ];
    if !own_process::is_own(module_path!(), test) {
        return;
    }
    ASKS_DEATHS.store(true, Ordering::Relaxed);
    let (dir, mut server) = start_server(test);
    let mut wrong = Vec::new();
    let mut round = 0;
    for &how in hows {
        for write in WRITES {
            for fate in FATES {
                *DOES.lock().unwrap() = (write, fate);
                let keeps = if fate == Fate::Keeps { KEEPS } else { "" };
                let load = if write == Write::Load { LOADED } else { "" };
                let armour = if fate == Fate::Armour {
                    " in armour"
                } else {
                    ""
                };
                let dead = matches!(
                    fate,
                    Fate::Hit | Fate::Killed | Fate::Cleared | Fate::Keeps | Fate::Redropped
                );
                let case = Case {
                    name: format!("{keeps}{load} {WRITTEN} {how:?} {write:?} {fate:?}{armour}")
                        .leak(),
                    how,
                    setup: if fate == Fate::Armour {
                        in_armour
                    } else {
                        nothing
                    },
                    handler: write_then_hit,
                    dead: [dead, false],
                };
                wrong.extend(run(&mut server, round, &case));
                round += 1;
            }
        }
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The sword of the first player breaks at its next use.
fn worn_out(level: &mut Level, [player, _]: [EntityId; 2]) {
    let inventory = &mut level.entities.player_mut(player).unwrap().inventory;
    let sword = &mut inventory.items[0];
    let most = soulshale_game::item::max_damage(sword);
    soulshale_game::item::set_damage(sword, most - 1);
}

/// A plugin puts another stack into the slot of an item that breaks and hurts its player: the item
/// breaks all the same, in no slot, and the new one stays.
#[test]
fn an_item_replaced_as_it_breaks_is_told() {
    if !own_process::is_own(module_path!(), "an_item_replaced_as_it_breaks_is_told") {
        return;
    }
    let (dir, mut server) = start_server("replaced-as-it-breaks");
    let mut wrong = Vec::new();
    for (round, how) in (0..).zip([How::Wear, How::Dig]) {
        let case = Case {
            name: "a replaced item breaks",
            how,
            setup: worn_out,
            handler: |ctx, _, [who, _]| {
                write(ctx, who, Write::Contents)?;
                ctx.entity(who).damage(1.0, &Damage::generic())?;
                see(ctx, who, false)
            },
            dead: [false, false],
        };
        BROKE.store(0, Ordering::Relaxed);
        wrong.extend(run(&mut server, round, &case));
        let broke = BROKE.load(Ordering::Relaxed);
        if broke != 1 {
            wrong.push(format!("{how:?}: {broke} items broke"));
        }
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_hit_after_a_write_while_a_weapon_wears() {
    hits_after_writes("a_hit_after_a_write_while_a_weapon_wears", &[How::Wear]);
}

#[test]
fn a_hit_after_a_write_while_a_block_wears_the_tool() {
    hits_after_writes(
        "a_hit_after_a_write_while_a_block_wears_the_tool",
        &[How::Dig],
    );
}

#[test]
fn a_hit_after_a_write_while_a_bow_wears() {
    hits_after_writes("a_hit_after_a_write_while_a_bow_wears", &[How::Shoot]);
}

#[test]
fn a_hit_after_a_write_while_a_trident_wears() {
    hits_after_writes("a_hit_after_a_write_while_a_trident_wears", &[How::Throw]);
}

#[test]
fn a_hit_after_a_write_while_a_rod_wears() {
    hits_after_writes("a_hit_after_a_write_while_a_rod_wears", &[How::Reel]);
}

#[test]
fn a_hit_after_a_write_in_other_events() {
    hits_after_writes(
        "a_hit_after_a_write_in_other_events",
        &[How::Boost, How::Burn],
    );
}
