use crate::item::ItemStack;
use soulshale_base::Vec3;
use soulshale_data::entity::{ENTITY_TYPES, EntityTypeId, ids};
use soulshale_world::entity::EntityId;

/// The projectile kinds of the store.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MissileKind {
    /// `SmallFireball` (blazes).
    SmallFireball,
    /// `LargeFireball` (ghasts).
    Fireball,
    ShulkerBullet,
    EvokerFangs,
    /// `ThrownSplashPotion` (witches).
    SplashPotion,
    /// `ThrownLingeringPotion`.
    LingeringPotion,
    LlamaSpit,
    Snowball,
    /// `IceBall` (players, frostbites).
    IceBall,
    /// `ThrownEnderpearl` (players).
    EnderPearl,
    /// `ThrownEgg`.
    Egg,
    /// `ThrownExperienceBottle`.
    ExperienceBottle,
    /// `EyeOfEnder` (no `Projectile`, but it flies like one).
    EyeOfEnder,
    /// `FireworkRocketEntity`.
    FireworkRocket,
    /// `FishingHook`.
    FishingBobber,
    /// `ThrownTrident` (drowned).
    Trident,
    WindCharge,
    BreezeWindCharge,
}

/// The data of a projectile. The fields beyond the common ones are used as each kind needs
/// them; the owning family documents its use.
#[derive(Clone, Debug, soulshale_macros::CutTracked)]
pub struct MissileData {
    pub kind: MissileKind,
    /// The entity that shot it (`Projectile.owner`), when loaded; looked up again by
    /// `owner_uuid` every tick ([`resolve_owner`]).
    pub owner: Option<EntityId>,
    /// The owner's UUID (`EntityReference`; kept when the owner is not loaded).
    pub owner_uuid: Option<u128>,
    /// `leftOwner`.
    pub left_owner: bool,
    /// The ticks of its flight (`life`): a rocket's is saved, an eye's starts again with a target.
    pub life: i32,
    /// `tickCount` (not saved).
    pub tick_count: i32,
    /// The fluid contact of the last `baseTick`. A fresh throw starts in air.
    pub fluids: crate::state::motion::FluidTracking,
    /// `fallDistance` of throwables (`applyEffectsFromBlocks`, not saved).
    pub fall_distance: f64,
    /// The item it shows or carries (snowball, potion, trident, fireball item).
    pub item: crate::state::cut::Tracked<ItemStack>,
    /// `AbstractHurtingProjectile.accelerationPower`.
    pub acceleration: f64,
    /// Explosion power of large fireballs (`ExplosionPower`).
    pub explosion_power: i32,
    /// The target of a shulker bullet or the attack target of fangs.
    pub target: Option<EntityId>,
    pub target_uuid: Option<u128>,
    /// The `Presence::lives` of the player a firework rocket is attached
    /// to (with `target_uuid`): the rocket follows that player object across worlds.
    pub target_lives: u32,
    /// Kind specific integers (bullet flight steps and direction, fang warmup, trident
    /// loyalty and return state).
    pub ints: [i32; 4],
    /// A kind specific vector (bullet target deltas).
    pub vec: Vec3,
    /// `inGround` of tridents.
    pub in_ground: bool,
    /// Removed during its tick; the world despawns it afterwards.
    pub removed: bool,
    /// `hasBeenShot`: the `PROJECTILE_SHOOT` game event was posted.
    pub has_been_shot: bool,
    /// The state of its own random ([`soulshale_base::random::LegacyRandom::state`]); the
    /// shooter seeds it with [`new_projectile_random`].
    pub random_state: i64,
    /// `AbstractArrow.pickup` of tridents: 0 disallowed, 1 allowed, 2 creative only.
    pub pickup: u8,
    /// The state of a fishing bobber.
    pub bobber: Option<Box<crate::state::fishing::Bobber>>,
    /// `Projectile.lastDeflectedBy`.
    pub last_deflected: Option<EntityId>,
    /// `AbstractArrow.shakeTime` of tridents: no pickup while above 0.
    pub shake: u8,
    /// `AbstractArrow.soundEvent` of tridents is `entity.arrow.hit` (after the first landing).
    pub arrow_hit_sound: bool,
    /// `ThrownTrident.ID_FOIL`: `hasFoil()` of the thrown item (never set again after a load).
    pub foil: bool,
    /// `AbstractArrow.baseDamage` of tridents (`damage`; the hit itself deals 8).
    pub base_damage: f64,
}

