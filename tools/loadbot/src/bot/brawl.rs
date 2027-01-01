//! `brawl`: many players in one place who fight, build and use items, like an event or a `PvP`
//! arena. They stay within the radius around x = 0, z = 0. By its index a bot fights with a
//! sword, a mace, a bow, a trident or a sword and a shield, builds, or glides above the others.
//! All of them eat, drop a block, throw splash potions, change their armour and sometimes throw
//! an ender pearl.
//!
//! The kit, by hotbar slot: 0 sword, 1 mace, 2 bow, 3 trident (loyalty), 4 splash potions,
//! 5 golden apples, 6 ender pearls, 7 dirt, 8 a second chestplate; for every 16th bot
//! ([`glides`]) 8 firework rockets and an elytra worn. A shield in the other hand.

use std::sync::atomic::Ordering;

use soulshale_protocol::packets::play::serverbound::{
    Attack, DigAction, Hand, PlayerAction, PlayerActionPacket, PlayerCommand, Punch,
    SetCarriedItem, UseItem,
};
use soulshale_protocol::types::BlockPos;

use super::play::{BotRefs, PlayState, dig_away, place_ahead};
use super::{BotResult, Conn, EYE_HEIGHT, SPRINT_SPEED, next, targets};

/// Ticks of one round of a bot: the other things at its start, then the fight.
const ROUND: u64 = 400;
/// Eye to the middle of the target.
const REACH: f64 = 2.9;
/// Ticks between two hits and between two blocks of a builder.
const HIT_EVERY: u64 = 12;
const BLOCK_EVERY: u64 = 32;
/// Ticks a bow or trident is drawn, and between two shots.
const DRAW: u64 = 22;
const SHOT_EVERY: u64 = 30;
/// How high the gliders circle, their speed in blocks per tick and their ticks per rocket.
const GLIDE_HEIGHT: f64 = 12.0;
const GLIDE_SPEED: f64 = 1.2;
const ROCKET_EVERY: u64 = 40;

/// What a brawling bot remembers between its ticks.
#[derive(Debug, Default)]
pub(super) struct Brawl {
    slot: i16,
    /// The bot glides with its elytra.
    pub(super) flying: bool,
    /// The altitude of the glide.
    altitude: f64,
    /// The tick it began.
    since: u64,
}

/// Whether bot `index` glides.
fn glides(index: u64) -> bool {
    index % 16 == 8
}

fn select(st: &mut PlayState, conn: &mut Conn, slot: i16) -> BotResult<()> {
    if st.brawl.slot != slot {
        st.brawl.slot = slot;
        conn.queue(&SetCarriedItem { slot })?;
    }
    Ok(())
}

fn use_item(st: &mut PlayState, conn: &mut Conn, hand: Hand, x_rot: f32) -> BotResult<()> {
    conn.queue(&UseItem {
        hand,
        sequence: next(&mut st.sequence),
        y_rot: st.yaw.rem_euclid(360.0) as f32,
        x_rot,
    })
}

fn act(st: &mut PlayState, conn: &mut Conn, action: DigAction) -> BotResult<()> {
    conn.queue(&PlayerActionPacket {
        action,
        pos: BlockPos { x: 0, y: 0, z: 0 },
        direction: 0,
        sequence: next(&mut st.sequence),
    })
}

fn command(conn: &mut Conn, action: PlayerAction) -> BotResult<()> {
    conn.queue(&PlayerCommand {
        entity_id: 0,
        action,
        data: 0,
    })
}

/// One tick: queues the bot's actions, turns it and returns its speed in blocks per tick.
pub(super) fn tick(
    st: &mut PlayState,
    bot: &mut BotRefs<'_>,
    conn: &mut Conn,
    (x, y, z): (&mut f64, &mut f64, &mut f64),
) -> BotResult<f64> {
    if st.dead {
        st.brawl = Brawl::default();
        return Ok(0.0);
    }
    st.home = (0.0, 0.0);
    if glides(bot.index) {
        return glide(st, conn, (x, y, z), bot.config.radius);
    }
    if dig_away(st, bot, conn)? {
        return Ok(0.0);
    }
    let round = (st.ticks + bot.index * 37) % (ROUND * 2);
    match round % ROUND {
        0 => select(st, conn, 8)?,
        // A click with a chestplate changes it for the one worn.
        2 => use_item(st, conn, Hand::MainHand, 0.0)?,
        4 => select(st, conn, 7)?,
        6 => act(st, conn, DigAction::DropItem)?,
        8 => {
            place_ahead(st, bot, conn, (*x, *z))?;
            return Ok(0.0);
        }
        40 => select(st, conn, 5)?,
        42 => use_item(st, conn, Hand::MainHand, 0.0)?,
        // Eating takes 32 ticks.
        43..78 => return Ok(wander(st, bot, (*x, *z)) * 0.2),
        78 => select(st, conn, 4)?,
        80 => use_item(st, conn, Hand::MainHand, 60.0)?,
        82 => select(st, conn, 6)?,
        84 if round > ROUND && bot.index.is_multiple_of(4) => {
            use_item(st, conn, Hand::MainHand, -20.0)?;
        }
        86 => command(conn, PlayerAction::StartSprinting)?,
        88.. => return fight(st, bot, conn, (*x, *y, *z)),
        _ => {}
    }
    Ok(wander(st, bot, (*x, *z)))
}

