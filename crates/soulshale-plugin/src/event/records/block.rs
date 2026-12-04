//! Generated from the ABI's definition of the events by `tests/generated.rs`: do not edit.

#![allow(clippy::doc_markdown, reason = "the documentation is the definition's")]
#![allow(clippy::elidable_lifetime_names, reason = "generated uniformly for records with and without borrowed fields")]

use soulshale_abi::v2 as abi;

use crate::event::Event;

///  `BLOCK_DROP`.
///
/// The record of [`BlockDrop`](super::super::BlockDrop).
#[derive(Debug)]
pub struct BlockDropEvent<'a> {
    raw: &'a mut abi::events::BlockDropEvent,
}

impl<'a> Event<'a> for BlockDropEvent<'a> {
    type Raw = abi::events::BlockDropEvent;

    fn wrap(raw: &'a mut abi::events::BlockDropEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> BlockDropEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::BlockDropEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  Who broke it (`Uuid::NIL` for none).
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  The block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  The broken state.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  The drops.
    pub fn drops(&self) -> Vec<crate::event::ItemRef<'a>> {
        // SAFETY: the host's list is valid during the handler.
        unsafe { crate::event::slice(self.raw.drops) }.iter().map(|&h| crate::event::ItemRef::new(h)).collect()
    }

    ///  Replaces the drops.
    pub fn set_drops(&mut self, items: &[abi::ItemStack]) {
        crate::event::set_items(self.raw.drops_out, items);
    }

    ///  The experience; changeable.
    pub fn experience(&self) -> i32 {
        self.raw.experience
    }

    /// Changes `experience`.
    pub fn set_experience(&mut self, value: i32) {
        self.raw.experience = value;
    }
}

///  `BLOCK_GROW`, `BLOCK_FORM`, `BLOCK_SPREAD`, `BLOCK_FADE`, `LEAVES_DECAY` and
///  `BLOCK_BURN`.
///
/// The record of [`BlockGrow`](super::super::BlockGrow), [`BlockForm`](super::super::BlockForm), [`BlockSpread`](super::super::BlockSpread), [`BlockFade`](super::super::BlockFade), [`LeavesDecay`](super::super::LeavesDecay), [`BlockBurn`](super::super::BlockBurn), [`MoistureChange`](super::super::MoistureChange), [`FluidLevelChange`](super::super::FluidLevelChange), [`DragonEggForm`](super::super::DragonEggForm).
#[derive(Debug)]
pub struct BlockChangeEvent<'a> {
    raw: &'a mut abi::events::BlockChangeEvent,
}

impl<'a> Event<'a> for BlockChangeEvent<'a> {
    type Raw = abi::events::BlockChangeEvent;

    fn wrap(raw: &'a mut abi::events::BlockChangeEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> BlockChangeEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::BlockChangeEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state now.
    pub fn old_state(&self) -> abi::BlockState {
        self.raw.old_state
    }

    ///  The state it gets (`block_state::NONE` for leaves that decay and burnt blocks:
    ///  they become air).
    pub fn new_state(&self) -> abi::BlockState {
        self.raw.new_state
    }
}

///  `BLOCK_FLUID_FLOW`.
///
/// The record of [`BlockFluidFlow`](super::super::BlockFluidFlow).
#[derive(Debug)]
pub struct FluidFlowEvent<'a> {
    raw: &'a mut abi::events::FluidFlowEvent,
}

impl<'a> Event<'a> for FluidFlowEvent<'a> {
    type Raw = abi::events::FluidFlowEvent;

    fn wrap(raw: &'a mut abi::events::FluidFlowEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> FluidFlowEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::FluidFlowEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The block the fluid flows from.
    pub fn from(&self) -> abi::BlockPos {
        self.raw.from
    }

    ///  The block it flows into.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  That block's state now.
    pub fn old_state(&self) -> abi::BlockState {
        self.raw.old_state
    }

    ///  The state it gets.
    pub fn new_state(&self) -> abi::BlockState {
        self.raw.new_state
    }
}

///  `BLOCK_IGNITE`.
///
/// The record of [`BlockIgnite`](super::super::BlockIgnite).
#[derive(Debug)]
pub struct IgniteEvent<'a> {
    raw: &'a mut abi::events::IgniteEvent,
}

