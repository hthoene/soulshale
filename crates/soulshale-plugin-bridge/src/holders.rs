//! `soulshale.inventories` 1.6 for plugins: the slots of any holder (an entity, a block
//! container, a plugin container, a player's open menu) in one call, and merchant offers as
//! records.
//!
//! Block containers are written as a hopper writes them ([`ContainerRef::set_slots`]): one
//! `setItem` per slot, then one `setChanged`. Every write replaces stacks with the plugin's
//! copies; no item moves between holders, so no state between two steps can copy or lose one.

use soulshale_abi::inventories::{Holder, MerchantOffer, SlotContent, holder};
use soulshale_abi::{ItemStack as Handle, Uuid, item_stack, status};
use soulshale_game::block::{ContainerRef, container_items as block_items};
use soulshale_game::entities::Entities;
use soulshale_game::inventory::PlayerInventory;
use soulshale_game::item::ItemStack;
use soulshale_game::level::Level;
use soulshale_game::menu::{self, MenuSlots};
use soulshale_gamedata::trading::{ItemCost, MerchantOffer as Offer, MerchantOffers};
use soulshale_plugin_host::api::{Error, Result};
use soulshale_world::entity::EntityId;

use super::items::Stacks;
use super::{PluginWorld, ReadWorld, inventories};
use soulshale_command_exec::items::{self as slot_items, EntitySlot};

/// A player's inventory as Vanilla's `Inventory` numbers it: 36 items, 4 armour, the offhand.
const PLAYER_SLOTS: usize = 41;
/// A player's ender chest slots.
pub(super) const ENDER_CHEST_SLOTS: usize = 27;
/// The most offers of a merchant a plugin sets.
const MAX_OFFERS: usize = 1024;

/// A holder record of a plugin, checked.
pub(super) fn checked(h: &Holder) -> Result<&Holder> {
    if (h.size as usize) < size_of::<Holder>() {
        return Err(Error::invalid("the holder record is too small"));
    }
    Ok(h)
}

fn at(h: &Holder) -> soulshale_base::BlockPos {
    soulshale_base::BlockPos::new(h.pos.x, h.pos.y, h.pos.z)
}

/// The block container of a `BLOCK` or `BLOCK_ENTITY` holder.
fn block(level: &Level, h: &Holder) -> Result<ContainerRef> {
    let pos = at(h);
    let found = if h.kind == holder::BLOCK {
        ContainerRef::at(level, pos)
    } else {
        block_items(level, pos).map(|_| ContainerRef::Block(pos))
    };
    found.ok_or_else(|| Error::not_found("no loaded container block there"))
}

/// The lectern of a `BLOCK_ENTITY` holder, whose book is its one slot: no container for
/// hoppers, but one for plugins.
fn lectern(level: &Level, h: &Holder) -> Option<soulshale_base::BlockPos> {
    let pos = at(h);
    (h.kind == holder::BLOCK_ENTITY && soulshale_game::block::lectern_book(level, pos).is_some())
        .then_some(pos)
}

/// What an `ENTITY` holder names: a player, or an entity with container slots.
enum EntityHolder {
    Player(EntityId),
    Container(EntityId),
}

fn entity(entities: &Entities, uuid: Uuid) -> Result<EntityHolder> {
    let id = inventories::entity(entities, uuid.to_u128())?;
    if entities.player(id).is_some() {
        Ok(EntityHolder::Player(id))
    } else if entities.container_items(id).is_some() {
        Ok(EntityHolder::Container(id))
    } else {
        Err(Error::invalid("the entity has no inventory"))
    }
}

fn player(entities: &Entities, uuid: Uuid) -> Result<EntityId> {
    entities
        .player_by_uuid(uuid.to_u128())
        .ok_or_else(|| Error::not_found("no such player in this world"))
}

/// The slots of a container entity.
fn entity_items(entities: &Entities, id: EntityId) -> &[ItemStack] {
    entities.container_items(id).unwrap_or_default()
}

/// The number of slots of a holder.
pub(super) fn size(w: &impl ReadWorld, stacks: &Stacks, h: &Holder) -> Result<usize> {
    Ok(match h.kind {
        holder::ENTITY => {
            let entities = w.entities()?;
            match entity(entities, h.entity)? {
                EntityHolder::Player(_) => PLAYER_SLOTS,
                EntityHolder::Container(id) => entity_items(entities, id).len(),
            }
        }
        holder::BLOCK_ENTITY if lectern(w.level()?, h).is_some() => 1,
        holder::BLOCK | holder::BLOCK_ENTITY => block(w.level()?, h)?.size(w.level()?),
        holder::CONTAINER => stacks.containers.called(h.container)?.size(),
        holder::MENU => menu::open_menu_size(w.entities()?, player(w.entities()?, h.entity)?)
            .ok_or_else(|| Error::not_found("no such player in this world"))?,
        holder::OWN_MENU => own_menu(w.entities()?, h)?.slot_count(),
        holder::ENDER_CHEST => {
            player(w.entities()?, h.entity)?;
            ENDER_CHEST_SLOTS
        }
        _ => return Err(Error::invalid("unknown holder kind")),
    })
}

