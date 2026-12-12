# Entity lanes: one world's entities on several cores, exactly

Crates: `soulshale-base` (`order`), `soulshale-world` (`entity::lane`, `chunks::lane`,
`ticks::lane`), `soulshale-game` (`level::lane`, `entities::lane`, `mob::lane`, `lanes`),
`soulshale-server` (`mobs::lanes`, `survival::player_ticks`, `compute`), `soulshale-config`
(`performance.region-threading.entity-lanes`).

Vanilla ticks a world's entities in one walk over the tick list (`entityTickList.forEach`). A
*lane round* runs that walk on several threads at once and ends in the same world as the serial
walk, to the bit: the same entities, positions, randoms, ids, packets and their order. Because
it is exact, it may run in every profile, `vanilla` included. It is off by default until the
rounds pay off under load: while on, the partitioned entity store costs the entity phases even in
ticks without a round.

```toml
[performance.region-threading]
entity-lanes = true   # off by default in every profile
```

## Units, reach and the planner

- A **unit** is one root of the walk with its passengers (`riding::TickWalk`, `Walk::UnitEnd`).
  Its **position** is the root's slot in the tick order.
- Every entity type has a **reach** (`mobs/lanes/reach.json`): how far its tick may read or
  write. Mobs reach their follow range plus a margin, types that teleport, explode or spread
  (endermen, creepers, clouds) have their own entry, and every entity reaches as far again as
  it moves in one tick (a player reaches 36 blocks: a death angers the neutral mobs within
  32). Types whose tick touches world-wide state (bosses, the End fight, raiders) are *main*
  types. Types whose tick reads the POI (villagers, golems, zombies
  and foxes for the village distance, bees for hives) have a *POI reach* in the same file.
- The **planner** (`mobs/lanes/plan.rs`) merges the entity cells (4 × 4 chunks) that each
  entity's reach box touches (union-find). It also merges the cells at both ends of every
  **link** of a tick (`Entities::lane_links`): the owners of pets, projectiles, pearls, hooks,
  primed TNT and clouds, the love cause of breeding animals, the player that hurt a mob within
  its memory, anger targets, shulker bullet targets, hooked entities, the entity a rocket is
  attached to, a merchant's trading player, what a mob remembers (a villager's home, job site
  and meeting point, an allay's liked player, a bee's hive and flower), the lodestone a mob's
  compass tracks (its equipment tick reads that block) and a player's open container. A link
  to something of another world joins the main lane. An entity with a POI reach is merged
  with the cells holding POI within it.
- The **despawn boundary** (`mobs/lanes/boundary.rs`): a runner sees a player another runner
  holds where it was at the start of the round. `Mob.checkDespawn` only compares the distance
  to the nearest player with the despawn ranges (`despawn_ranges`), so a mob for which some
  player might cross one of them during the walk (riding a vehicle, or where one of its pearls
  lands) joins that player's component.
