use soulshale_data::entity::{EntityTypeId, ids};
use soulshale_nbt::Compound;

/// The kind data of a decoration entity.
#[derive(Clone, Debug, PartialEq, soulshale_macros::CutTracked)]
pub enum DecorData {
    /// `item_frame` and `glow_item_frame`.
    Frame(Box<hanging::Frame>),
    Painting(hanging::Painting),
    Cushion(cushion::Cushion),
    /// `Marker`: no data, never sent to clients.
    Marker,
    Interaction(Box<display::Interaction>),
    /// `block_display`, `item_display` and `text_display`.
    Display(Box<display::Display>),
}

/// A decoration entity: its kind data and the `Entity` fields it keeps.
#[derive(Clone, Debug, soulshale_macros::CutTracked)]
pub struct Decor {
    pub data: DecorData,
    /// `getCustomName` as network NBT.
    pub name: Option<Box<[u8]>>,
    /// `isCustomNameVisible`.
    pub name_visible: bool,
    /// `isSilent`.
    pub silent: bool,
    /// `isInvulnerable`.
    pub invulnerable: bool,
    /// `tickCount`.
    pub tick_count: i32,
    /// The stored fields the game does not model (custom data, fire, …), written back.
    pub extra: crate::state::cut::Tracked<Compound>,
    /// The entity's own random (`Entity.random`, seeded from the entity seed stream).
    pub random: soulshale_base::random::LegacyRandom,
}
pub(crate) mod cushion;
pub(crate) mod display;
pub(crate) mod hanging;
pub(crate) mod stand;

/// Whether entities of `kind` keep their data in the decor store.
#[inline]
pub fn is_decor_kind(kind: EntityTypeId) -> bool {
    kind == ids::ITEM_FRAME
        || kind == ids::GLOW_ITEM_FRAME
        || kind == ids::PAINTING
        || kind == ids::CUSHION
        || kind == ids::MARKER
        || kind == ids::INTERACTION
        || display::is_display_kind(kind)
}