impl<'a> Event<'a> for IgniteEvent<'a> {
    type Raw = abi::events::IgniteEvent;

    fn wrap(raw: &'a mut abi::events::IgniteEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> IgniteEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::IgniteEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The fire's block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  One of `ignite_cause`.
    pub fn cause(&self) -> u32 {
        self.raw.cause
    }

    ///  The entity that caused it (`Uuid::NIL` when unknown).
    pub fn entity(&self) -> abi::Uuid {
        self.raw.entity
    }

    ///  The player that caused it (`Uuid::NIL` when unknown).
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }
}

///  `STRUCTURE_GROW`.
///
/// The record of [`StructureGrow`](super::super::StructureGrow).
#[derive(Debug)]
pub struct StructureGrowEvent<'a> {
    raw: &'a mut abi::events::StructureGrowEvent,
}

impl<'a> Event<'a> for StructureGrowEvent<'a> {
    type Raw = abi::events::StructureGrowEvent;

    fn wrap(raw: &'a mut abi::events::StructureGrowEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> StructureGrowEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::StructureGrowEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The sapling or mushroom.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  The player when bone meal did it (`Uuid::NIL` otherwise).
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }
}

///  `BLOCK_PISTON`.
///
/// The record of [`BlockPiston`](super::super::BlockPiston).
#[derive(Debug)]
pub struct PistonEvent<'a> {
    raw: &'a mut abi::events::PistonEvent,
}

impl<'a> Event<'a> for PistonEvent<'a> {
    type Raw = abi::events::PistonEvent;

    fn wrap(raw: &'a mut abi::events::PistonEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> PistonEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::PistonEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The piston.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  Whether it extends (else it retracts).
    pub fn extending(&self) -> bool {
        self.raw.extending != 0
    }

    ///  Its facing, one of `face`.
    pub fn facing(&self) -> u32 {
        self.raw.facing
    }

    ///  The blocks it moves.
    pub fn moved(&self) -> &'a [abi::BlockPos] {
        // SAFETY: the host's list is valid during the handler.
        unsafe { crate::event::slice(self.raw.moved) }
    }

    ///  The blocks it breaks.
    pub fn broken(&self) -> &'a [abi::BlockPos] {
        // SAFETY: the host's list is valid during the handler.
        unsafe { crate::event::slice(self.raw.broken) }
    }
}

///  `SIGN_CHANGE`.
///
/// The record of [`SignChange`](super::super::SignChange).
#[derive(Debug)]
pub struct SignChangeEvent<'a> {
    raw: &'a mut abi::events::SignChangeEvent,
}

impl<'a> Event<'a> for SignChangeEvent<'a> {
    type Raw = abi::events::SignChangeEvent;

    fn wrap(raw: &'a mut abi::events::SignChangeEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> SignChangeEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::SignChangeEvent {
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

    ///  The sign.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Whether the front side changes (else the back).
    pub fn front(&self) -> bool {
        self.raw.front != 0
    }

    ///  The four lines as plain text.
    pub fn lines(&self) -> Vec<&'a str> {
        // SAFETY: the host's list is valid during the handler.
        unsafe { crate::event::strs(self.raw.lines) }
    }

    ///  Replaces the lines: a JSON array of four texts (strings or components).
    pub fn set_lines(&mut self, text: &crate::Text) {
        crate::event::set_text(self.raw.lines_out, text);
    }
}

///  `BLOCK_DISPENSE`.
///
/// The record of [`BlockDispense`](super::super::BlockDispense).
#[derive(Debug)]
pub struct DispenseEvent<'a> {
    raw: &'a mut abi::events::DispenseEvent,
}

impl<'a> Event<'a> for DispenseEvent<'a> {
    type Raw = abi::events::DispenseEvent;

    fn wrap(raw: &'a mut abi::events::DispenseEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> DispenseEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::DispenseEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The dispenser or dropper.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  The stack it dispenses; changeable.
    pub fn item(&self) -> crate::event::ItemRef<'a> {
        crate::event::ItemRef::new(self.raw.item)
    }
}

///  `BLOCK_RECEIVE_GAME_EVENT`. Since 2.2.
///
/// The record of [`BlockReceiveGameEvent`](super::super::BlockReceiveGameEvent).
#[derive(Debug)]
pub struct BlockGameEvent<'a> {
    raw: &'a mut abi::events::BlockGameEvent,
}

