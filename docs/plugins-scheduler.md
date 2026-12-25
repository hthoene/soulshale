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
scheduler::run_async(move || save_to_database(&stats))?;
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

## Background tasks

**A background task has to return.** Give everything it waits for a time limit: connections,
database queries, answers of other plugins. For work that goes on for the whole run, use `every` with
`Owner::Background` instead of a loop that never ends.

- **All plugins share the threads.** There are as many as the server has compute threads, so only a
  few on a small server. Tasks that hang keep their threads, and once all are taken, no background
  task of any plugin runs any more.
- **A `serialized` plugin runs one callback at a time**, and a background task is one. While it runs,
  the plugin's events and commands wait, and the world with them. Plugins with slow tasks should be
  `concurrent` ([Threading](plugins-concepts.md#threading)).

What happens when the server stops:

1. Each plugin's `disable` runs. Background tasks that have not started by then no longer run, so
   save in `disable` itself, not in a task it starts. If a task keeps a `serialized` plugin busy, the
   server waits up to 10 seconds for it, then goes on without calling `disable`.
   For a `disable` that does not return, see
   [When the server stops](plugins-concepts.md#when-the-server-stops).
2. The server saves the players and worlds.
3. It waits up to 10 seconds for the background tasks that still run. Then the process ends, also in
   the middle of a task. The console names the plugin:

```text
Plugin my-plugin: a background task still runs after 10 s, the server ends without waiting for it
```
