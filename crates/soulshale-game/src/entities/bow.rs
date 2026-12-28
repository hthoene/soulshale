//! Bukkit's `EntityShootBowEvent`: a projectile made but not yet in the world, and what became
//! of it.

use soulshale_world::entity::EntityId;

use crate::hooks::{Event, EventKind, event_item};
use crate::item::ItemStack;

/// What became of a projectile about to fly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shot {
    /// It flies.
    Flies(EntityId),
    /// A plugin put another entity in its place: it is gone, the shot counts.
    Replaced,
    /// A plugin removed it or cancelled its spawn or launch: the ammunition is spent, the weapon
    /// takes no damage and the volley ends.
    Removed,
    /// The shot was cancelled.
    Cancelled,
}

impl Shot {
    /// The projectile that flies.
    pub fn projectile(self) -> Option<EntityId> {
        match self {
            Shot::Flies(id) => Some(id),
            _ => None,
        }
    }
}

/// Bukkit's `EntityShootBowEvent` of `shooter` firing `projectile` from `weapon` (the hand that
/// holds it, the main hand otherwise) with `force`: a bow's draw (0 to 1) or a crossbow's
/// projectile speed. The projectile is made but not added yet ([`Entities::unadded`]): handlers
/// read, write and replace it. Only [`Shot::Flies`] leaves it in the store.
///
/// [`Entities::unadded`]: crate::state::Entities::unadded
pub fn shoot_bow_of(
    ents: &mut crate::state::Entities,
    level: Option<&crate::state::Level>,
    shooter: EntityId,
    weapon: &ItemStack,
    ammo: &ItemStack,
    projectile: EntityId,
    force: f32,
) -> Shot {
    let Some(hooks) = ents.hooks_for(EventKind::EntityShootBow) else {
        return Shot::Flies(projectile);
    };
    let Some(mut ev) = bow_event(ents, shooter, weapon, ammo, projectile, force) else {
        return Shot::Flies(projectile);
    };
    ents.unadded.push(projectile);
    hooks.event_entities(level, ents, &mut ev);
    ents.unadded.pop();
    bow_shot(ents, &ev, projectile)
}

/// The event of [`shoot_bow_of`] for its handlers; `None` when one of the two is gone.
pub(crate) fn bow_event(
    ents: &crate::state::Entities,
    shooter: EntityId,
    weapon: &ItemStack,
    ammo: &ItemStack,
    projectile: EntityId,
    force: f32,
) -> Option<Event> {
    use crate::item::EquipmentSlot;
    let of = |id| ents.store.get(id).map(|e| (e.uuid(), e.kind().name()));
    let ((uuid, kind), (shot, shot_kind)) = (of(shooter)?, of(projectile)?);
    // The weapon as its holder has it now: a volley's earlier shots wore it.
    let hands = if let Some(p) = ents.player(shooter) {
        Some((p.inventory.selected_item(), &p.inventory.offhand))
    } else {
        ents.mob(shooter).map(|m| {
            let of = |slot| m.equipment.get(slot);
            (of(EquipmentSlot::MainHand), of(EquipmentSlot::OffHand))
        })
    };
    let (weapon, off) = match hands {
        Some((main, _)) if main.item == weapon.item => (main, false),
        Some((_, off)) if off.item == weapon.item => (off, true),
        _ => (weapon, false),
    };
    Some(Event {
        entity: uuid,
        entity_type: kind.to_owned(),
        item: event_item(weapon),
        other_item: event_item(ammo),
        other: shot,
        other_type: shot_kind.to_owned(),
        cause: if off {
            crate::hooks::codes::hand::OFF
        } else {
            crate::hooks::codes::hand::MAIN
        },
        amount: f64::from(force),
        ..Event::new(EventKind::EntityShootBow)
    })
}

/// What the handlers of [`bow_event`] made of the shot; a projectile that does not fly is gone.
pub(crate) fn bow_shot(
    ents: &mut crate::state::Entities,
    ev: &Event,
    projectile: EntityId,
) -> Shot {
    let shot = ents.store.get(projectile).map(|e| e.uuid());
    let left = if ev.cancelled {
        Shot::Cancelled
    } else if shot.is_some_and(|shot| ev.other != shot) {
        Shot::Replaced
    } else if ents.store.contains(projectile) {
        return Shot::Flies(projectile);
    } else {
        Shot::Removed
    };
    ents.despawn_unspawned(projectile);
    left
}
