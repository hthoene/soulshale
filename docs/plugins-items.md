# Items and inventories

[Plugin development](plugins.md) › Items and inventories

## Item stacks

An `ItemStack` is a handle to a stack the server keeps for the plugin; dropping the handle
releases it. Changes go to that stack only: put it into an inventory or menu to show it.

```rust
let coin = ItemStack::of("minecraft:gold_nugget", 5)?
    .with_name(&text!("<yellow>Coin"))?;
coin.set_component("minecraft:enchantment_glint_override", "true")?;
```

- `kind`, `count`, `set_count`, `same` (same item and components, counts aside).
- Data components by name as SNBT: `component("minecraft:custom_name")`, `set_component`.
- Persistent data under the plugin's own keys: `data`, `set_data`, `remove_data`, `data_keys`.
- `to_snbt`, `from_snbt`, `to_nbt`, `from_nbt` for import and export (files, databases).

Events lend their stacks for the call (`ItemRef`): read them, or keep a copy with `to_owned()`.

## Inventories

On the owner of a player or entity (`ctx.player(uuid)`, `ctx.entity(uuid)`):

- `slot("weapon.mainhand")`, `set_slot(..)` with the slot names of `/item`
  (`armor.head`, `container.5`, `enderchest.0`, ...).
- `give(&stack)` gives a copy (dropped when the inventory is full).

## Menus

```rust
let menu = Menu::new("minecraft:generic_9x3", text!("<dark_green>Shop"))
    .set(13, ItemStack::of("minecraft:diamond", 1)?);
ctx.player(uuid).open(&menu)?;
```

Clicks arrive as `event::InventoryClick` (cancel to keep the menu as it is), closing as
`event::InventoryClose`. `menu_slot`, `set_menu_slot` and `close_menu` change an open menu.
The example `shop-menu` shows a complete shop.

Since `soulshale.inventories` 2.1:

- `create_container(size)` makes a container of up to 54 slots that lives outside any world
  until `release_container`. A menu opened over it (`MenuSpec::container`) shows its slots;
  all players looking at it share them, as on Paper with one inventory opened for several
  players, and what players put in stays when they close the menu. `container_slot` and
  `set_container_slot` read and change it from any thread, also inside events;
  `container_version` changes with every change, so a plugin can tell when to read again.
- `set_menu_title` changes the title of an open menu (`InventoryView.setTitle`).
- `menu_cursor` and `set_menu_cursor` read and set the stack on the player's cursor.

Since `soulshale.inventories` 2.2:

- `open_menu` also opens the workstations `anvil`, `crafting`, `grindstone`, `stonecutter`,
  `smithing`, `loom` and `cartography_table` without their block: they work as at the block
  and give their inputs back when they close (they take no `container`).
- `menu_data` and `set_menu_data` read and change the data slots of any open menu
  (`ContainerData`: a furnace's burn and cook times, an anvil's level cost, an enchanting table's
  costs, seed and offers, a beacon's levels and powers, a lectern's page, ...). Menus of a block
  change the block itself. `anvil_text` is the name typed into an open anvil; `anvil` and
  `set_anvil` read and change its repair item count, the level cost from which it gives no result
  (40 by default) and whether combined enchantments may exceed their maximum level.

## What one player sees

Since `soulshale.players` 2.4 a plugin can show a single player something else than the world
holds, as Paper's `Player.send…Change` methods do. Nothing of it changes the world: the next
real change, or the chunk sent again, shows the world's state again.

- `send_block_changes` shows other block states (up to 4096 per call, grouped per section);
  `send_sign` shows a sign's text, front and back, colour and glow, also on a sign that only
  `send_block_changes` put there (`sign_flag::HANGING` for hanging signs).
- `send_equipment` shows other equipment of an entity, by its network id
  (`entities::prop::NETWORK_ID`).
- `push_resource_pack` and `pop_resource_pack` load and unload resource packs; the client's
  answers arrive as `PLAYER_RESOURCE_PACK` events.
- `set_list_name` and `set_list_order` change the player's entry in everyone's player list,
  also for players that join later. A player hidden with `set_entity_hidden` also leaves the
  viewer's player list.
- `cooldown` and `set_cooldown` read and set item cooldowns by group (the `use_cooldown`
  group or the item id, e.g. `minecraft:ender_pearl`).
- `open_book` opens a book's screen without touching the player's items; `open_sign` opens
  the sign editor: on a real sign the edit is applied with the `SIGN_CHANGE` event, elsewhere
  only packet listeners see it.


## When players played

Since `soulshale.players` 2.5, `play_times` tells when a player, online or offline, first
joined, was last saved, last joined and was last seen (Bukkit's `hasPlayedBefore`,
`getFirstPlayed`, `getLastPlayed`, `getLastLogin`, `getLastSeen`). The server keeps them in the
player's data file under the keys Bukkit servers use (`bukkit.firstPlayed`, `lastPlayed`,
`lastKnownName`, `Paper.LastLogin`, `LastSeen`), so worlds moved from or to such a server keep
them.