impl<'a> Event<'a> for BlockGameEvent<'a> {
    type Raw = abi::events::BlockGameEvent;

    fn wrap(raw: &'a mut abi::events::BlockGameEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> BlockGameEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::BlockGameEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The listening block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  The game event, e.g. the key of `minecraft:step`.
    pub fn event(&self) -> abi::Key {
        self.raw.event
    }

    ///  The entity that caused it (zero for none).
    pub fn source(&self) -> abi::Uuid {
        self.raw.source
    }
}

///  `NOTE_PLAY`.
///
/// The record of [`NotePlay`](super::super::NotePlay).
#[derive(Debug)]
pub struct NotePlayEvent<'a> {
    raw: &'a mut abi::events::NotePlayEvent,
}

impl<'a> Event<'a> for NotePlayEvent<'a> {
    type Raw = abi::events::NotePlayEvent;

    fn wrap(raw: &'a mut abi::events::NotePlayEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> NotePlayEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::NotePlayEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The note block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its instrument as the block state names it, e.g. `harp`.
    pub fn instrument(&self) -> &'a str {
        // SAFETY: the host's strings are valid during the handler.
        unsafe { crate::text::str(self.raw.instrument) }
    }

    ///  The note (0 to 24); changeable.
    pub fn note(&self) -> i32 {
        self.raw.note
    }

    /// Changes `note`.
    pub fn set_note(&mut self, value: i32) {
        self.raw.note = value;
    }
}

///  `BELL_RING`.
///
/// The record of [`BellRing`](super::super::BellRing).
#[derive(Debug)]
pub struct BellRingEvent<'a> {
    raw: &'a mut abi::events::BellRingEvent,
}

impl<'a> Event<'a> for BellRingEvent<'a> {
    type Raw = abi::events::BellRingEvent;

    fn wrap(raw: &'a mut abi::events::BellRingEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> BellRingEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::BellRingEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The bell.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  The side it was hit on, one of `face`.
    pub fn face(&self) -> u32 {
        self.raw.face
    }

    ///  Who rang it (`Uuid::NIL` for redstone).
    pub fn entity(&self) -> abi::Uuid {
        self.raw.entity
    }
}

///  `BELL_RESONATE`.
///
/// The record of [`BellResonate`](super::super::BellResonate).
#[derive(Debug)]
pub struct BellResonateEvent<'a> {
    raw: &'a mut abi::events::BellResonateEvent,
}

impl<'a> Event<'a> for BellResonateEvent<'a> {
    type Raw = abi::events::BellResonateEvent;

    fn wrap(raw: &'a mut abi::events::BellResonateEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> BellResonateEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::BellResonateEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The bell.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  The raiders it reveals.
    pub fn raiders(&self) -> &'a [abi::Uuid] {
        // SAFETY: the host's list is valid during the handler.
        unsafe { crate::event::slice(self.raw.raiders) }
    }

    ///  Per raider: 1 reveals it; a handler sets 0 to keep it hidden.
    pub fn reveal(&mut self) -> &mut [abi::Bool] {
        // SAFETY: the host's list is valid during the handler and only this view uses it.
        unsafe { crate::event::slice_mut(self.raw.reveal) }
    }
}

///  `TNT_PRIME`.
///
/// The record of [`TntPrime`](super::super::TntPrime).
#[derive(Debug)]
pub struct TntPrimeEvent<'a> {
    raw: &'a mut abi::events::TntPrimeEvent,
}

impl<'a> Event<'a> for TntPrimeEvent<'a> {
    type Raw = abi::events::TntPrimeEvent;

    fn wrap(raw: &'a mut abi::events::TntPrimeEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> TntPrimeEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::TntPrimeEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The TNT.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  One of `tnt_cause`.
    pub fn cause(&self) -> u32 {
        self.raw.cause
    }

    ///  The entity that primed it (`Uuid::NIL` for none).
    pub fn entity(&self) -> abi::Uuid {
        self.raw.entity
    }

    ///  Whether `source` is set.
    pub fn has_source(&self) -> bool {
        self.raw.has_source != 0
    }

    ///  The block that primed it: the fire, the redstone source or the dispenser.
    pub fn source(&self) -> abi::BlockPos {
        self.raw.source
    }
}

