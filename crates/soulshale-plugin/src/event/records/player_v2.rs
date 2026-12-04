//! Generated from the ABI's definition of the events by `tests/generated.rs`: do not edit.

#![allow(clippy::doc_markdown, reason = "the documentation is the definition's")]
#![allow(clippy::elidable_lifetime_names, reason = "generated uniformly for records with and without borrowed fields")]

use soulshale_abi::v2 as abi;

use crate::event::Event;

///  `PLAYER_CUSTOM_CLICK`. Since 2.1.
///
/// The record of [`PlayerCustomClick`](super::super::PlayerCustomClick).
#[derive(Debug)]
pub struct CustomClickEvent<'a> {
    raw: &'a mut abi::events::CustomClickEvent,
}

impl<'a> Event<'a> for CustomClickEvent<'a> {
    type Raw = abi::events::CustomClickEvent;

    fn wrap(raw: &'a mut abi::events::CustomClickEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> CustomClickEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::CustomClickEvent {
        self.raw
    }

    ///  The player.
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  The action's id, e.g. `myplugin:confirm`.
    pub fn id(&self) -> &'a str {
        // SAFETY: the host's strings are valid during the handler.
        unsafe { crate::text::str(self.raw.id) }
    }

    ///  The action's payload as SNBT (a dialog's inputs as a compound); empty without one.
    pub fn payload(&self) -> &'a str {
        // SAFETY: the host's strings are valid during the handler.
        unsafe { crate::text::str(self.raw.payload) }
    }
}

///  `PLAYER_FOOD_LEVEL_CHANGE`. Since 2.2.
///
/// The record of [`PlayerFoodLevelChange`](super::super::PlayerFoodLevelChange).
#[derive(Debug)]
pub struct FoodLevelEvent<'a> {
    raw: &'a mut abi::events::FoodLevelEvent,
}

impl<'a> Event<'a> for FoodLevelEvent<'a> {
    type Raw = abi::events::FoodLevelEvent;

    fn wrap(raw: &'a mut abi::events::FoodLevelEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> FoodLevelEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::FoodLevelEvent {
        self.raw
    }

    ///  The player.
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  The new food level (may be above 20 when eating; the server clamps it);
    ///  changeable.
    pub fn food_level(&self) -> i32 {
        self.raw.food_level
    }

    /// Changes `food_level`.
    pub fn set_food_level(&mut self, value: i32) {
        self.raw.food_level = value;
    }

    ///  The food item eaten; empty for exhaustion, the Saturation effect and cake.
    pub fn item(&self) -> crate::event::ItemRef<'a> {
        crate::event::ItemRef::new(self.raw.item)
    }
}

///  `PLAYER_BUCKET`. Since 2.2.
///
/// The record of [`PlayerBucket`](super::super::PlayerBucket).
#[derive(Debug)]
pub struct BucketEvent<'a> {
    raw: &'a mut abi::events::BucketEvent,
}

impl<'a> Event<'a> for BucketEvent<'a> {
    type Raw = abi::events::BucketEvent;

    fn wrap(raw: &'a mut abi::events::BucketEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> BucketEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::BucketEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The player.
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  One of `bucket_action`.
    pub fn action(&self) -> u32 {
        self.raw.action
    }

    ///  One of `hand`.
    pub fn hand(&self) -> u32 {
        self.raw.hand
    }

    ///  The block the fluid goes into (`EMPTY`) or comes from (`FILL`).
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  The block clicked.
    pub fn clicked(&self) -> abi::BlockPos {
        self.raw.clicked
    }

    ///  The face clicked, one of `face`.
    pub fn face(&self) -> u32 {
        self.raw.face
    }

    ///  The bucket in the hand.
    pub fn bucket(&self) -> crate::event::ItemRef<'a> {
        crate::event::ItemRef::new(self.raw.bucket)
    }

    ///  What the hand holds afterwards; changeable (write another stack, which the
    ///  host copies, or change this one).
    pub fn result(&self) -> crate::event::ItemRef<'a> {
        crate::event::ItemRef::new(self.raw.result)
    }
}

///  `PLAYER_LOCALE_CHANGE`. Since 2.2.
///
/// The record of [`PlayerLocaleChange`](super::super::PlayerLocaleChange).
#[derive(Debug)]
pub struct LocaleChangeEvent<'a> {
    raw: &'a mut abi::events::LocaleChangeEvent,
}

impl<'a> Event<'a> for LocaleChangeEvent<'a> {
    type Raw = abi::events::LocaleChangeEvent;

    fn wrap(raw: &'a mut abi::events::LocaleChangeEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> LocaleChangeEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::LocaleChangeEvent {
        self.raw
    }

    ///  The player.
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  The new language, e.g. `en_us`.
    pub fn locale(&self) -> &'a str {
        // SAFETY: the host's strings are valid during the handler.
        unsafe { crate::text::str(self.raw.locale) }
    }
}