- A component joins the **main lane** when it holds a main type, an entity linked through
  state only the main lane holds (NPCs, plugin goals), a section with a block whose reaction
  reaches beyond it (the chunk section flag `INTERACTIVE`: redstone sources, powered,
  triggered or attached blocks, portals, TNT; blocks that only feed a comparator do not count,
  a comparator reads them in its own scheduled tick) or lies within
  96 blocks of a raid (`getRaidAt`; raids are the main lane's). The other
  components can tick apart.
- The components are spread over the runners by their number of units (the main lane counts
  its own), the largest first. A component left with the main lane simply stays in it.

## A round

- **Threads.** The round asks the compute pool for a *gang* (`Scope::gang`): idle tick helpers
  reserved so that all runners run at the same time. It never waits for a thread: it takes
  what is free and plans that many lanes.
- **Territories.** Each lane gets a `Level` of its own (`Level::begin_lanes`): its cells'
  entity partitions, its chunks, scheduled ticks and block entities, the POI of its chunks
  (`PoiManager::begin_lanes`: sections, village centers, loaded chunks), copies of the
  settings, and empty outputs. The world's level is the main lane with everything else. The
  mob state (`WorldMobs::lend`), the mob context (`MobContext::lend`) and the survival state
  (`WorldSurvival::lend`) are split the same way. Riders and leashes go with the lane that
  holds the entity (`split_links`). Every field of these states is listed in an
  exhaustive destructuring in its `lend`/`take_back`, so a new field does not compile until it
  has a rule.
- **Walk order.** Every runner walks its units in walk order through the same code as the
  serial walk (`WorldMobs::walk`, `tick_one`). What all units share and must use in walk order
  is a *stream* of the round (`soulshale_base::order::Stream`): the level random, the sound
  seeds, the entity seeds, the entity and UUID randoms, the scheduled-tick counter, the block
  entity counters, the sensor range, a limited path budget, the activation budgets and the TNT
  limit. A unit that uses one first takes the *turn*: it waits until every unit before it has
  ended, then holds the stream until it ends. Waiting parks the thread; the runner with the
  lowest position never waits, so a round cannot deadlock.
- **Outputs.** Every runner records where each unit's entries end in every output list
  (`order::Runs`): effects, block changes, light, scheduled ticks, block events, sounds, new
  entities in the tick order, the UUID index, removals. The end of the round merges them in
  walk order, as the serial walk made them.
- **Drops** of a unit enter the world right after it (`WorldSurvival::settle`), in the serial
  walk too, so later units of the walk see them as in Vanilla.

## Players

Players are territorial like every other entity: a player's cell joins whatever its reach and
links join, and the lane holding that cell holds the player.

- **Records.** Each runner gets the core rows and the `PlayerData` of the players in its cells
  (moved, never copied: `Entities::lend_players_to_lane`, `take_players_back`) and a read-only
  copy of the others' rows for queries by box. The player lists (`players_by_uuid`, the
  world's player rows) are rebuilt per runner; a player that joins, leaves or changes worlds
  during the walk is an escape.
- **Packets.** During a round no byte reaches a socket. The sink of every player any runner
  holds (the main lane's too) is a recording sink (`entities::walk_log::RecordingSink`) that
  writes each send into its runner's *walk log*.
- **Walk log.** Besides the sends, each runner logs where a player moved (`set_pos`), which
  entities it removed, the effects each unit settled and where it delivered them (the serial
  walk delivers at fixed points: explosions, bolts, actions). The logs merge in walk order;
  `WorldSurvival::end_round` replays them on the main thread: sends go to the real sinks,
  deliveries run with the player positions and the removed entities as of their point in the
  walk (`WalkPoint`), so every connection gets the bytes of the serial walk in its order.
  Effects settled after the last delivery wait for the next one, as in the serial walk.
- **Read-only facts.** What a mob reads of a player another runner holds (`PlayerFact`) is the
  copy from the start of the round; every write to such a player escapes.

### Transfers across runners

Every link or transfer whose two ends two runners hold reads both ends before it changes
either: the far end is "not there", the tick escapes and moves nothing. Lookups by id, by box
and of chunks (`EntityStore::loc`, `contains`, `for_each_in`, `Holders::missed`) count it.
`lane_transfers` (soulshale-test) forces each such pair into two runners
(`soulshale_server::force_lanes`, test-support only) and checks the escape and that no item,
mob or player state changed: a mob picking up an item, items merging, a pearl teleporting its
owner, a leash to a knot, a mob attacking its target, a vehicle seating its passengers, a
merchant asking about its trading player and a mob's compass reading its lodestone.

## The players' ticks

The players' ticks after the level tick (`ServerPlayer.doTick`, `WorldSurvival::do_tick`) run
in rounds of the same machine (`WorldMobs::round` with a `RoundPhase` each: `EntityWalk`,
`Players`).

- **Plan.** The planner runs again after the walk (entities moved) and its territories take the
  players as units (`Plan::for_players`): a player ticks in the lane holding its cell, the main
  lane keeps the players of main cells, and a component without a player stays with the main
  lane. A unit's position is the player's index in the player order.
- **Runners.** Every runner ticks its players in player order through the same code as the
  world's thread (`WorldSurvival::tick_player_units`). The level is read only there: the lent
  level random is the one stream that moves, with the mob context's and the entity streams. The
  work-ahead of the players' walks through blocks (`inside_ahead`) is left out: the lanes do
  that work themselves.
- **Outputs.** The effects are kept per unit (`RoundEffects::Kept`), not settled: the serial
  phase settles and delivers them only after all players. Removed players, portal travels and
  entered gateways are recorded per unit too (`PlayerTicksOut`). The end of the round merges
  them in player order, replays the walk log (the players' own packets) and finishes the phase
  on the world's thread (`WorldSurvival::finish_player_ticks`): the removals' tracking
  effects, the scoreboard criteria and the delivery, as the serial phase does. A gateway or a
  block outside the runner's territory escapes before anything enters it.
- **Rule.** A round of the players' ticks needs 16 players (about 0.2 ms of player ticks) that
  can tick apart, and the same plugin rule and escape backoff as the walk.

## Escapes

What a lane reaches beyond its territory (an entity, chunk or chunk with POI it does not hold,
a player's data, a raid, state only the main lane keeps) is an *escape*: the reach data missed
a case. POI changes of block changes are recorded per unit and merged in walk order; a round in
which one runner applied such changes while another had some queued escapes, since the serial
walk would have applied the queued ones earlier. Escapes are
counted by every part of the round; the server logs them and ticks the world's entities
serially for a minute. In tests an escape fails (`ServerWorld::with_lanes`).

## When it runs

A round runs when the rule is on, the world has at least two tick threads, every plugin that
listens to an event kind that can fire in the walk or the players' ticks is region-safe (see
Plugins), and at least 48 units (about 0.5 ms of entity ticks; for the players' ticks 16
players) can tick apart. Otherwise the entities and players tick serially, with no planner
and no extra work: one core pays nothing.

A round must also pay off: planning, lending and merging grow with all units of the phase, not
only with those that tick apart. Every phase keeps its serial time per unit (a moving average
over the ticks without a round); a round that took longer, from the start of its planning to
its end, than its units would have taken serially stops the phase's rounds for 40 ticks, as a
plan without enough units does. The rounds stay exact either way; the check only decides
whether they are worth their cost (a world where nearly everything is joined to the main lane
ticks serially).

## Plugins

- Every ABI event kind says in the catalogue whether it can fire in the entity walk
  (`soulshale_abi::meta::EventRecord::walk`, `fires_in_walk`; plugin events always can): an
  entity's or player's tick (in the walk or the players' ticks) and what it sets off (damage, deaths, spawns, explosions, block
  reactions, trades, pickups). Kinds of packets, logins, chat, commands, menus, block entities,
  chunks and the world fire outside it.
- `PluginHost::region_safe` asks only the subscribers of those kinds: a plugin that is not
  region-safe (the Bukkit layer, which subscribes the kinds its Java listeners need) listening
  to one makes the walk and the players' ticks of that tick serial; listeners of packet events keep the lanes. Java
  never runs in a round, so `isPrimaryThread` and the plugins' event order stay as they are.
- In a round every runner thread is a `RoundThread` of the host: an event for a plugin that is
  not region-safe there escapes instead of reaching the plugin (a kind's flag missed a path).
- Guard: `lane_identity` listens to every kind (`soulshale_test::walk_events::EveryKind`) and
  fails on a kind a round asks for without its walk flag.

## Guards

- `lane_identity` (soulshale-test): a world with groups of mobs, and one with players that
  walk, fight, pick up, open chests, trade, throw pearls, ride, die and are kicked among villages and
  beehives, ticks serially and in rounds on 2, 4 and 8 threads, also with shaken runner timing
  (`order::set_shake`); every run must end in the serial world (world hash, every player's
  state and every connection's byte stream) with rounds of the walk and, with players, of the
  players' ticks in at least half of the ticks, and without escapes.
- `lane_transfers` (soulshale-test): every link and transfer forced across runners escapes
  without losing or duplicating anything.
- Parity verify mode: the parallel run of every scenario across dimensions ticks its entities
  in rounds whenever anything can tick apart and must equal the serial run and the golden; an
  escape fails it.
- `walk_events` (soulshale-test, in `lane_identity`): no round asks for an event kind without
  its walk flag.
- `cargo xtask lints` lists every `thread_local!` of the game and world crates with its reason.
- Exhaustive destructuring of every lent state: a new field needs a rule to compile.