/// The inventory menu of an `OWN_MENU` holder's player.
fn own_menu<'a>(entities: &'a Entities, h: &Holder) -> Result<&'a PlayerInventory> {
    entities
        .player(player(entities, h.entity)?)
        .map(|p| &p.inventory)
        .ok_or_else(|| Error::not_found("no such player in this world"))
}

/// The slots `first..first + len` of a holder with `size` slots; [`Error::invalid`] beyond it.
fn range(size: usize, first: u32, len: usize) -> Result<std::ops::Range<usize>> {
    let first = first as usize;
    let end = first
        .checked_add(len)
        .filter(|&end| end <= size)
        .ok_or_else(|| Error::invalid("the slots go beyond the holder"))?;
    Ok(first..end)
}

/// Copies of the stacks of the slots `first..first + count` of a holder.
pub(super) fn read(
    w: &impl ReadWorld,
    stacks: &Stacks,
    h: &Holder,
    first: u32,
    count: usize,
) -> Result<Vec<ItemStack>> {
    // The holder's existence first: a missing one is `NOT_FOUND`, not a range error.
    let slots = range(size(w, stacks, h)?, first, count)?;
    Ok(match h.kind {
        holder::ENTITY => {
            let entities = w.entities()?;
            match entity(entities, h.entity)? {
                EntityHolder::Player(id) => slots
                    .map(|i| slot_items::slot_get(entities, id, EntitySlot::Inventory(i)))
                    .collect(),
                EntityHolder::Container(id) => entity_items(entities, id)
                    .get(slots)
                    .unwrap_or_default()
                    .to_vec(),
            }
        }
        // One block entity, its slots read at once.
        holder::BLOCK_ENTITY => {
            let level = w.level()?;
            block_items(level, at(h))
                .or_else(|| {
                    soulshale_game::block::lectern_book(level, at(h)).map(std::slice::from_ref)
                })
                .and_then(|items| items.get(slots))
                .map(<[ItemStack]>::to_vec)
                .ok_or_else(|| Error::not_found("no loaded container block there"))?
        }
        holder::BLOCK => {
            let level = w.level()?;
            let c = block(level, h)?;
            slots.map(|i| c.get(level, i)).collect()
        }
        holder::CONTAINER => {
            let shared = stacks.containers.called(h.container)?;
            slots.map(|i| shared.get(i).unwrap_or_default()).collect()
        }
        holder::OWN_MENU => {
            let inventory = own_menu(w.entities()?, h)?;
            slots.map(|i| inventory.item(i).clone()).collect()
        }
        holder::ENDER_CHEST => {
            let entities = w.entities()?;
            let id = player(entities, h.entity)?;
            slots
                .map(|i| slot_items::slot_get(entities, id, EntitySlot::EnderChest(i)))
                .collect()
        }
        _ => {
            let (level, entities) = (w.level()?, w.entities()?);
            let id = player(entities, h.entity)?;
            slots
                .map(|i| menu::open_menu_item(level, entities, id, i).unwrap_or_default())
                .collect()
        }
    })
}

/// The container of a holder, a block's or a container entity's, whose loot table `getItem` of
/// one of `slots` would roll first.
fn unrolled(
    w: &impl ReadWorld,
    h: &Holder,
    slots: &std::ops::Range<usize>,
) -> Result<Option<ContainerRef>> {
    Ok(match h.kind {
        holder::BLOCK | holder::BLOCK_ENTITY => {
            let level = w.level()?;
            if h.kind == holder::BLOCK_ENTITY && lectern(level, h).is_some() {
                return Ok(None);
            }
            Some(block(level, h)?).filter(|c| c.read_rolls(level, slots))
        }
        holder::ENTITY => {
            let entities = w.entities()?;
            match entity(entities, h.entity)? {
                EntityHolder::Container(id)
                    if !slots.is_empty() && inventories::loot_waits(entities, id) =>
                {
                    Some(ContainerRef::Entity(id))
                }
                _ => None,
            }
        }
        _ => None,
    })
}

/// `WRONG_PHASE` while Vanilla's `getItem` of the slots `first..first + len` would roll a loot
/// table first.
pub(super) fn rolled(w: &impl ReadWorld, h: &Holder, first: u32, len: usize) -> Result<()> {
    let first = first as usize;
    let slots = first..first.saturating_add(len);
    match unrolled(w, h, &slots)? {
        Some(_) => Err(Error::new(
            status::WRONG_PHASE,
            "the loot table of the container is not rolled yet",
        )),
        None => Ok(()),
    }
}

