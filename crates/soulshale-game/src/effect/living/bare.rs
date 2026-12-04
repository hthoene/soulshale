//! The players and mobs that effects are added to outside their ticks (beacons, conduits,
//! bosses): no world, the packets follow with the entity's next tick.

use soulshale_data::entity::EntityTypeId;

use crate::effect::attribute::Attribute;
use crate::effect::{ActiveEffects, EffectHost, HurtKind};
use crate::player::PlayerData;

/// A player as the target of effects added outside its tick and without the world's
/// environment (beacons, conduits, bosses): only effects that need no damage or food; the
/// sound is queued for the player's next sync.
pub(super) struct BareHost<'a> {
    pub(super) player: &'a mut PlayerData,
}

impl EffectHost for BareHost<'_> {
    fn effects(&mut self) -> &mut ActiveEffects {
        &mut self.player.survival.effects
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
}

impl EffectHost for BareMobHost<'_> {
    fn effects(&mut self) -> &mut ActiveEffects {
        &mut self.m.effects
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