///  `SPONGE_ABSORB`.
///
/// The record of [`SpongeAbsorb`](super::super::SpongeAbsorb).
#[derive(Debug)]
pub struct SpongeAbsorbEvent<'a> {
    raw: &'a mut abi::events::SpongeAbsorbEvent,
}

impl<'a> Event<'a> for SpongeAbsorbEvent<'a> {
    type Raw = abi::events::SpongeAbsorbEvent;

    fn wrap(raw: &'a mut abi::events::SpongeAbsorbEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> SpongeAbsorbEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::SpongeAbsorbEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The sponge.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  The water blocks it takes.
    pub fn blocks(&self) -> &'a [abi::BlockPos] {
        // SAFETY: the host's list is valid during the handler.
        unsafe { crate::event::slice(self.raw.blocks) }
    }

    ///  Per block: 1 takes it; a handler sets 0 to leave it.
    pub fn keep(&mut self) -> &mut [abi::Bool] {
        // SAFETY: the host's list is valid during the handler and only this view uses it.
        unsafe { crate::event::slice_mut(self.raw.keep) }
    }
}

///  `CAULDRON_LEVEL_CHANGE`.
///
/// The record of [`CauldronLevelChange`](super::super::CauldronLevelChange).
#[derive(Debug)]
pub struct CauldronEvent<'a> {
    raw: &'a mut abi::events::CauldronEvent,
}

impl<'a> Event<'a> for CauldronEvent<'a> {
    type Raw = abi::events::CauldronEvent;

    fn wrap(raw: &'a mut abi::events::CauldronEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> CauldronEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::CauldronEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The cauldron.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state now.
    pub fn old_state(&self) -> abi::BlockState {
        self.raw.old_state
    }

    ///  The state it gets; changeable.
    pub fn new_state(&self) -> abi::BlockState {
        self.raw.new_state
    }

    /// Changes `new_state`.
    pub fn set_new_state(&mut self, value: abi::BlockState) {
        self.raw.new_state = value;
    }

    ///  The entity behind it (`Uuid::NIL` for none).
    pub fn entity(&self) -> abi::Uuid {
        self.raw.entity
    }

    ///  One of `cauldron_reason`.
    pub fn reason(&self) -> u32 {
        self.raw.reason
    }
}

///  `BLOCK_PHYSICS`.
///
/// The record of [`BlockPhysics`](super::super::BlockPhysics).
#[derive(Debug)]
pub struct PhysicsEvent<'a> {
    raw: &'a mut abi::events::PhysicsEvent,
}

impl<'a> Event<'a> for PhysicsEvent<'a> {
    type Raw = abi::events::PhysicsEvent;

    fn wrap(raw: &'a mut abi::events::PhysicsEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> PhysicsEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::PhysicsEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The block that reacts.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  The block that changed next to it.
    pub fn source(&self) -> abi::BlockPos {
        self.raw.source
    }

    ///  That block's state.
    pub fn source_state(&self) -> abi::BlockState {
        self.raw.source_state
    }
}

///  `BLOCK_DAMAGE` and `BLOCK_DAMAGE_ABORT`.
///
/// The record of [`BlockDamage`](super::super::BlockDamage), [`BlockDamageAbort`](super::super::BlockDamageAbort).
#[derive(Debug)]
pub struct BlockDamageEvent<'a> {
    raw: &'a mut abi::events::BlockDamageEvent,
}

impl<'a> Event<'a> for BlockDamageEvent<'a> {
    type Raw = abi::events::BlockDamageEvent;

    fn wrap(raw: &'a mut abi::events::BlockDamageEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> BlockDamageEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::BlockDamageEvent {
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

    ///  The block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  The side it is hit on, one of `face`.
    pub fn face(&self) -> u32 {
        self.raw.face
    }

    ///  The player's item.
    pub fn item(&self) -> crate::event::ItemRef<'a> {
        crate::event::ItemRef::new(self.raw.item)
    }

    ///  Whether it breaks at once; changeable (`BLOCK_DAMAGE`).
    pub fn insta_break(&self) -> bool {
        self.raw.insta_break != 0
    }

    /// Changes `insta_break`.
    pub fn set_insta_break(&mut self, value: bool) {
        self.raw.insta_break = abi::Bool::from(value);
    }
}

///  `BLOCK_CAN_BUILD`.
///
/// The record of [`BlockCanBuild`](super::super::BlockCanBuild).
#[derive(Debug)]
pub struct CanBuildEvent<'a> {
    raw: &'a mut abi::events::CanBuildEvent,
}

