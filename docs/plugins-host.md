# Build a host

This guide is for server authors who want to run Soulshale plugins, and with them the Bukkit
layer's Paper and Spigot plugins, on their own server. The plugin side is in
[Plugin development](plugins.md). The contract itself is the C ABI of
[`soulshale-abi`](../crates/soulshale-abi): the header
[`soulshale.h`](../crates/soulshale-abi/include/soulshale.h) and the docs of each function. This
page collects the rules that are spread over those docs.

## Two ways to host

**A Rust server uses [`soulshale-plugin-host`](../crates/soulshale-plugin-host).** The crate is
independent of Soulshale's engine. It brings everything the plugin host answers itself:

- loading and validation of packages, `plugins.pins`;
- contexts, the event bus, the scheduler queues;
- serialized plugins and nesting, child plugins, services;
- the configuration store, `last_error`, contained panics and crash attribution.

The server implements generated traits, one per interface:

- `<Area>Global` on its server type (the `[global]` functions);
- `<Area>Read` / `<Area>Write` on the view of a world its owner lends for a call;
- [`ServerHost`](../crates/soulshale-plugin-host/src/server.rs) for the few services the host
  needs: background threads, world tasks, operator checks.

Every trait method has a default that answers `UNSUPPORTED` (`WRONG_OWNER` for writes through a
read-only view), so a server implements only what it offers. The server calls the host at its
hook points: `load`, `enable_all`, `run_global_tasks`, `run_world_tasks`, `player_join`,
`player_chat` and the other event functions, then `disable_all`. It hands the plugins' command
trees ([`command_trees`]), generators ([`take_chunk_generator`]) and packet listeners
([`PacketProtocol`]) to its own systems.

[`examples/mini_host.rs`](../crates/soulshale-plugin-host/examples/mini_host.rs) is a complete
host with one world and one player:

```sh
cargo run -p soulshale-plugin-host --example mini_host -- path/to/plugins
```

Soulshale itself uses the same crate. Its adapters (Brigadier tree, packet tap, chunk
generator and structure slots) are in `crates/soulshale-server/src/plugins/`.

[`command_trees`]: ../crates/soulshale-plugin-host/src/commands.rs
[`take_chunk_generator`]: ../crates/soulshale-plugin-host/src/generator.rs
[`PacketProtocol`]: ../crates/soulshale-plugin-host/src/packets.rs

**Any other language implements the C ABI directly.** It provides:

- the root table (`SoulHostRoot`: `log`, `last_error`, `interface`);
- one table per interface it offers;
- the `[host]` functions: registration, scheduling, events, configuration.

The rest of this page applies to both ways. A host built on `soulshale-plugin-host` gets
everything marked *(crate)* without writing it.

## Interfaces, versions and partial support

- `interface(plugin, name, major, min_minor, minor_out)` returns the table of an interface. It
  returns null when the host does not offer it, or offers only a minor below `min_minor`. A null
  table is normal: plugins treat the interface as optional or refuse to load with a clear
  message.
- A table starts with its `size`. A minor only appends functions, and a record only appends
  fields after its `size`. Plugins built against a newer minor check the size before they call
  a newer function. In an array, records with a `size` are `size` bytes apart (e.g. the
  `CommandArg`s of a command): write them with your record size and step by it when you read.
- **Every slot of a table you hand out must be a valid function pointer.** A function you do not
  implement answers `UNSUPPORTED` (`2`). The same goes for every property or action code of
  `entities.get/set/act`, `blocks.prop/act` and `worlds.prop`.
- Report errors through the status and set the message for `last_error`. Never unwind or crash
  across the boundary.

### Tiers

Every function has a tier, listed in
[`soulshale_abi::tiers`](../crates/soulshale-abi/src/tiers.rs) and shown in the header as
`/* Tier: ... */`:

| Tier | Interfaces | Meaning |
|---|---|---|
| core | lifecycle, data, events, commands, scheduler, server, worlds, players | What plugins need to start. Serve these first. |
| common | entities, blocks, chunks, items, inventories, scoreboard, bossbars, recipes, advancements, ai, network, slots, maps, raids, loot, worldgen | The rest of the Vanilla game. |
| extension | hosting, bedrock, plus single functions of the other tiers | Features only some servers have: operator tools (maintenance, restarts, backups, pre-generation), `server_rule`, chunk captures and queued chunk I/O, multi-version client info. |

The Open Bukkit Layer needs, **to start**:

- data (the configuration store);
- lifecycle (`data_dir`);
- server (`stats`);
- events (`subscribe`);
- commands (`add`);
- worlds (`list`, `info`);
- the scheduler with the `EXCLUSIVE` owner.

**For the common plugins** it also needs players, entities, blocks, items (SNBT), inventories and
scoreboard. Without the rest, only the Bukkit methods that use it fail, with
`UnsupportedOperationException`.

## Lifecycle *(crate)*

1. The host opens `plugins/<id>/` (`plugin.toml`, the library) and calls the exported
   `soulshale_plugin_abi`. It validates the `PluginInfo`:
   - `abi_major` 1, and `abi_minor` not above its own;
   - `target` equal to its own target triple;
   - `data_version` 0 or its own;
   - the `size` of the info.
2. It calls `load(root, plugin)` before any world exists. Registration happens only here:
   commands, events, permissions, providers, generators.
3. Once the server runs, it calls `enable(ctx)`: on the global owner, or with
   `EXCLUSIVE_LIFECYCLE` on the exclusive owner with every world.
4. At shutdown (or before a development reload) it calls `disable(ctx)`. Libraries are never
   unloaded while the process runs, except child plugins.
5. When `load` or `enable` fails, the host logs it and disables that plugin. The others keep
   running.
6. A plugin call that panics answers `PANICKED`. The host disables the plugin and the server
   keeps running.