/// Rolls the loot tables [`rolled`] finds; whether there was one.
pub(super) fn roll_loot(
    w: &mut impl super::LevelWrite,
    h: &Holder,
    first: u32,
    count: u32,
) -> Result<bool> {
    let first = first as usize;
    let slots = first..first.saturating_add(count as usize);
    let Some(c) = unrolled(w, h, &slots)? else {
        return Ok(false);
    };
    w.stacks().link_inventory(w.world_id());
    c.roll_read(w.level_mut()?, &slots);
    Ok(true)
}

/// Hands copies of stacks to the plugin as new handles; none stays held when one fails.
pub(super) fn deliver(stacks: &Stacks, items: Vec<ItemStack>, out: &mut [Handle]) -> Result<()> {
    let mut items = items.into_iter();
    for i in 0..out.len() {
        let stack = items.next().unwrap_or_default();
        match stacks.insert(stack) {
            Ok(handle) => {
                if let Some(slot) = out.get_mut(i) {
                    *slot = handle;
                }
            }
            Err(e) => {
                for held in out.iter_mut().take(i) {
                    let _ = stacks.release(*held);
                    *held = item_stack::EMPTY;
                }
                return Err(e);
            }
        }
    }
    Ok(())
}

/// Hands stacks to the plugin as slot records: a stack without component changes by item and
/// count, any other as a new handle; none stays held when one fails.
pub(super) fn deliver_contents(
    stacks: &Stacks,
    items: Vec<ItemStack>,
    out: &mut [SlotContent],
) -> Result<()> {
    let mut items = items.into_iter();
    for i in 0..out.len() {
        let stack = items.next().unwrap_or_default();
        let mut content = SlotContent {
            item: 0,
            count: 0,
            stack: item_stack::EMPTY,
        };
        if !stack.is_empty() {
            content.item = u32::from(stack.item);
            content.count = stack.count;
            if stack.patch().is_some() {
                match stacks.insert(stack) {
                    Ok(handle) => content.stack = handle,
                    Err(e) => {
                        for held in out.iter_mut().take(i) {
                            let _ = stacks.release(held.stack);
                            held.stack = item_stack::EMPTY;
                        }
                        return Err(e);
                    }
                }
            }
        }
        if let Some(slot) = out.get_mut(i) {
            *slot = content;
        }
    }
    Ok(())
}

/// The stacks slot records name: copies of their handles' stacks, else their item and count.
pub(super) fn content_stacks(stacks: &Stacks, contents: &[SlotContent]) -> Result<Vec<ItemStack>> {
    contents
        .iter()
        .map(|c| {
            if c.stack != item_stack::EMPTY {
                return stacks.get(c.stack);
            }
            if c.item == 0 || c.count <= 0 {
                return Ok(ItemStack::EMPTY);
            }
            let item = u16::try_from(c.item)
                .ok()
                .filter(|&id| soulshale_data::registry::ITEM.name(id).is_some())
                .ok_or_else(|| Error::invalid("unknown item"))?;
            Ok(ItemStack::new(item, c.count.min(MAX_NBT_COUNT)))
        })
        .collect()
}

/// The most items of a stack read from NBT (`item_nbt::stack_from_nbt`).
const MAX_NBT_COUNT: i32 = 99;

/// The stacks of handles, copied.
pub(super) fn handle_stacks(stacks: &Stacks, handles: &[Handle]) -> Result<Vec<ItemStack>> {
    handles.iter().map(|&s| stacks.get(s)).collect()
}

/// Writes the stacks into the slots from `first` on.
pub(super) fn write(
    w: &mut PluginWorld<'_>,
    h: &Holder,
    first: u32,
    new: Vec<ItemStack>,
) -> Result<()> {
    if matches!(h.kind, holder::BLOCK | holder::BLOCK_ENTITY) {
        return write_block(w, h, first, new);
    }
    let stacks = &w.1.plugin().item_stacks;
    let slots = range(size(w, stacks, h)?, first, new.len())?;
    if !slots.is_empty() && h.kind == holder::ENTITY {
        w.link_inventory();
    }
    match h.kind {
        holder::ENTITY => match entity(w.0.entities(), h.entity)? {
            EntityHolder::Player(id) => {
                let level = w.0.level_mut();
                for (i, stack) in slots.zip(new) {
                    slot_items::slot_put(level, id, EntitySlot::Inventory(i), stack, false);
                }
                soulshale_game::player::send_inventory(&mut level.entities, id);
            }
            EntityHolder::Container(id) => {
                ContainerRef::Entity(id).set_slots(w.0.level_mut(), slots.start, new);
            }
        },
        holder::ENDER_CHEST => {
            let id = player(w.0.entities(), h.entity)?;
            if !slots.is_empty() {
                w.link_inventory();
            }
            let level = w.0.level_mut();
            for (i, stack) in slots.zip(new) {
                slot_items::slot_put(level, id, EntitySlot::EnderChest(i), stack, false);
            }
        }
        holder::CONTAINER => {
            let shared = stacks.containers.called(h.container)?;
            for (i, mut stack) in slots.zip(new) {
                stack.count = stack.count.min(shared.room_for(&stack));
                if stack.is_empty() {
                    stack = ItemStack::EMPTY;
                }
                shared.set(i, stack);
            }
        }
        // Under another menu: the client learns its slots once that one closes.
        holder::OWN_MENU if own_menu(w.0.entities(), h)?.container.is_some() => {
            let data = super::game_data_of(&*w);
            let id = player(w.0.entities(), h.entity)?;
            w.link_inventory();
            if let Some(player) = w.0.level_mut().entities.player_mut(id) {
                for (i, stack) in slots.zip(new) {
                    player
                        .inventory
                        .container_set_item(data.as_deref(), i, stack);
                }
            }
        }
        _ => {
            for (i, stack) in slots.zip(new) {
                let slot = u32::try_from(i).map_err(|_| Error::invalid("slot out of range"))?;
                inventories::set_menu_stack(w, h.entity.to_u128(), slot, stack)?;
            }
        }
    }
    Ok(())
}