impl<'a> Event<'a> for CanBuildEvent<'a> {
    type Raw = abi::events::CanBuildEvent;

    fn wrap(raw: &'a mut abi::events::CanBuildEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> CanBuildEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::CanBuildEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The player (`Uuid::NIL` for none).
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  The block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  The state to place.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  The hand, one of `hand`.
    pub fn hand(&self) -> u32 {
        self.raw.hand
    }

    ///  Whether it may be placed; changeable.
    pub fn buildable(&self) -> bool {
        self.raw.buildable != 0
    }

    /// Changes `buildable`.
    pub fn set_buildable(&mut self, value: bool) {
        self.raw.buildable = abi::Bool::from(value);
    }
}

///  `BLOCK_DISPENSE_ARMOR` and `BLOCK_SHEAR_ENTITY`.
///
/// The record of [`BlockDispenseArmor`](super::super::BlockDispenseArmor), [`BlockShearEntity`](super::super::BlockShearEntity).
#[derive(Debug)]
pub struct DispenseEntityEvent<'a> {
    raw: &'a mut abi::events::DispenseEntityEvent,
}

impl<'a> Event<'a> for DispenseEntityEvent<'a> {
    type Raw = abi::events::DispenseEntityEvent;

    fn wrap(raw: &'a mut abi::events::DispenseEntityEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> DispenseEntityEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::DispenseEntityEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The dispenser.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  The armor or the shears.
    pub fn item(&self) -> crate::event::ItemRef<'a> {
        crate::event::ItemRef::new(self.raw.item)
    }

    ///  The entity.
    pub fn entity(&self) -> abi::Uuid {
        self.raw.entity
    }

    ///  What shearing drops.
    pub fn drops(&self) -> Vec<crate::event::ItemRef<'a>> {
        // SAFETY: the host's list is valid during the handler.
        unsafe { crate::event::slice(self.raw.drops) }.iter().map(|&h| crate::event::ItemRef::new(h)).collect()
    }

    ///  Replaces the drops.
    pub fn set_drops(&mut self, items: &[abi::ItemStack]) {
        crate::event::set_items(self.raw.drops_out, items);
    }
}

///  `BLOCK_DISPENSE_LOOT` and `LOOT_GENERATE`.
///
/// The record of [`BlockDispenseLoot`](super::super::BlockDispenseLoot), [`LootGenerate`](super::super::LootGenerate).
#[derive(Debug)]
pub struct LootEvent<'a> {
    raw: &'a mut abi::events::LootEvent,
}

impl<'a> Event<'a> for LootEvent<'a> {
    type Raw = abi::events::LootEvent;

    fn wrap(raw: &'a mut abi::events::LootEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> LootEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::LootEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The block (trial spawner, vault, container).
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  The container entity, e.g. a chest minecart (`Uuid::NIL` for a block).
    pub fn entity(&self) -> abi::Uuid {
        self.raw.entity
    }

    ///  The player behind it (`Uuid::NIL` for none).
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  The loot table, e.g. `minecraft:chests/simple_dungeon`.
    pub fn loot_table(&self) -> &'a str {
        // SAFETY: the host's strings are valid during the handler.
        unsafe { crate::text::str(self.raw.loot_table) }
    }

    ///  The loot.
    pub fn drops(&self) -> Vec<crate::event::ItemRef<'a>> {
        // SAFETY: the host's list is valid during the handler.
        unsafe { crate::event::slice(self.raw.drops) }.iter().map(|&h| crate::event::ItemRef::new(h)).collect()
    }

    ///  Replaces the loot.
    pub fn set_drops(&mut self, items: &[abi::ItemStack]) {
        crate::event::set_items(self.raw.drops_out, items);
    }
}

///  `BLOCK_REDSTONE`.
///
/// The record of [`BlockRedstone`](super::super::BlockRedstone).
#[derive(Debug)]
pub struct RedstoneEvent<'a> {
    raw: &'a mut abi::events::RedstoneEvent,
}

