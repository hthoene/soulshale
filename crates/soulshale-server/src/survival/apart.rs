//! What a plugin does to a player in an event that lends the entities apart from their level
//! (the damage of another entity in the tick): as on Paper the player is hurt or dies inside the
//! call, so the plugin finds its inventory dropped. What this leaves for the level (the drops,
//! the packets, the kill) waits for the world's next apply point.

use std::sync::Arc;

use soulshale_base::random::LegacyRandom;
use soulshale_game::entities::Entities;
use soulshale_game::hooks::{DamageWorld, GameHooks};
use soulshale_game::level::Level;
use soulshale_game::survival::{DamageSource, Effect, PlayerHurt};
use soulshale_world::entity::EntityId;

use super::{HurtSite, WorldSurvival, attackers_of};
use crate::global::Global;

impl WorldSurvival {
    /// Hurts the player `id` of `entities` by `hurt`, or kills it at once without a hurt
    /// (`die(generic)`). Whether it was hurt or died, and what is left for the level
    /// ([`Self::deliver_hurt`]).
    pub(crate) fn hurt_apart(
        level: &Level,
        entities: &mut Entities,
        global: &Global,
        dimension: &str,
        id: EntityId,
        hurt: Option<(DamageSource, f32)>,
    ) -> (bool, Vec<Effect>) {
        let mut out = Vec::new();
        let Some(uuid) = entities.store.get(id).map(|e| e.uuid()) else {
            return (false, out);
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
                return (false, out);
            };
            if p.survival.is_dead_or_dying() {
                return (false, out);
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
            match site.step(level, entities, &mut random, &mut out, id, &mut hurt) {
                Some(None) => {
                    hurt.ask(
                        hooks,
                        &global.world.level.damage_types,
                        DamageWorld::Split(Some(level), entities),
                    );
                    if entities.store.get(id).is_none_or(|e| e.uuid() != uuid) {
                        return (false, out);
                    }
                }
                done => return (done.flatten().unwrap_or(false), out),
            }
        }
    }
    /// Delivers what [`Self::hurt_apart`] left, on the whole level.
    pub(crate) fn deliver_apart(
        level: &mut Level,
        global: &Global,
        frame: &Arc<crate::frame::Frame>,
        dimension: &str,
        mut effects: Vec<Effect>,
    ) {
        Self::deliver_hurt(level, global, frame, dimension, &mut effects);
        super::post_game_events(level, &effects);
    }
}