/// Whether `uuid` currently has a container menu open (not only its own inventory).
pub(super) fn menu_open(w: &impl ReadWorld, uuid: Uuid) -> Result<bool> {
    player(w.entities()?, uuid)?;
    Ok(w.open_menu(uuid.to_u128()).is_some())
}

/// Writes `new` into `inventory`'s ender chest starting at `start`.
pub(super) fn write_ender_chest(
    inventory: &mut PlayerInventory,
    stacks: &Stacks,
    world: u32,
    start: usize,
    new: Vec<ItemStack>,
) -> Result<()> {
    let end = start.saturating_add(new.len());
    if end > ENDER_CHEST_SLOTS {
        return Err(Error::invalid("the slots go beyond the holder"));
    }
    if !new.is_empty() {
        stacks.link_inventory(world);
    }
    for (i, stack) in (start..end).zip(new) {
        slot_items::player_slot_set(inventory, EntitySlot::EnderChest(i), stack, false);
    }
    Ok(())
}

/// Writes `new` into another player's ender chest slots held by a live lent menu.
pub(super) fn write_ender_storage(
    slots: &mut dyn MenuSlots,
    data: Option<&soulshale_gamedata::GameData>,
    stacks: &Stacks,
    world: u32,
    start: usize,
    new: Vec<ItemStack>,
) -> Result<()> {
    let end = start.saturating_add(new.len());
    if end > ENDER_CHEST_SLOTS {
        return Err(Error::invalid("the slots go beyond the holder"));
    }
    if !new.is_empty() {
        stacks.link_inventory(world);
    }
    for (i, stack) in (start..end).zip(new) {
        slots.container_set_item(data, i, stack);
    }
    Ok(())
}

/// Writes `new` into the slots of a block container holder (`BLOCK`, `BLOCK_ENTITY`) from
/// `first` on: for tasks and for events whose hook site lends its level writable.
pub(super) fn write_block(
    w: &mut impl super::LevelWrite,
    h: &Holder,
    first: u32,
    new: Vec<ItemStack>,
) -> Result<()> {
    let level = w.level()?;
    if let Some(pos) = lectern(level, h) {
        range(1, first, new.len())?;
        for book in new {
            soulshale_game::block::set_lectern_book(w.level_mut()?, pos, book);
        }
        return Ok(());
    }
    let c = block(level, h)?;
    let slots = range(c.size(level), first, new.len())?;
    if !slots.is_empty() {
        w.stacks().link_inventory(w.world_id());
    }
    c.set_slots(w.container_mut(c)?, slots.start, new);
    Ok(())
}

/// The minecart, boat or chested entity `h` names, when `w` sees it.
pub(super) fn container_entity(w: &impl ReadWorld, h: &Holder) -> Option<EntityId> {
    match entity(w.entities().ok()?, h.entity) {
        Ok(EntityHolder::Container(id)) => Some(id),
        _ => None,
    }
}

/// [`write_block`] for the slots of a [`container_entity`].
pub(super) fn write_container(
    w: &mut impl super::LevelWrite,
    id: EntityId,
    first: u32,
    new: Vec<ItemStack>,
) -> Result<()> {
    let c = ContainerRef::Entity(id);
    let slots = range(entity_items(w.entities()?, id).len(), first, new.len())?;
    if !slots.is_empty() {
        w.stacks().link_inventory(w.world_id());
    }
    c.set_slots(w.container_mut(c)?, slots.start, new);
    Ok(())
}

/// The offers of a merchant holder (`ENTITY`, `MENU`). A merchant entity is read from the
/// world's entities, which an event lends apart from its level (a dying villager).
pub(super) fn offers(w: &impl ReadWorld, h: &Holder) -> Result<MerchantOffers> {
    match h.kind {
        holder::ENTITY => {
            let entities = w.entities()?;
            let id = inventories::entity(entities, h.entity.to_u128())?;
            let offers = soulshale_game::mob::offers_of(entities, id)
                .ok_or_else(|| Error::has_none("the entity is no merchant"))?;
            Ok(offers.cloned().unwrap_or_default())
        }
        holder::MENU => {
            let entities = w.entities()?;
            menu::open_offers(entities, player(entities, h.entity)?)
                .cloned()
                .ok_or_else(|| Error::has_none("the player has no open merchant menu"))
        }
        _ => Err(Error::invalid("only entities and menus trade")),
    }
}