impl<'a> Event<'a> for RedstoneEvent<'a> {
    type Raw = abi::events::RedstoneEvent;

    fn wrap(raw: &'a mut abi::events::RedstoneEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> RedstoneEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::RedstoneEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The component.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  The power it had (0 to 15).
    pub fn old_power(&self) -> i32 {
        self.raw.old_power
    }

    ///  The power it gets; changeable (0 to 15).
    pub fn new_power(&self) -> i32 {
        self.raw.new_power
    }

    /// Changes `new_power`.
    pub fn set_new_power(&mut self, value: i32) {
        self.raw.new_power = value;
    }
}

///  `ENTITY_BLOCK_FORM`.
///
/// The record of [`EntityBlockForm`](super::super::EntityBlockForm).
#[derive(Debug)]
pub struct EntityBlockFormEvent<'a> {
    raw: &'a mut abi::events::EntityBlockFormEvent,
}

impl<'a> Event<'a> for EntityBlockFormEvent<'a> {
    type Raw = abi::events::EntityBlockFormEvent;

    fn wrap(raw: &'a mut abi::events::EntityBlockFormEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> EntityBlockFormEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::EntityBlockFormEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state now.
    pub fn old_state(&self) -> abi::BlockState {
        self.raw.old_state
    }

    ///  The state it gets.
    pub fn new_state(&self) -> abi::BlockState {
        self.raw.new_state
    }

    ///  The entity.
    pub fn entity(&self) -> abi::Uuid {
        self.raw.entity
    }
}

///  `SCULK_BLOOM`.
///
/// The record of [`SculkBloom`](super::super::SculkBloom).
#[derive(Debug)]
pub struct SculkBloomEvent<'a> {
    raw: &'a mut abi::events::SculkBloomEvent,
}

impl<'a> Event<'a> for SculkBloomEvent<'a> {
    type Raw = abi::events::SculkBloomEvent;

    fn wrap(raw: &'a mut abi::events::SculkBloomEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> SculkBloomEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::SculkBloomEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The catalyst.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  The charge it spreads; changeable.
    pub fn charge(&self) -> i32 {
        self.raw.charge
    }

    /// Changes `charge`.
    pub fn set_charge(&mut self, value: i32) {
        self.raw.charge = value;
    }
}

///  `VAULT_DISPLAY_ITEM`.
///
/// The record of [`VaultDisplayItem`](super::super::VaultDisplayItem).
#[derive(Debug)]
pub struct BlockItemEvent<'a> {
    raw: &'a mut abi::events::BlockItemEvent,
}

impl<'a> Event<'a> for BlockItemEvent<'a> {
    type Raw = abi::events::BlockItemEvent;

    fn wrap(raw: &'a mut abi::events::BlockItemEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> BlockItemEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::BlockItemEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  The item; changeable.
    pub fn item(&self) -> crate::event::ItemRef<'a> {
        crate::event::ItemRef::new(self.raw.item)
    }
}

///  `VAULT_CHANGE_STATE`.
///
/// The record of [`VaultChangeState`](super::super::VaultChangeState).
#[derive(Debug)]
pub struct PlayerBlockChangeEvent<'a> {
    raw: &'a mut abi::events::PlayerBlockChangeEvent,
}

impl<'a> Event<'a> for PlayerBlockChangeEvent<'a> {
    type Raw = abi::events::PlayerBlockChangeEvent;

    fn wrap(raw: &'a mut abi::events::PlayerBlockChangeEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> PlayerBlockChangeEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::PlayerBlockChangeEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The player behind it (`Uuid::NIL` for none).
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  The block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state now.
    pub fn old_state(&self) -> abi::BlockState {
        self.raw.old_state
    }

    ///  The state it gets.
    pub fn new_state(&self) -> abi::BlockState {
        self.raw.new_state
    }
}

///  `BEACON_APPLY_EFFECT`.
///
/// The record of [`BeaconApplyEffect`](super::super::BeaconApplyEffect).
#[derive(Debug)]
pub struct BeaconApplyEvent<'a> {
    raw: &'a mut abi::events::BeaconApplyEvent,
}