///  `PLAYER_PICKUP_ARROW`. Since 2.2.
///
/// The record of [`PlayerPickupArrow`](super::super::PlayerPickupArrow).
#[derive(Debug)]
pub struct PickupArrowEvent<'a> {
    raw: &'a mut abi::events::PickupArrowEvent,
}

impl<'a> Event<'a> for PickupArrowEvent<'a> {
    type Raw = abi::events::PickupArrowEvent;

    fn wrap(raw: &'a mut abi::events::PickupArrowEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> PickupArrowEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::PickupArrowEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The player.
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  The arrow or trident.
    pub fn arrow(&self) -> abi::Uuid {
        self.raw.arrow
    }

    ///  The stack the player gets.
    pub fn item(&self) -> crate::event::ItemRef<'a> {
        crate::event::ItemRef::new(self.raw.item)
    }
}

///  `PLAYER_EGG_THROW`. Since 2.2.
///
/// The record of [`PlayerEggThrow`](super::super::PlayerEggThrow).
#[derive(Debug)]
pub struct EggThrowEvent<'a> {
    raw: &'a mut abi::events::EggThrowEvent,
}

impl<'a> Event<'a> for EggThrowEvent<'a> {
    type Raw = abi::events::EggThrowEvent;

    fn wrap(raw: &'a mut abi::events::EggThrowEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> EggThrowEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::EggThrowEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The player who threw it.
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  The egg.
    pub fn egg(&self) -> abi::Uuid {
        self.raw.egg
    }

    ///  Whether mobs hatch; changeable.
    pub fn hatching(&self) -> bool {
        self.raw.hatching != 0
    }

    /// Changes `hatching`.
    pub fn set_hatching(&mut self, value: bool) {
        self.raw.hatching = abi::Bool::from(value);
    }

    ///  How many hatch; changeable.
    pub fn hatches(&self) -> u32 {
        self.raw.hatches
    }

    /// Changes `hatches`.
    pub fn set_hatches(&mut self, value: u32) {
        self.raw.hatches = value;
    }

    ///  The entity type that hatches, e.g. the key of `minecraft:chicken`; changeable
    ///  (another mob hatches as an adult).
    pub fn hatch_type(&self) -> abi::Key {
        self.raw.hatch_type
    }

    /// Changes `hatch_type`.
    pub fn set_hatch_type(&mut self, value: abi::Key) {
        self.raw.hatch_type = value;
    }
}

///  `PLAYER_RECIPE_BOOK_CLICK`. Since 2.2.
///
/// The record of [`PlayerRecipeBookClick`](super::super::PlayerRecipeBookClick).
#[derive(Debug)]
pub struct RecipeBookClickEvent<'a> {
    raw: &'a mut abi::events::RecipeBookClickEvent,
}

impl<'a> Event<'a> for RecipeBookClickEvent<'a> {
    type Raw = abi::events::RecipeBookClickEvent;

    fn wrap(raw: &'a mut abi::events::RecipeBookClickEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> RecipeBookClickEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::RecipeBookClickEvent {
        self.raw
    }

    ///  The player.
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  The recipe, e.g. `minecraft:oak_planks`.
    pub fn recipe(&self) -> &'a str {
        // SAFETY: the host's strings are valid during the handler.
        unsafe { crate::text::str(self.raw.recipe) }
    }

    ///  Whether as many as possible are placed (shift click); changeable.
    pub fn make_all(&self) -> bool {
        self.raw.make_all != 0
    }

    /// Changes `make_all`.
    pub fn set_make_all(&mut self, value: bool) {
        self.raw.make_all = abi::Bool::from(value);
    }
}

///  `PLAYER_ADVANCEMENT_CRITERION`. Since 2.2.
///
/// The record of [`PlayerAdvancementCriterion`](super::super::PlayerAdvancementCriterion).
#[derive(Debug)]
pub struct AdvancementCriterionEvent<'a> {
    raw: &'a mut abi::events::AdvancementCriterionEvent,
}

impl<'a> Event<'a> for AdvancementCriterionEvent<'a> {
    type Raw = abi::events::AdvancementCriterionEvent;

    fn wrap(raw: &'a mut abi::events::AdvancementCriterionEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> AdvancementCriterionEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::AdvancementCriterionEvent {
        self.raw
    }

    ///  The player.
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  The advancement, e.g. `minecraft:story/mine_stone`.
    pub fn advancement(&self) -> &'a str {
        // SAFETY: the host's strings are valid during the handler.
        unsafe { crate::text::str(self.raw.advancement) }
    }

    ///  The criterion's name.
    pub fn criterion(&self) -> &'a str {
        // SAFETY: the host's strings are valid during the handler.
        unsafe { crate::text::str(self.raw.criterion) }
    }
}