/// Hands offers to the plugin, their stacks as new handles.
pub(super) fn deliver_offers(
    stacks: &Stacks,
    offers: &MerchantOffers,
    out: &mut dyn FnMut(&MerchantOffer),
) -> Result<()> {
    for o in &offers.0 {
        let b = o
            .cost_b
            .as_ref()
            .map(ItemCost::item_stack)
            .unwrap_or_default();
        let mut handles = [item_stack::EMPTY; 3];
        deliver(
            stacks,
            vec![o.base_cost_a.item_stack(), b, o.result.clone()],
            &mut handles,
        )?;
        let [buy, buy_b, sell] = handles;
        out(&MerchantOffer {
            size: soulshale_abi::size_of::<MerchantOffer>(),
            uses: o.uses,
            buy,
            buy_b,
            sell,
            max_uses: o.max_uses,
            xp: o.xp,
            price_multiplier: o.price_multiplier,
            demand: o.demand,
            special_price: o.special_price_diff,
            reward_exp: o.reward_exp.into(),
        });
    }
    Ok(())
}

/// `ItemCost` of a price stack: its item, count and the components it sets.
fn cost(stack: ItemStack) -> Result<ItemCost> {
    if stack.is_empty() {
        return Err(Error::invalid("a price is no empty stack"));
    }
    Ok(ItemCost {
        item: stack.item,
        count: stack.count,
        components: stack.patch.map(|p| p.added).unwrap_or_default(),
    })
}

/// Offers from a plugin's records.
fn offers_of(stacks: &Stacks, records: &[MerchantOffer]) -> Result<MerchantOffers> {
    if records.len() > MAX_OFFERS {
        return Err(Error::invalid("too many offers"));
    }
    let mut out = MerchantOffers::default();
    for r in records {
        if (r.size as usize) < size_of::<MerchantOffer>() {
            return Err(Error::invalid("an offer record is too small"));
        }
        let result = stacks.get(r.sell)?;
        if result.is_empty() {
            return Err(Error::invalid("an offer sells nothing"));
        }
        let b = stacks.get(r.buy_b)?;
        out.0.push(Offer {
            base_cost_a: cost(stacks.get(r.buy)?)?,
            cost_b: if b.is_empty() { None } else { Some(cost(b)?) },
            result,
            uses: r.uses,
            max_uses: r.max_uses,
            reward_exp: r.reward_exp != 0,
            special_price_diff: r.special_price,
            demand: r.demand,
            price_multiplier: r.price_multiplier,
            xp: r.xp,
        });
    }
    Ok(out)
}

/// Replaces the offers of a merchant holder (`ENTITY`, a plugin merchant's `MENU`).
pub(super) fn set_offers(
    w: &mut PluginWorld<'_>,
    h: &Holder,
    records: &[MerchantOffer],
) -> Result<()> {
    let offers = offers_of(&w.1.plugin().item_stacks, records)?;
    let level = w.0.level_mut();
    match h.kind {
        holder::ENTITY => {
            let id = inventories::entity(&level.entities, h.entity.to_u128())?;
            if soulshale_game::mob::set_offers_in_level(level, id, offers) {
                Ok(())
            } else {
                Err(Error::has_none("the entity is no merchant"))
            }
        }
        holder::MENU => {
            let id = player(&level.entities, h.entity)?;
            menu::set_own_offers(level, id, offers)
                .ok_or_else(|| Error::not_found("the player has no open plugin merchant"))
        }
        _ => Err(Error::invalid("only entities and menus trade")),
    }
}

/// The container block of a holder whose slot size a plugin sets: `UNSUPPORTED` for other
/// holders and blocks without the setting.
fn sized(level: &Level, h: &Holder) -> Result<ContainerRef> {
    match h.kind {
        holder::BLOCK | holder::BLOCK_ENTITY => block(level, h),
        _ => Err(Error::unsupported()),
    }
}

/// Bukkit's `Inventory.getMaxStackSize` of a container block or a plugin container
/// (`holder_max_stack`).
pub(super) fn max_stack(level: &Level, stacks: &Stacks, h: &Holder) -> Result<u32> {
    if h.kind == holder::CONTAINER {
        return Ok(stacks.containers.called(h.container)?.max_stack());
    }
    sized(level, h)?
        .plugin_max_stack(level)
        .ok_or_else(Error::unsupported)
}