## Owners, contexts and threads

- `[global]` functions may be called from **any thread**, including plugin threads (the
  Open Bukkit Layer's JVM). They answer from server-wide state, which may be up to one tick old.
- `[read(x)]` and `[write(x)]` take the `Ctx` of a callback. A host may accept any live context
  that can reach the subject `x`, which is simplest for a single-threaded server. `WRONG_OWNER`
  is the refusal a multithreaded host gives when the context's owner does not own `x`. A
  context is valid only during its callback. Refuse a stale one with `WRONG_PHASE` *(crate)*.
- Owners (`owner::*`):

  | Owner | Runs |
  |---|---|
  | `GLOBAL` | Between ticks, without worlds. |
  | `EXCLUSIVE` | Between ticks with every world lent, while no world ticks. |
  | `WORLD`, `REGION`, `ENTITY` | During the owning world's turn. |
  | `BACKGROUND` | On a background thread. |

  Plugins with `EXCLUSIVE_LIFECYCLE` (the Open Bukkit Layer) need `EXCLUSIVE`. A single-threaded
  server can run every owner on its main thread.
- Threading of a plugin: `threading = "concurrent"` in `plugin.toml`, or the `CONCURRENT` flag
  in its `PluginInfo` (ABI 1.2). Without either, the plugin is *serialized*: the host never
  calls it on two threads at once *(crate: one lock per plugin)*.
- Calls into the host from a callback may call plugins again (an event fired by a plugin call).
  The host refuses nesting deeper than `MAX_CALL_DEPTH` (8) *(crate)*.

## Ticks and tasks *(crate)*

Within a tick, the server calls:

1. `run_global_tasks` (global and exclusive tasks) between ticks, before the worlds tick;
2. `run_world_tasks` once per world tick, with the world borrowed.

A task with delay 0 runs at its owner's next turn. A task whose owner disappears (the world
unloads, the entity leaves) is dropped without running. Background tasks run on threads the
server gives through `ServerHost::spawn_background`.

## Events

- `events.subscribe` takes a kind and a priority:
  `LOWEST` < `LOW` < `NORMAL` < `HIGH` < `HIGHEST` < `MONITOR`.
- **Which kinds you fire.** List them in `events.fired_kinds` (events 1.25). `subscribe`
  answers `UNSUPPORTED` for a built-in kind you never fire, so plugins know at once that it never
  comes. With the crate, set `Settings::fired_events`.
- **Dispatch contract (the Open Bukkit Layer relies on it):**
  - one event record per dispatch, passed unchanged to every handler;
  - handlers called in ascending priority, each exactly once;
  - `MONITOR` last;
  - `cancelled` and the writable fields carried from one handler to the next.

  The layer keeps per-event state by the record's address.
- The docs of each kind in
  [`events/kinds.rs`](../crates/soulshale-abi/src/events/kinds.rs) say:
  - on which owner it fires;
  - whether it is cancellable and what cancelling undoes;
  - which fields handlers may change;
  - whether it fires before or after the effect.

  Fire related kinds in Vanilla's order: login, then join; damage, then death, then drops;
  break, then drops. Batched kinds (`PLAYERS_MOVED`) and per-packet kinds (`PLAYER_MOVE`) are
  separate subscriptions.

## Memory and handles

- Strings, lists and records handed to a plugin's sink are valid only during the push.
- Out-pointers are the plugin's. `StrBuf` answers `BUFFER_TOO_SMALL` with the needed length.
- `ItemStack` handles are owned by whoever created them:
  - `items.create` / `from_snbt` give owned stacks that the plugin frees with `items.release`;
  - stacks in event records are borrowed for the callback.
- A plugin's `drop` callbacks (tasks, handlers, providers) run exactly once, when the host lets
  go of the registration *(crate)*.

## What the server says about itself

- `data.game` (data 1.8) gives:
  - the Minecraft version and the data version;
  - the protocol version;
  - the server software's name and version.

  The Open Bukkit Layer reports these to plugins (`Bukkit.getName()`, `getDataVersion()`). With the
  crate, set `Settings::game` and `Settings::data_version`.
- Block states: a block type's states have consecutive ids, starting at
  `BlockTypeInfo.first_state` (data 1.8). WorldEdit relies on it through the layer.
- Files: the Open Bukkit Layer reads `server.properties` and writes `bukkit.yml`, `commands.yml` and
  `config/` in the working directory. Run the server with its server folder as the working
  directory.

## Check a host: the conformance kit

The conformance plugin
[`soulshale-conformance`](../crates/soulshale-plugin-host/tests/plugins/conformance) calls every
function of every interface through the C ABI with empty arguments: in `load`, then in `enable`
with the global owner's context. It accepts any minor of every interface and skips functions a
server's table lacks. Build it and install it like any plugin:

```sh
cargo build --release -p soulshale-conformance
mkdir -p <server>/plugins/conformance
cp crates/soulshale-plugin-host/tests/plugins/conformance/plugin.toml <server>/plugins/conformance/
cp target/release/libsoulshale_conformance.so <server>/plugins/conformance/   # .dylib, .dll elsewhere
```

After the server started, the plugin's data folder holds two files:

- `conformance.txt`: one `<phase> <Interface>.<function> <status>` per call, `-1` for absent;
- `conformance-report.txt`: per tier and per interface, how many functions the server
  - serves (answers with a status of the ABI);
  - answers `UNSUPPORTED`;
  - lacks;
  - answers *wrongly*: `PANICKED` or a status the ABI does not know.

A host is conformant when no call crashed it and the *wrong* column is zero everywhere. The
served share of the core tier says how far the Open Bukkit Layer gets. The kit checks that every
function answers, not that the answers are right. Run real plugins for that.