/// What a projectile is about to hit, for [`hit_event`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HitWhat {
    /// An entity.
    Entity(EntityId),
    /// A block, at a point on it.
    Block(soulshale_base::BlockPos, Vec3),
}

/// The kind of each entity type: every ticking entity asks for it.
static BY_TYPE: [Option<MissileKind>; ENTITY_TYPES.len()] = {
    let mut kinds = [None; ENTITY_TYPES.len()];
    let mut i = 0;
    while i < MissileKind::ALL.len() {
        let kind = MissileKind::ALL[i];
        kinds[kind.type_id().0 as usize] = Some(kind);
        i += 1;
    }
    kinds
};

impl MissileKind {
    pub const ALL: [MissileKind; 18] = [
        MissileKind::SmallFireball,
        MissileKind::Fireball,
        MissileKind::ShulkerBullet,
        MissileKind::EvokerFangs,
        MissileKind::SplashPotion,
        MissileKind::LingeringPotion,
        MissileKind::LlamaSpit,
        MissileKind::Snowball,
        MissileKind::IceBall,
        MissileKind::EnderPearl,
        MissileKind::Egg,
        MissileKind::ExperienceBottle,
        MissileKind::EyeOfEnder,
        MissileKind::FireworkRocket,
        MissileKind::FishingBobber,
        MissileKind::Trident,
        MissileKind::WindCharge,
        MissileKind::BreezeWindCharge,
    ];

    /// The entity type.
    pub const fn type_id(self) -> EntityTypeId {
        match self {
            MissileKind::SmallFireball => ids::SMALL_FIREBALL,
            MissileKind::Fireball => ids::FIREBALL,
            MissileKind::ShulkerBullet => ids::SHULKER_BULLET,
            MissileKind::EvokerFangs => ids::EVOKER_FANGS,
            MissileKind::SplashPotion => ids::SPLASH_POTION,
            MissileKind::LingeringPotion => ids::LINGERING_POTION,
            MissileKind::LlamaSpit => ids::LLAMA_SPIT,
            MissileKind::Snowball => ids::SNOWBALL,
            MissileKind::IceBall => ids::ICE_BALL,
            MissileKind::EnderPearl => ids::ENDER_PEARL,
            MissileKind::Egg => ids::EGG,
            MissileKind::ExperienceBottle => ids::EXPERIENCE_BOTTLE,
            MissileKind::EyeOfEnder => ids::EYE_OF_ENDER,
            MissileKind::FireworkRocket => ids::FIREWORK_ROCKET,
            MissileKind::FishingBobber => ids::FISHING_BOBBER,
            MissileKind::Trident => ids::TRIDENT,
            MissileKind::WindCharge => ids::WIND_CHARGE,
            MissileKind::BreezeWindCharge => ids::BREEZE_WIND_CHARGE,
        }
    }

    /// The kind of an entity type.
    pub fn of(t: EntityTypeId) -> Option<MissileKind> {
        BY_TYPE.get(usize::from(t.0)).copied().flatten()
    }
}

/// Whether entities of `t` keep their data in the missile store. Thrown potions are special
/// entities ([`crate::effect::thrown`]), not missiles.
pub fn is_missile_kind(t: EntityTypeId) -> bool {
    MissileKind::of(t).is_some() && !crate::state::effect::thrown::is_thrown_potion(t)
}
