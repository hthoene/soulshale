# Scheduler

[Plugin development](plugins.md) › Scheduler

Tasks run on owners ([Concepts](plugins-concepts.md#owners-and-contexts)):

```rust
// Once, on a player's owner, a second later.
scheduler::run_on(Owner::of_entity(player), 20, move |ctx| {
    ctx.entity(player).set_glowing(false)
})?;

// Every five seconds on the global owner.
scheduler::every(Owner::Global, 0, 100, |_ctx| soulshale_plugin::server::broadcast("Tip: ..."))?;

// Slow work off the game.
scheduler::run_concurrent(move || save_to_database(&stats))?;
```

- Delays and periods are in ticks.
- A task on an entity's owner works for every entity: players, mobs, displays, items. It runs in
  the world the entity is in when the task is due, also after a portal or a teleport to another
  world.
- When the entity was removed or unloaded with its chunk by then (or the player is offline), the
  task ends: the closure is dropped without running. It does not wait for the entity to come
  back. Scheduling itself succeeds, also for an unknown UUID. Plugins that use the C ABI or
  WebAssembly can set `retired`, which then runs instead.
- `run_on` and `every` return a `TaskId`; `cancel()` stops the task (a running call finishes).
- A background task may not touch the game; it schedules a task on an owner for that. It counts as
  a callback, not as one of the plugin's own threads: `World::read_chunk_queued`,
  `write_chunk_queued` and `capture_chunks` answer `WRONG_OWNER` in it
  ([Large edits](plugins-worlds.md#large-edits)).
- A background task has to return ([Background tasks](#background-tasks)).
- Tasks get no plugin state; they capture what they need (an `Arc`, a UUID).

## Which thread a task runs on

In the `balanced` and `performance` profiles every world has its own thread, and the worlds tick at
the same time. In `vanilla` (`parallel-dimensions = false`) one thread ticks them one after another,
and all tasks run on it.

| Owner | Where it runs | Do other worlds wait? |
|---|---|---|
| `Owner::World`, `Owner::Region` | On the thread of the world | No |
| `Owner::Entity` | On the thread of the world the entity is in | No |
| `Owner::Global` | On the server's thread, before the worlds tick | Yes, all of them |
| `Owner::Exclusive` | On the server's thread, which borrows every world for it | Yes, all of them |
| `Owner::Background` | On the threads for background work | No |

`/soulshale profile` shows the time of world and entity tasks as `<world>: plugins`, and that of global
and exclusive tasks as `server: before worlds, global tasks of plugins`. Further rows show the search for
the worlds of entity tasks and the player input that is handled before the worlds tick.

**What makes worlds wait for each other**

- **A `serialized` plugin, which is the default.** Only one of its callbacks runs at a time. Its tasks
  are on the threads of their worlds, but wait there for each other. With many tasks in several worlds,
  make the plugin `concurrent` ([Threading](plugins-concepts.md#threading)).
- **Work in global tasks.** Also when the task only goes through mobs or blocks of one world.
- **A new task for a mob from a global or background task.** The server does not know the mob's world
  there. It borrows every world once and looks for the mob. A repeating task pays this only once, a new
  task in every tick pays it every time.
- **Handlers of what players do.** While a plugin listens to joins, quits, clicks on blocks or
  entities, attacks, damage of entities, broken blocks, sneaking, sprinting, flying, another hotbar slot,
  swapped hands or dropped items, the server's thread handles the packets that can fire an event some
  plugin listens to, one world after another, as on Paper. If a plugin then also listens to
  `PlayerMove` or `PlayersMoved`, that is nearly every packet. It does not matter whether one plugin
  listens to both or two plugins do. Tasks without a delay that such a handler schedules for its
  world run there too. All other tasks stay on their world's thread.

**How to keep work on the thread of a world**

```rust
// Bad: every tick a global task makes a new task for each mob.
scheduler::every(Owner::Global, 0, 1, move |_ctx| {
    for mob in mobs.iter().copied() {
        scheduler::run_on(Owner::of_entity(mob), 0, move |ctx| think(ctx, mob))?;
    }
    Ok(())
})?;

// Good: one repeating task for each mob, made once. It ends with the mob.
scheduler::every(Owner::of_entity(mob), 1, 1, move |ctx| think(ctx, mob))?;

// Also good: one repeating task for each world, for all its mobs.
scheduler::every(Owner::World(world), 1, 1, move |ctx| think_all(ctx, world))?;
```

- Start the tasks of a mob where it spawns: in a handler or a task of its world.
- Keep handlers of moves short, and listen to `PlayerMove` or `PlayersMoved` only if you need
  the steps. A repeating task that reads the places of the players costs less when a second is early enough.

## Background tasks

**A background task has to return.** Give everything it waits for a time limit: connections,
database queries, answers of other plugins. For work that goes on for the whole run, use
`every_concurrent` instead of a loop that never ends.

| Function | In a `serialized` plugin | Use it for |
|---|---|---|
| `run_concurrent`, `every_concurrent` | The task runs beside the plugin's events and commands. | Everything that waits: files, databases, the network |
| `run_async`, `every` with `Owner::Background` | The task is the one callback that runs at a time. Events and commands of the plugin wait for it, and the world with them. | Short work that must not run at the same time as the rest of the plugin |

In a `concurrent` plugin both do the same ([Threading](plugins-concepts.md#threading)).
`run_concurrent` and `every_concurrent` came with SDK 2.1 (`CONCURRENT` in `soulshale.scheduler` 1.3).

**Several `run_concurrent` tasks run at the same time.** If two of them write the same file, the
order is open and they can overwrite each other. Put a `Mutex` around the writing, or write from one
`every_concurrent` task: it never runs twice at once.

- **All plugins share the threads.** There are as many as the server has compute threads, so only a
  few on a small server. Tasks that hang keep their threads, and once all are taken, no background
  task of any plugin runs any more.

The console names the plugin when a task takes too long:

- The server has waited 5 seconds for a `serialized` plugin that is busy with a `run_async` task. The
  author can change the task to `run_concurrent`:

  ```text
  Plugin my-plugin holds up the server: Server thread has waited 5 s for a background task of the plugin to return (on Plugin compute #1). The plugin is `serialized`, so its events and commands wait until then. Its author can let such tasks run beside them: docs/plugins-scheduler.md#background-tasks
  ```

- A task has waited 10 seconds for a thread while others keep theirs for just as long. The message
  comes again every minute while it lasts:

  ```text
  A background task of plugin other-plugin has waited 10 s for a thread. All plugins share these threads, and background tasks that do not return keep them: my-plugin (2, the longest for 34 s)
  ```

What happens when the server stops:

1. Each plugin's `disable` runs. Background tasks that have not started by then no longer run, so
   save in `disable` itself, not in a task it starts. If a task keeps a `serialized` plugin busy, the
   server waits up to 10 seconds for it, then goes on without calling `disable`.
   For a `disable` that does not return, see
   [When the server stops](plugins-concepts.md#when-the-server-stops).
2. The server saves the players and worlds. Then the work of
   [`after_last_save`](plugins-concepts.md#after-the-last-save) runs, for up to 10 seconds.
3. It waits up to 10 seconds for the background tasks that still run. Then the process ends, also in
   the middle of a task. The console names the plugin:

```text
Plugin my-plugin: a background task still runs after 10 s, the server ends without waiting for it
```
