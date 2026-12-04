//! The world lent to the players' ticks: while plugins listen to a player's damage events, its
//! entity store and data are out during its tick and go back in while such an event fires.

use soulshale_world::entity::{EntityId, EntityMut};

use super::Env;
use crate::player::PlayerData;

/// What holds a player's place while its tick has its entity store and data out
/// ([`PlayerLend`]); kept from tick to tick.
#[derive(Debug)]
pub struct LendSpares {
    player: Box<PlayerData>,
    store: Box<soulshale_world::entity::EntityStore>,
}

impl LendSpares {
    /// Empty places.
    pub fn new() -> LendSpares {
        LendSpares {
            player: Box::new(PlayerData::placeholder()),
            store: Box::default(),
        }
    }
}

impl Default for LendSpares {
    fn default() -> Self {
        Self::new()
    }
}

/// A world whose players tick one at a time with their entity and data borrowed
/// ([`with_player`]). While a plugin listens to the damage, resurrect, death or drops events,
/// the ticking player's entity store and data are out of the entities during its tick and go
/// back in while such an event fires, so the plugins see the whole world (the victim's
/// vehicle, passengers and position, the killer). Without such a plugin nothing moves.
#[derive(Debug)]
pub struct PlayerLend<'a> {
    level: &'a crate::level::Level,
    entities: &'a mut crate::entities::Entities,
    /// The places of the store and data that are out; `None` when nothing is lent.
    spares: &'a mut Option<LendSpares>,
    /// The kind row of the player whose store and data are out.
    out: Option<u32>,
}

impl<'a> PlayerLend<'a> {
    /// The world of `level` with its entities lent out to `entities`. `spares` are kept
    /// from tick to tick while `hooks` listen to the player's damage events (made here when
    /// missing), else dropped.
    pub fn new(
        level: &'a crate::level::Level,
        entities: &'a mut crate::entities::Entities,
        hooks: &dyn crate::hooks::GameHooks,
        spares: &'a mut Option<LendSpares>,
    ) -> Self {
        use soulshale_abi::event;
        let lending = [
            event::ENTITY_DAMAGE,
            event::ENTITY_RESURRECT,
            event::PLAYER_DEATH,
            event::ENTITY_DROPS,
        ]
        .into_iter()
        .any(|kind| hooks.wants(kind));
        if !lending {
            *spares = None;
        } else if spares.is_none() {
            *spares = Some(LendSpares::new());
        }
        PlayerLend {
            level,
            entities,
            spares,
            out: None,
        }
    }

    /// The entities, between the players' ticks.
    pub fn entities(&mut self) -> &mut crate::entities::Entities {
        self.entities
    }
}

/// Runs `f` on the player `id` of the world lent to `env` ([`Env::lend`]; `None` without one
/// or when the player is gone). While plugins listen, the player's entity store and data are
/// out during `f` ([`PlayerLend`]).
pub fn with_player<R>(
    env: &mut Env<'_>,
    id: EntityId,
    f: impl FnOnce(&mut EntityMut<'_>, &mut PlayerData, &mut Env<'_>) -> R,
) -> Option<R> {
    let lend = env.lend.take()?;
    let row = lend.entities.store.get(id).map(|e| e.kind_row());
    let spares = match row {
        Some(row) if lend.entities.players.get(row).is_some() => lend.spares.take(),
        _ => None,
    };
    let (Some(row), Some(mut spares)) = (row, spares) else {
        let crate::entities::Entities { store, players, .. } = &mut *lend.entities;
        let r = store.get_mut(id).and_then(|mut entity| {
            let data = players.get_mut(entity.as_ref().kind_row())?;
            Some(f(&mut entity, data, env))
        });
        env.lend = Some(lend);
        return r;
    };
    // The store and the data go out; their spares hold the places.
    std::mem::swap(&mut lend.entities.store, &mut *spares.store);
    if let Some(slot) = lend.entities.players.get_mut(row) {
        std::mem::swap(slot, &mut *spares.player);
    }
    lend.out = Some(row);
    env.lend = Some(lend);
    let r = spares
        .store
        .get_mut(id)
        .map(|mut entity| f(&mut entity, &mut spares.player, env));
    #[allow(clippy::expect_used, reason = "the lend was put back into `env` above")]
    let lend = env.lend.take().expect("the lend is given back");
    lend.out = None;
    if let Some(slot) = lend.entities.players.get_mut(row) {
        std::mem::swap(slot, &mut *spares.player);
    }
    std::mem::swap(&mut lend.entities.store, &mut *spares.store);
    *lend.spares = Some(spares);
    env.lend = Some(lend);
    r
}

/// Runs `f` with the whole world while the ticking player's store and data are back in it
/// ([`with_player`]); `None` for `f` when nothing is lent.
pub(super) fn lend_world<R>(
    env: &mut Env<'_>,
    entity: &mut EntityMut<'_>,
    player: &mut PlayerData,
    f: impl FnOnce(Option<crate::hooks::HookWorld<'_>>) -> R,
) -> R {
    let Some(lend) = env.lend.as_deref_mut() else {
        return f(None);
    };
    let Some(row) = lend.out else {
        return f(None);
    };
    entity.swap_store(&mut lend.entities.store);
    if let Some(slot) = lend.entities.players.get_mut(row) {
        std::mem::swap(slot, player);
    }
    let r = f(Some(crate::hooks::HookWorld::split(
        lend.level,
        lend.entities,
    )));
    if let Some(slot) = lend.entities.players.get_mut(row) {
        std::mem::swap(slot, player);
    }
    entity.swap_store(&mut lend.entities.store);
    r
}
