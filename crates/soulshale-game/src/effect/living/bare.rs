//! The players and mobs that effects are added to outside their ticks (beacons, conduits,
//! bosses): no world, the packets follow with the entity's next tick.

use soulshale_data::entity::EntityTypeId;

use crate::effect::attribute::Attribute;
use soulshale_world::entity::EntityId;

use crate::effect::active::{EffectChange, EffectVerdict};
use crate::effect::{ActiveEffects, EffectHost, HurtKind};
use crate::player::PlayerData;

/// A player as the target of effects added outside its tick and without the world's
/// environment (beacons, conduits, bosses): only effects that need no damage or food; the
/// sound is queued for the player's next sync.
pub(super) struct BareHost<'a> {
    pub(super) player: &'a mut PlayerData,
    pub(super) gate: Option<Gate>,
}

/// The plugin hooks of a bare host's entity, while a plugin listens to
/// `ENTITY_POTION_EFFECT`: no world to read meanwhile.
pub(super) struct Gate {
    pub(super) hooks: std::sync::Arc<dyn crate::hooks::GameHooks + Send>,
    pub(super) uuid: u128,
    pub(super) kind: &'static str,
    /// The UUID of the entity that applies the effect.
    pub(super) source: u128,
}

impl Gate {
    /// The gate of the entity `id` of `ents` with the `source` that applies the effect;
    /// `None` while no plugin listens.
    pub(super) fn of(
        ents: &crate::entities::Entities,
        id: soulshale_world::entity::EntityId,
        source: Option<soulshale_world::entity::EntityId>,
    ) -> Option<Gate> {
        let hooks = ents.hooks_for(soulshale_abi::v2::events::event::ENTITY_POTION_EFFECT)?;
        let e = ents.store.get(id)?;
        Some(Gate {
            hooks,
            uuid: e.uuid(),
            kind: e.kind().name(),
            source: source
                .and_then(|s| ents.store.get(s))
                .map_or(0, |s| s.uuid()),
        })
    }

    fn fire(&self, mut change: EffectChange<'_>) -> EffectVerdict {
        change.source = self.source;
        crate::gameplay_actions::effect_change(
            &*self.hooks,
            crate::hooks::HookWorld::NONE,
            self.uuid,
            self.kind,
            change,
        )
    }
}

fn gate_fire(gate: Option<&Gate>, change: EffectChange<'_>) -> EffectVerdict {
    gate.map_or(EffectVerdict::Go { replace: true }, |g| g.fire(change))
}

impl EffectHost for BareHost<'_> {
    fn effects(&mut self) -> &mut ActiveEffects {
        &mut self.player.survival.effects
    }
    fn wants_effect_changes(&self) -> bool {
        self.gate.is_some()
    }
    fn effect_change(
        &mut self,
        change: EffectChange<'_>,
        _source: Option<EntityId>,
    ) -> EffectVerdict {
        gate_fire(self.gate.as_ref(), change)
    }
    fn health(&self) -> f32 {
        self.player.survival.health
    }
    fn max_health(&self) -> f32 {
        self.player.survival.max_health()
    }
    fn heal(&mut self, _amount: f32, _reason: u32) {}
    fn hurt(&mut self, _kind: HurtKind, _amount: f32) -> bool {
        false
    }
    fn absorption(&self) -> f32 {
        self.player.survival.absorption
    }
    fn set_absorption(&mut self, amount: f32) {
        let max = self.player.survival.max_absorption();
        self.player.survival.absorption = amount.clamp(0.0, max);
    }
    fn inverted_heal_and_harm(&self) -> bool {
        false
    }
    fn tick_count(&self) -> i32 {
        self.player.survival.tick_count
    }
    fn play_sound(&mut self, sound: &str) {
        self.player.survival.effects.push_sound(sound);
    }
}

/// A mob as the target of effects added outside its tick (see [`BareHost`]); the sync follows
/// with the mob's next tick.
pub(super) struct BareMobHost<'a> {
    pub(super) m: &'a mut crate::mob::MobData,
    pub(super) kind: EntityTypeId,
    pub(super) gate: Option<Gate>,
}

impl EffectHost for BareMobHost<'_> {
    fn effects(&mut self) -> &mut ActiveEffects {
        &mut self.m.effects
    }
    fn wants_effect_changes(&self) -> bool {
        self.gate.is_some()
    }
    fn effect_change(
        &mut self,
        change: EffectChange<'_>,
        _source: Option<EntityId>,
    ) -> EffectVerdict {
        gate_fire(self.gate.as_ref(), change)
    }
    fn health(&self) -> f32 {
        self.m.health
    }
    fn max_health(&self) -> f32 {
        self.m.attrs.max_health as f32
    }
    fn heal(&mut self, _amount: f32, _reason: u32) {}
    fn hurt(&mut self, _kind: HurtKind, _amount: f32) -> bool {
        false
    }
    fn absorption(&self) -> f32 {
        self.m.absorption
    }
    fn set_absorption(&mut self, amount: f32) {
        let max = self.m.effects.attribute(Attribute::MAX_ABSORPTION, 0.0);
        let amount = amount.clamp(0.0, max as f32);
        self.m.absorption = amount;
    }
    fn inverted_heal_and_harm(&self) -> bool {
        crate::effect::inverted_heal_and_harm(self.kind)
    }
    fn tick_count(&self) -> i32 {
        self.m.tick_count
    }
    fn play_sound(&mut self, sound: &str) {
        // Played with the mob's next tick ([`send_to_passengers`]).
        self.m.effects.push_sound(sound);
    }
}