/// Bukkit's `Inventory.setMaxStackSize` of a container block (`set_holder_max_stack`): kept
/// in memory with its block entity; no stack changes.
pub(super) fn set_max_stack(w: &mut impl super::LevelWrite, h: &Holder, max: u32) -> Result<()> {
    let c = sized(w.level()?, h)?;
    if c.set_plugin_max_stack(w.level_mut()?, max) {
        Ok(())
    } else {
        Err(Error::unsupported())
    }
}

#[test]
fn slot_contents_carry_plain_stacks_without_handles() {
    let stacks = Stacks::default();
    let stone = soulshale_data::registry::ITEM
        .id(soulshale_data::names::item::STONE)
        .expect("stone");
    let mut named = ItemStack::new(stone, 2);
    named.patch_mut().set(0, vec![1].into_boxed_slice());
    let read = vec![ItemStack::new(stone, 5), ItemStack::EMPTY, named.clone()];
    let mut out = [SlotContent {
        item: 7,
        count: 7,
        stack: item_stack::EMPTY,
    }; 4];
    deliver_contents(&stacks, read, &mut out).expect("delivered");
    assert_eq!((out[0].item, out[0].count), (u32::from(stone), 5));
    assert_eq!(out[0].stack, item_stack::EMPTY);
    assert_eq!(
        (out[1].item, out[1].count, out[1].stack),
        (0, 0, item_stack::EMPTY)
    );
    assert_eq!(
        (out[3].item, out[3].count, out[3].stack),
        (0, 0, item_stack::EMPTY)
    );
    assert_ne!(out[2].stack, item_stack::EMPTY);
    // Written back: the same stacks; a count beyond 99 as NBT reads it.
    out[1] = SlotContent {
        item: u32::from(stone),
        count: 500,
        stack: item_stack::EMPTY,
    };
    let back = content_stacks(&stacks, &out).expect("written");
    assert_eq!(back[0], ItemStack::new(stone, 5));
    assert_eq!(back[1], ItemStack::new(stone, 99));
    assert_eq!(back[2], named);
    assert!(back[3].is_empty());
    let unknown = SlotContent {
        item: u32::from(u16::MAX),
        count: 1,
        stack: item_stack::EMPTY,
    };
    assert!(content_stacks(&stacks, &[unknown]).is_err());
}

#[test]
fn ender_chest_holder_and_menu_open() {
    use soulshale_base::Vec3;
    use soulshale_data::item::ids::{DIAMOND, EMERALD};
    use soulshale_game::hooks::{DamageWorld, HookWorld};
    use soulshale_game::player::PlayerData;
    use soulshale_plugin_host::api::{InventoriesRead, InventoriesWrite};
    use soulshale_protocol::text::Component;
    use soulshale_world::entity::Rotation;

    let mut level = crate::test_level::flat_level();
    let ids = std::sync::Arc::clone(level.network_ids_arc());
    let player_id = level.entities.spawn_player(
        &ids,
        42,
        Vec3::ZERO,
        Rotation::default(),
        PlayerData::placeholder(),
    );
    let uuid = Uuid::from_u128(42);
    let absent = Uuid::from_u128(99);
    let ender = Holder {
        size: soulshale_abi::size_of::<Holder>(),
        kind: holder::ENDER_CHEST,
        entity: uuid,
        pos: soulshale_abi::BlockPos { x: 0, y: 0, z: 0 },
        world: soulshale_abi::WorldHandle {
            index: 0,
            generation: 0,
        },
        container: 0,
    };
    let stacks = Stacks::default();
    let diamond = stacks
        .insert(ItemStack::new(DIAMOND.0, 4))
        .expect("diamond");
    let emerald = stacks
        .insert(ItemStack::new(EMERALD.0, 7))
        .expect("emerald");

    {
        let mut view = crate::LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.damage = Some(DamageWorld::Split(None, &mut *level.entities));
        assert_eq!(view.holder_size(&ender), Ok(27));
        view.set_slots(&ender, 0, &[diamond]).expect("write slot 0");
        view.set_slots(&ender, 26, &[emerald])
            .expect("write slot 26");
        let mut out = [item_stack::EMPTY; 27];
        view.slots(&ender, 0, &mut out).expect("read all 27");
        assert_eq!(
            stacks.get(out[0]).expect("s0"),
            ItemStack::new(DIAMOND.0, 4)
        );
        assert_eq!(
            stacks.get(out[26]).expect("s26"),
            ItemStack::new(EMERALD.0, 7)
        );
        assert_eq!(view.menu_open(uuid), Ok(false));
        assert_eq!(
            view.menu_open(absent).map_err(|e| e.code),
            Err(status::NOT_FOUND)
        );
    }

    menu::open_plugin(
        &mut level,
        player_id,
        menu::MenuKind::Hopper,
        Component::text("Hopper"),
        vec![],
    )
    .expect("open menu");
    let mut view = crate::LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.damage = Some(DamageWorld::Split(None, &mut *level.entities));
    assert_eq!(view.menu_open(uuid), Ok(true));
}

