//! What a plugin does to a player in an event that lends the entities apart from their level
//! (the damage of another entity in the tick): as on Paper the player is hurt or dies inside the
//! call, so the plugin finds its inventory dropped. What this leaves for the level (the drops,
//! the packets, the kill) waits for the world's next apply point.

use std::sync::Arc;

use soulshale_base::Vec3;
use soulshale_base::random::LegacyRandom;
use soulshale_game::entities::Entities;
use soulshale_game::hooks::{DamageWorld, GameHooks};
use soulshale_game::level::Level;
use soulshale_game::survival::{DamageSource, PlayerHurt};
use soulshale_plugin_bridge::{DeadMenu, HurtRest};
use soulshale_world::entity::EntityId;

use super::{HurtSite, WorldSurvival, attackers_of};
use crate::global::Global;

impl WorldSurvival {
    /// Hurts the player `id` of `entities` by `hurt`, or kills it at once without a hurt
    /// (`die(generic)`). Whether it was hurt, and what is left for the level
    /// ([`Self::deliver_hurt`]).
    pub(crate) fn hurt_apart(
        level: &Level,
        entities: &mut Entities,
        global: &Global,
        dimension: &str,
        id: EntityId,
        hurt: Option<(DamageSource, f32)>,
    ) -> (bool, HurtRest) {
        let mut rest = HurtRest::default();
        let Some(uuid) = entities.store.get(id).map(|e| e.uuid()) else {
            return (false, rest);
        };
        let mut hurt = if let Some((source, amount)) = hurt {
            let attackers = attackers_of(entities, global, &source);
            PlayerHurt::new(
                uuid,
                source,
                amount,
                attackers,
                soulshale_game::survival::SourceNames::default(),
            )
        } else {
            let Some(p) = entities.player_mut(id) else {
                return (false, rest);
            };
            if p.survival.is_dead_or_dying() {
                return (false, rest);
            }
            p.survival.health = 0.0;
            let generic = global.world.level.damage_types.generic;
            PlayerHurt::die(uuid, DamageSource::of(generic))
        };
        let installed: Option<Arc<_>> = level.hooks().cloned();
        let fallback;
        let hooks: &dyn GameHooks = if let Some(hooks) = &installed {
            &**hooks
        } else {
            fallback = crate::plugins::hooks(global, dimension);
            &fallback
        };
        // The level's own random is in use by the step the event interrupts.
        let mut random = LegacyRandom::new(level.seeds.unique());
        let mut site = HurtSite::new(global, dimension, hooks);
        loop {
            match site.step(
                level,
                entities,
                &mut random,
                &mut rest.effects,
                id,
                &mut hurt,
            ) {
                Some(None) => {
                    hurt.ask(
                        hooks,
                        &global.world.level.damage_types,
                        DamageWorld::Split(Some(level), entities),
                    );
                    if entities.store.get(id).is_none_or(|e| e.uuid() != uuid) {
                        return (false, rest);
                    }
                }
                done => {
                    // A death without a hurt answers false too.
                    rest.menu = menu_of_dead(entities, id);
                    return (done.flatten().unwrap_or(false), rest);
                }
            }
        }
    }

    /// Delivers what [`Self::hurt_apart`] left, on the whole level.
    pub(crate) fn deliver_apart(
        level: &mut Level,
        global: &Global,
        frame: &Arc<crate::frame::Frame>,
        dimension: &str,
        rest: HurtRest,
    ) {
        let HurtRest { mut effects, menu } = rest;
        if let Some(menu) = menu {
            give_menu_back(level, menu);
        }
        Self::deliver_hurt(level, global, frame, dimension, &mut effects);
        super::post_game_events(level, &effects);
    }
}

/// Takes the open menu of the player `id` when it is dead: a plugin that reads its cursor or the
/// menu's own slots now would copy what drops as the menu closes. A menu of another world stays.
fn menu_of_dead(entities: &mut Entities, id: EntityId) -> Option<DeadMenu> {
    let (player, pos) = entities.store.get(id).map(|e| (e.uuid(), e.pos()))?;
    let data = entities.player_mut(id)?;
    if !data.survival.is_dead_or_dying() {
        return None;
    }
    let menu = (data.inventory.container).take_if(|m| m.remote.is_none())?;
    Some(DeadMenu { player, pos, menu })
}

/// Gives the dead player its menu back, which closes with the rest of the death. Where the player
/// left the level or has another menu since then, it closes here and what it held drops where the
/// player died.
fn give_menu_back(level: &mut Level, dead: DeadMenu) {
    let DeadMenu { player, pos, menu } = dead;
    let id = level.entities.player_by_uuid(player);
    if let Some(data) = id.and_then(|id| level.entities.player_mut(id))
        && data.inventory.container.is_none()
    {
        data.inventory.container = Some(menu);
        return;
    }
    for drop in soulshale_game::menu::close_orphan(level, *menu) {
        soulshale_game::block::spawn_item(level, pos, drop.stack, Vec3::ZERO, 40, None);
    }
}
