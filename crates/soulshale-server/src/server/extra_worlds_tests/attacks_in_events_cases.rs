//! The cases of [`super`]: what a plugin does in which event, and who is dead afterwards.

#[allow(
    clippy::wildcard_imports,
    reason = "the handlers and types of the parent module"
)]
use super::*;

pub(super) const CASES: &[Case] = &[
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
        name: "by a hit below the deepest hurt of its own",
        how: How::Burn,
        setup: nothing,
        handler: nest_hit,
        dead: [true, false],
    },
    Case {
        name: "by a hit below the deepest hurt while its sword wears",
        how: How::Wear,
        setup: nothing,
        handler: nest_hit,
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
            see_all(ctx, a, "after a cancelled hit")?;
            let gift = ItemStack::of("minecraft:emerald", 3)?;
            ctx.entity(a).set_slot("container.4", &gift)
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