#[test]
fn pick_writes_only_the_pickers_cursor_and_crafting_inputs() {
    use soulshale_base::Vec3;
    use soulshale_data::item::ids::{COAL, DIAMOND};
    use soulshale_game::hooks::{DamageWorld, HookWorld};
    use soulshale_game::player::PlayerData;
    use soulshale_plugin_host::api::{InventoriesRead, InventoriesWrite};
    use soulshale_protocol::text::Component;
    use soulshale_world::entity::Rotation;

    let mut level = crate::test_level::flat_level();
    let ids = std::sync::Arc::clone(level.network_ids_arc());
    let [_, second] = [1, 2].map(|uuid| {
        level.entities.spawn_player(
            &ids,
            uuid,
            Vec3::ZERO,
            Rotation::default(),
            PlayerData::placeholder(),
        )
    });
    let stacks = Stacks::default();
    let coal = ItemStack::new(COAL.0, 2);
    let diamonds = ItemStack::new(DIAMOND.0, 3);
    let cursor = stacks.insert(coal.clone()).expect("cursor");
    let input = stacks.insert(diamonds.clone()).expect("input");
    let picker = Uuid::from_u128(1);
    let other = Uuid::from_u128(2);
    {
        let mut view = crate::LevelView::new(HookWorld::NONE, 0, 0, &stacks);
        view.damage = Some(DamageWorld::Split(None, &mut *level.entities));
        view.picker = Some(1);
        view.set_menu_cursor(picker, cursor).expect("set cursor");
        view.set_menu_slot(picker, 1, input).expect("set input");
        assert!(view.set_menu_cursor(other, cursor).is_err());
        assert!(view.set_menu_slot(other, 1, input).is_err());
        for slot in [0, 5, 36] {
            assert!(view.set_menu_slot(picker, slot, input).is_err());
        }
        for slot in [
            "horse.chest",
            "horse.0",
            "player.cursor",
            "player.crafting.0",
        ] {
            assert!(view.set_slot(picker, slot, input).is_err());
        }
        let held = view.menu_cursor(picker).expect("read cursor");
        let grid = view.menu_slot(picker, 1).expect("read input");
        assert_eq!(stacks.get(held).expect("held"), coal);
        assert_eq!(stacks.get(grid).expect("grid"), diamonds);
    }
    menu::open_plugin(
        &mut level,
        second,
        menu::MenuKind::Hopper,
        Component::text("Test"),
        vec![],
    )
    .expect("open menu");
    let mut view = crate::LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.damage = Some(DamageWorld::Split(None, &mut *level.entities));
    view.picker = Some(2);
    assert!(view.set_menu_cursor(other, cursor).is_err());
    assert!(view.set_menu_slot(other, 1, input).is_err());
}