/// A run with a drifting heading, back at the radius.
fn wander(st: &mut PlayState, bot: &mut BotRefs<'_>, (x, z): (f64, f64)) -> f64 {
    if x.hypot(z) > bot.config.radius {
        st.yaw = (-x).atan2(z).to_degrees() + 180.0 + bot.rng.range(-30.0, 30.0);
    } else {
        st.yaw += bot.rng.range(-15.0, 15.0);
    }
    SPRINT_SPEED
}

/// The fight with the weapon of this bot.
fn fight(
    st: &mut PlayState,
    bot: &mut BotRefs<'_>,
    conn: &mut Conn,
    (x, y, z): (f64, f64, f64),
) -> BotResult<f64> {
    let kind = bot.index % 8;
    let slot = match kind {
        3 => 1,
        4 => 2,
        5 => 3,
        7 => 7,
        _ => 0,
    };
    select(st, conn, slot)?;
    let now = st.ticks + bot.index;
    if kind == 7 {
        if now.is_multiple_of(BLOCK_EVERY) && place_ahead(st, bot, conn, (x, z))? {
            return Ok(0.0);
        }
        return Ok(wander(st, bot, (x, z)));
    }
    if matches!(kind, 4 | 5) {
        match now % SHOT_EVERY {
            0 => use_item(st, conn, Hand::MainHand, 0.0)?,
            DRAW => act(st, conn, DigAction::ReleaseUseItem)?,
            _ => {}
        }
        return Ok(wander(st, bot, (x, z)) * 0.2);
    }
    // The shield is up between the hits.
    let shield = kind == 6;
    if shield && now % HIT_EVERY == 2 {
        use_item(st, conn, Hand::OffHand, 0.0)?;
    }
    if shield && now % HIT_EVERY == HIT_EVERY - 1 {
        act(st, conn, DigAction::ReleaseUseItem)?;
    }
    if now.is_multiple_of(HIT_EVERY) {
        let eye = [x, y + EYE_HEIGHT, z];
        let near = targets(&st.seen, eye).min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((entity_id, d, to)) = near {
            st.yaw = (-(to[0] - x)).atan2(to[2] - z).to_degrees();
            if d < REACH {
                conn.queue(&Attack { entity_id })?;
                conn.queue(&Punch)?;
                bot.metrics.attacks.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    let speed = wander(st, bot, (x, z));
    Ok(if shield { speed * 0.3 } else { speed })
}

/// Circles above the others with an elytra and rockets.
fn glide(
    st: &mut PlayState,
    conn: &mut Conn,
    (x, y, z): (&mut f64, &mut f64, &mut f64),
    radius: f64,
) -> BotResult<f64> {
    select(st, conn, 8)?;
    if !st.brawl.flying {
        st.brawl.flying = true;
        st.brawl.altitude = *y + GLIDE_HEIGHT;
        st.brawl.since = st.ticks;
    }
    let ticks = st.ticks - st.brawl.since;
    if *y < st.brawl.altitude {
        *y = (*y + 0.4).min(st.brawl.altitude);
    }
    if ticks == 10 {
        command(conn, PlayerAction::StartFallFlying)?;
    } else if ticks > 10 && ticks.is_multiple_of(ROCKET_EVERY) {
        use_item(st, conn, Hand::MainHand, 0.0)?;
    }
    // Along the circle, and towards it from elsewhere.
    let out = x.hypot(*z).max(0.1);
    let around = (-*z / out, *x / out);
    let to = ((radius - out) / radius).clamp(-1.0, 1.0);
    let (dx, dz) = (around.0 + *x / out * to, around.1 + *z / out * to);
    st.yaw = (-dx).atan2(dz).to_degrees();
    Ok(GLIDE_SPEED)
}