impl<'a> Event<'a> for BeaconApplyEvent<'a> {
    type Raw = abi::events::BeaconApplyEvent;

    fn wrap(raw: &'a mut abi::events::BeaconApplyEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> BeaconApplyEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::BeaconApplyEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The beacon.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  The player.
    pub fn player(&self) -> abi::Uuid {
        self.raw.player
    }

    ///  The effect.
    pub fn effect(&self) -> abi::Key {
        self.raw.effect
    }

    ///  Its amplifier; changeable.
    pub fn amplifier(&self) -> i32 {
        self.raw.amplifier
    }

    /// Changes `amplifier`.
    pub fn set_amplifier(&mut self, value: i32) {
        self.raw.amplifier = value;
    }

    ///  Its duration in ticks; changeable.
    pub fn duration(&self) -> i32 {
        self.raw.duration
    }

    /// Changes `duration`.
    pub fn set_duration(&mut self, value: i32) {
        self.raw.duration = value;
    }

    ///  Whether it is the primary effect.
    pub fn primary(&self) -> bool {
        self.raw.primary != 0
    }
}

///  `BLOCK_BREAK_BLOCK`.
///
/// The record of [`BlockBreakBlock`](super::super::BlockBreakBlock).
#[derive(Debug)]
pub struct BlockBreakBlockEvent<'a> {
    raw: &'a mut abi::events::BlockBreakBlockEvent,
}

impl<'a> Event<'a> for BlockBreakBlockEvent<'a> {
    type Raw = abi::events::BlockBreakBlockEvent;

    fn wrap(raw: &'a mut abi::events::BlockBreakBlockEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> BlockBreakBlockEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::BlockBreakBlockEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The broken block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  The block that broke it.
    pub fn source(&self) -> abi::BlockPos {
        self.raw.source
    }

    ///  The drops.
    pub fn drops(&self) -> Vec<crate::event::ItemRef<'a>> {
        // SAFETY: the host's list is valid during the handler.
        unsafe { crate::event::slice(self.raw.drops) }.iter().map(|&h| crate::event::ItemRef::new(h)).collect()
    }

    ///  Replaces the drops.
    pub fn set_drops(&mut self, items: &[abi::ItemStack]) {
        crate::event::set_items(self.raw.drops_out, items);
    }
}

///  `BLOCK_BREAK_PROGRESS`.
///
/// The record of [`BlockBreakProgress`](super::super::BlockBreakProgress).
#[derive(Debug)]
pub struct BreakProgressEvent<'a> {
    raw: &'a mut abi::events::BreakProgressEvent,
}

impl<'a> Event<'a> for BreakProgressEvent<'a> {
    type Raw = abi::events::BreakProgressEvent;

    fn wrap(raw: &'a mut abi::events::BreakProgressEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> BreakProgressEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::BreakProgressEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Who breaks it.
    pub fn entity(&self) -> abi::Uuid {
        self.raw.entity
    }

    ///  The progress (0 to 1).
    pub fn progress(&self) -> f32 {
        self.raw.progress
    }
}

///  `BLOCK_PRE_DISPENSE`.
///
/// The record of [`BlockPreDispense`](super::super::BlockPreDispense).
#[derive(Debug)]
pub struct PreDispenseEvent<'a> {
    raw: &'a mut abi::events::PreDispenseEvent,
}

impl<'a> Event<'a> for PreDispenseEvent<'a> {
    type Raw = abi::events::PreDispenseEvent;

    fn wrap(raw: &'a mut abi::events::PreDispenseEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> PreDispenseEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::PreDispenseEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The dispenser or dropper.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  The stack in the slot.
    pub fn item(&self) -> crate::event::ItemRef<'a> {
        crate::event::ItemRef::new(self.raw.item)
    }

    ///  The slot.
    pub fn slot(&self) -> i32 {
        self.raw.slot
    }
}

///  `PLAYER_SHEAR_BLOCK`.
///
/// The record of [`PlayerShearBlock`](super::super::PlayerShearBlock).
#[derive(Debug)]
pub struct ShearBlockEvent<'a> {
    raw: &'a mut abi::events::ShearBlockEvent,
}

impl<'a> Event<'a> for ShearBlockEvent<'a> {
    type Raw = abi::events::ShearBlockEvent;

    fn wrap(raw: &'a mut abi::events::ShearBlockEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> ShearBlockEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::ShearBlockEvent {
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

    ///  The block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state.
    pub fn state(&self) -> abi::BlockState {
        self.raw.state
    }

    ///  The shears.
    pub fn item(&self) -> crate::event::ItemRef<'a> {
        crate::event::ItemRef::new(self.raw.item)
    }

    ///  The hand, one of `hand`.
    pub fn hand(&self) -> u32 {
        self.raw.hand
    }

    ///  The drops.
    pub fn drops(&self) -> Vec<crate::event::ItemRef<'a>> {
        // SAFETY: the host's list is valid during the handler.
        unsafe { crate::event::slice(self.raw.drops) }.iter().map(|&h| crate::event::ItemRef::new(h)).collect()
    }

    ///  Replaces the drops.
    pub fn set_drops(&mut self, items: &[abi::ItemStack]) {
        crate::event::set_items(self.raw.drops_out, items);
    }
}