#[test]
fn ender_chest_lent_storage_and_menu_open_without_entities() {
    use soulshale_data::item::ids::{DIAMOND, EMERALD, GOLD_INGOT};
    use soulshale_game::hooks::{HookWorld, LentMenu};
    use soulshale_plugin_host::api::{InventoriesRead, InventoriesWrite};

    struct FakeSlots {
        inventory: PlayerInventory,
        state: menu::MenuState,
        items: Vec<ItemStack>,
    }
    impl MenuSlots for FakeSlots {
        fn state(&mut self) -> &mut menu::MenuState {
            &mut self.state
        }
        fn state_ref(&self) -> &menu::MenuState {
            &self.state
        }
        fn slot_count(&self) -> usize {
            self.items.len()
        }
        fn item(&self, slot: usize) -> &ItemStack {
            self.items.get(slot).unwrap_or(&ItemStack::EMPTY)
        }
        fn item_mut(&mut self, slot: usize) -> Option<&mut ItemStack> {
            self.items.get_mut(slot)
        }
        fn set_item(
            &mut self,
            _data: Option<&soulshale_gamedata::GameData>,
            slot: usize,
            stack: ItemStack,
        ) {
            if let Some(cell) = self.items.get_mut(slot) {
                *cell = stack;
            }
        }
        fn quick_move(
            &mut self,
            _data: Option<&soulshale_gamedata::GameData>,
            _slot: usize,
            _ctx: soulshale_game::inventory::ClickContext,
            _drops: &mut Vec<soulshale_game::inventory::Drop>,
        ) -> ItemStack {
            ItemStack::EMPTY
        }
        fn inventory(&mut self) -> &mut PlayerInventory {
            &mut self.inventory
        }
        fn inventory_ref(&self) -> &PlayerInventory {
            &self.inventory
        }
    }
    struct FakeLent {
        slots: FakeSlots,
        owner: u128,
    }
    impl LentMenu for FakeLent {
        fn inventory(&self) -> &PlayerInventory {
            &self.slots.inventory
        }
        fn inventory_mut(&mut self) -> &mut PlayerInventory {
            &mut self.slots.inventory
        }
        fn slots(&self) -> &dyn MenuSlots {
            &self.slots
        }
        fn slots_mut(&mut self) -> &mut dyn MenuSlots {
            &mut self.slots
        }
        fn storage_owner(&self) -> Option<(u128, bool)> {
            Some((self.owner, true))
        }
    }

    let viewer = 10;
    let owner = 20;
    let inventory = PlayerInventory::default();
    let mut items = vec![ItemStack::EMPTY; 63];
    items[0] = ItemStack::new(DIAMOND.0, 3);
    items[26] = ItemStack::new(EMERALD.0, 9);
    let mut lent = FakeLent {
        slots: FakeSlots {
            state: inventory.state_ref().clone(),
            inventory,
            items,
        },
        owner,
    };
    let stacks = Stacks::default();
    let gold = stacks
        .insert(ItemStack::new(GOLD_INGOT.0, 5))
        .expect("gold");
    let ender = Holder {
        size: soulshale_abi::size_of::<Holder>(),
        kind: holder::ENDER_CHEST,
        entity: Uuid::from_u128(owner),
        pos: soulshale_abi::BlockPos { x: 0, y: 0, z: 0 },
        world: soulshale_abi::WorldHandle {
            index: 0,
            generation: 0,
        },
        container: 0,
    };
    let mut view = crate::LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.lent = Some((viewer, &mut lent));
    assert_eq!(view.holder_size(&ender), Ok(27));
    let mut out = [item_stack::EMPTY; 27];
    view.slots(&ender, 0, &mut out).expect("read lent storage");
    assert_eq!(
        stacks.get(out[0]).expect("s0"),
        ItemStack::new(DIAMOND.0, 3)
    );
    assert_eq!(
        stacks.get(out[26]).expect("s26"),
        ItemStack::new(EMERALD.0, 9)
    );
    assert_eq!(
        view.slots(&ender, 27, &mut out[..1]).map_err(|e| e.code),
        Err(status::INVALID_ARGUMENT)
    );
    view.set_slots(&ender, 5, &[gold])
        .expect("write lent storage");
    let mut one = [item_stack::EMPTY; 1];
    view.slots(&ender, 5, &mut one).expect("read written slot");
    assert_eq!(
        stacks.get(one[0]).expect("s5"),
        ItemStack::new(GOLD_INGOT.0, 5)
    );
    // Regression: menu_open works for lent viewer even without entities().
    assert_eq!(view.menu_open(Uuid::from_u128(viewer)), Ok(false));
    assert_eq!(
        view.menu_open(Uuid::from_u128(999)).map_err(|e| e.code),
        Err(status::WRONG_OWNER)
    );
}

#[test]
fn plugin_world_ender_chest_bounds_and_absent_player() {
    use soulshale_base::Vec3;
    use soulshale_data::item::ids::DIAMOND;
    use soulshale_game::hooks::{DamageWorld, HookWorld};
    use soulshale_game::player::PlayerData;
    use soulshale_plugin_host::api::InventoriesRead;
    use soulshale_world::entity::Rotation;

    let mut level = crate::test_level::flat_level();
    let ids = std::sync::Arc::clone(level.network_ids_arc());
    let player_id = level.entities.spawn_player(
        &ids,
        77,
        Vec3::ZERO,
        Rotation::default(),
        PlayerData::placeholder(),
    );
    slot_items::slot_put(
        &mut level,
        player_id,
        EntitySlot::EnderChest(3),
        ItemStack::new(DIAMOND.0, 2),
        false,
    );
    let stacks = Stacks::default();
    let mut view = crate::LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    view.damage = Some(DamageWorld::Split(None, &mut *level.entities));
    let ender = Holder {
        size: soulshale_abi::size_of::<Holder>(),
        kind: holder::ENDER_CHEST,
        entity: Uuid::from_u128(77),
        pos: soulshale_abi::BlockPos { x: 0, y: 0, z: 0 },
        world: soulshale_abi::WorldHandle {
            index: 0,
            generation: 0,
        },
        container: 0,
    };
    let absent = Holder {
        entity: Uuid::from_u128(88),
        ..ender
    };
    assert_eq!(size(&view, &stacks, &ender), Ok(27));
    assert_eq!(
        size(&view, &stacks, &absent).map_err(|e| e.code),
        Err(status::NOT_FOUND)
    );
    assert_eq!(
        read(&view, &stacks, &ender, 3, 1).expect("read"),
        vec![ItemStack::new(DIAMOND.0, 2)]
    );
    assert_eq!(
        read(&view, &stacks, &ender, 27, 1).map_err(|e| e.code),
        Err(status::INVALID_ARGUMENT)
    );
    assert_eq!(menu_open(&view, Uuid::from_u128(77)), Ok(false));
    assert_eq!(
        menu_open(&view, Uuid::from_u128(88)).map_err(|e| e.code),
        Err(status::NOT_FOUND)
    );
    let mut out = [item_stack::EMPTY; 1];
    assert_eq!(
        view.slots(&absent, 0, &mut out).map_err(|e| e.code),
        Err(status::NOT_FOUND)
    );
}