///  `TARGET_HIT`.
///
/// The record of [`TargetHit`](super::super::TargetHit).
#[derive(Debug)]
pub struct TargetHitEvent<'a> {
    raw: &'a mut abi::events::TargetHitEvent,
}

impl<'a> Event<'a> for TargetHitEvent<'a> {
    type Raw = abi::events::TargetHitEvent;

    fn wrap(raw: &'a mut abi::events::TargetHitEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> TargetHitEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::TargetHitEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The target block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  The projectile.
    pub fn projectile(&self) -> abi::Uuid {
        self.raw.projectile
    }

    ///  The side it hit, one of `face`.
    pub fn face(&self) -> u32 {
        self.raw.face
    }

    ///  The signal strength (1 to 15); changeable.
    pub fn signal(&self) -> i32 {
        self.raw.signal
    }

    /// Changes `signal`.
    pub fn set_signal(&mut self, value: i32) {
        self.raw.signal = value;
    }
}

///  `BLOCK_DESTROY`.
///
/// The record of [`BlockDestroy`](super::super::BlockDestroy).
#[derive(Debug)]
pub struct BlockDestroyEvent<'a> {
    raw: &'a mut abi::events::BlockDestroyEvent,
}

impl<'a> Event<'a> for BlockDestroyEvent<'a> {
    type Raw = abi::events::BlockDestroyEvent;

    fn wrap(raw: &'a mut abi::events::BlockDestroyEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> BlockDestroyEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::BlockDestroyEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The block.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  Its state.
    pub fn old_state(&self) -> abi::BlockState {
        self.raw.old_state
    }

    ///  The state it gets.
    pub fn new_state(&self) -> abi::BlockState {
        self.raw.new_state
    }

    ///  Whether it drops; changeable.
    pub fn drops(&self) -> bool {
        self.raw.drops != 0
    }

    /// Changes `drops`.
    pub fn set_drops(&mut self, value: bool) {
        self.raw.drops = abi::Bool::from(value);
    }

    ///  Whether the break effect plays; changeable.
    pub fn effect(&self) -> bool {
        self.raw.effect != 0
    }

    /// Changes `effect`.
    pub fn set_effect(&mut self, value: bool) {
        self.raw.effect = abi::Bool::from(value);
    }
}

///  `COMPOST_ITEM`.
///
/// The record of [`CompostItem`](super::super::CompostItem).
#[derive(Debug)]
pub struct CompostEvent<'a> {
    raw: &'a mut abi::events::CompostEvent,
}

impl<'a> Event<'a> for CompostEvent<'a> {
    type Raw = abi::events::CompostEvent;

    fn wrap(raw: &'a mut abi::events::CompostEvent) -> Self {
        Self { raw }
    }

    fn header(&self) -> &abi::EventHeader {
        &self.raw.header
    }

    fn header_mut(&mut self) -> &mut abi::EventHeader {
        &mut self.raw.header
    }
}

impl<'a> CompostEvent<'a> {
    /// The record as the ABI passes it.
    pub fn raw(&self) -> &abi::events::CompostEvent {
        self.raw
    }

    ///  The world.
    pub fn world(&self) -> abi::WorldHandle {
        self.raw.world
    }

    ///  The composter.
    pub fn pos(&self) -> abi::BlockPos {
        self.raw.pos
    }

    ///  The villager (`Uuid::NIL` for a hopper).
    pub fn entity(&self) -> abi::Uuid {
        self.raw.entity
    }

    ///  The item.
    pub fn item(&self) -> crate::event::ItemRef<'a> {
        crate::event::ItemRef::new(self.raw.item)
    }

    ///  Whether the level rises; changeable.
    pub fn raise(&self) -> bool {
        self.raw.raise != 0
    }

    /// Changes `raise`.
    pub fn set_raise(&mut self, value: bool) {
        self.raw.raise = abi::Bool::from(value);
    }
}
