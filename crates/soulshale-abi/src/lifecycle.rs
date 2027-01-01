//! `soulshale.lifecycle`: the plugin's own folder, the other plugins and the services plugins
//! offer each other.

use super::prelude::*;

decl! {
    types {
        /// Since 1.3. Takes how a change of a plugin ended ([`ChangeSpec::done`]), on the global
        /// owner.
        pub type ChangeFn =
            unsafe extern "C" fn(user: *mut c_void, ctx: Ctx, end: *const PluginChange) -> Status;
        /// Since 1.4. Takes how the last save of a stop ended ([`LastSaveSpec::done`]).
        pub type LastSaveFn =
            unsafe extern "C" fn(user: *mut c_void, save: *const LastSave) -> Status;
    }
    consts {
        /// Since 1.3. What a plugin does ([`PluginStatus::state`]).
        pub mod plugin_state: u32 {
            /// It runs.
            RUNNING = 0,
            /// It is turned off.
            DISABLED = 1,
            /// It did not start, or crashed; [`PluginStatus::reason`] says why.
            FAILED = 2,
            /// It starts with the next start of the server.
            NEXT_START = 3,
            /// It loads right now, or waits for its last calls to end before it does.
            STARTING = 4,
        }
        /// Since 1.3. How a change of a plugin ended ([`PluginChange::result`]).
        pub mod change_result: u32 {
            /// It is off, also after a restart.
            OFF = 0,
            /// It runs.
            ON = 1,
            /// It runs from the next start of the server on; [`PluginChange::text`] says what of
            /// it is read only then.
            NEXT_START = 2,
            /// It was not turned on, off or loaded; [`PluginChange::text`] says why.
            FAILED = 3,
        }
    }
    structs {
        /// An enabled plugin (`plugins`).
        pub struct PluginEntry {
            /// Size of this record in bytes.
            pub size: u32,
            /// Its id.
            pub id: Str,
            /// Its version.
            pub version: Str,
        }
        /// A service another plugin offers (`find_service`).
        pub struct ServiceInfo {
            /// Size of this record in bytes.
            pub size: u32,
            /// The version it was offered with.
            pub version: u32,
            /// The table (any `repr(C)` record the plugins agree on).
            pub table: Ptr,
        }
        /// Since 1.3. A plugin, whether it runs or not (`all_plugins`).
        pub struct PluginStatus {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`plugin_kind`](crate::interop::plugin_kind).
            pub kind: u32,
            /// One of [`plugin_state`].
            pub state: u32,
            /// Its id; the name of a hosted plugin.
            pub id: Str,
            /// Names it for `set_plugin_enabled` also when another kind has a plugin of the same
            /// id: `native:<id>`, `wasm:<id>` or `java:<name>`.
            pub key: Str,
            /// Its name.
            pub name: Str,
            /// Its version.
            pub version: Str,
            /// The section `/plugins` lists it under (`WASM`, `Bukkit`, `Paper`); empty for a
            /// native plugin.
            pub group: Str,
            /// Why it does not run, or what of a running one failed (its world generator); empty
            /// when nothing is known.
            pub reason: Str,
            /// Its file or folder, as a path in the plugins folder; empty when it is not known.
            pub file: Str,
        }
        /// Since 1.3. How a change of a plugin ended ([`ChangeFn`]).
        pub struct PluginChange {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`change_result`].
            pub result: u32,
            /// What the operator would be told beside the result: the reason after
            /// [`change_result::FAILED`], else what to know about it (its data pack stays on, only
            /// operators can join); may be empty.
            pub text: Str,
        }
        /// Since 1.3. Who gets the end of a change (`set_plugin_enabled`, `load_plugin`).
        pub struct ChangeSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// Runs once with the end; not when the calling plugin or the server stops before.
            pub done: ChangeFn,
            /// Frees `user` after `done`, or without it.
            pub drop: Option<DropFn>,
            /// Passed to `done` and `drop`.
            pub user: *mut c_void,
        }
        /// Since 1.4. How the last save of a stop ended ([`LastSaveFn`]).
        pub struct LastSave {
            /// Size of this record in bytes.
            pub size: u32,
            /// Whether everything is saved: all players with their statistics and advancements,
            /// and all worlds, as they were at the end, are where they survive the end of the
            /// process. With 0 take every player as not saved: the next start may have an older
            /// state of it.
            pub saved: Bool,
            /// What is not saved, as the console says it; empty when everything is.
            pub missing: Str,
        }
        /// Since 1.4. What runs after the last save of a stop (`after_last_save`).
        pub struct LastSaveSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// Runs once, after the save; not at all when the plugin is turned off or replaced
            /// before.
            pub done: LastSaveFn,
            /// Frees `user` after `done`, or without it. Not called when the process ends first.
            pub drop: Option<DropFn>,
            /// Passed to `done` and `drop`.
            pub user: *mut c_void,
        }
    }
}

output_by_pointer!(ServiceInfo);

interface! {
    /// The plugin's folder, the other plugins and services.
    pub interface Lifecycle = "soulshale.lifecycle" (1, 5), export soulshale_lifecycle {
        /// The plugin's data folder (`plugins/<id>/`), created by the host.
        fn data_dir(plugin: PluginId) -> Str [host];
        /// The enabled plugins in load order, native ones included, but no Java plugins.
        fn plugins(plugin: PluginId) -> Each<PluginEntry> [host];
        /// Offers a service to other plugins: a table of functions (any `repr(C)` record,
        /// static or alive until withdrawn) under a name and version; replaces the plugin's
        /// earlier offer of that name.
        fn provide_service(plugin: PluginId, name: Str, version: u32, table: Ptr) [host];
        /// Withdraws a service of the plugin.
        fn withdraw_service(plugin: PluginId, name: Str) [host];
        /// The newest table offered under a name; [`status::NOT_FOUND`] when nobody offers it.
        fn find_service(plugin: PluginId, name: Str) -> ServiceInfo [host];
        /// Since 1.1. Holds an empty server awake (`performance.sleep`) while `awake` is true:
        /// for work of a plugin that a sleep would interrupt (a running job), also of a plugin
        /// that is otherwise `sleep-safe`. A disabled plugin holds nothing.
        fn keep_awake(plugin: PluginId, awake: Bool) [host];
        /// Since 1.2. The id of the plugin that calls, as its `plugin.toml` has it. For a library
        /// that names things after the plugin it is built into (`<plugin id>:<name>`). Stays the
        /// same while the server runs, and works in `load` too.
        fn plugin_id(plugin: PluginId) -> Str [host];
        /// Since 1.3. Every plugin, whether it runs or not: native plugins, the plugins of the
        /// WebAssembly layer and the Java plugins. What `/soulshale plugins` shows.
        fn all_plugins(plugin: PluginId) -> Each<PluginStatus> [host];
        /// Since 1.3. Turns a plugin on or off, also for the next starts, as
        /// `/soulshale plugins enable` and `disable` do. `id` is an id, a name or a
        /// [`PluginStatus::key`]. It happens between two ticks, after the current call ended;
        /// `done` gets the end.
        ///
        /// Refused at once, without a call of `done` or `drop`: [`status::DENIED`] for a plugin
        /// that turns itself off, for a WebAssembly plugin and while `commands.blocked` has the
        /// command; [`status::NOT_FOUND`] for an unknown plugin (`done` gets it where Java plugins
        /// run: their files are looked through first); [`status::INVALID_ARGUMENT`] when several
        /// plugins have the name.
        fn set_plugin_enabled(plugin: PluginId, id: Str, on: Bool, spec: In<ChangeSpec>) [host];
        /// Since 1.3. Loads and enables the jar `file` of the plugins folder (`Shop.jar`, a file
        /// name without a folder), as `/soulshale plugins load` does. Only for Java plugins: a new
        /// native plugin loads at the next start. Else as `set_plugin_enabled`, with
        /// [`status::INVALID_ARGUMENT`] for anything that is no name of a jar and
        /// [`status::UNSUPPORTED`] when nothing runs Java plugins.
        fn load_plugin(plugin: PluginId, file: Str, spec: In<ChangeSpec>) [host];
        /// Since 1.4. Has `done` of `spec` called when the server stops, after the last save of
        /// the players and worlds and with its result, for work that needs the final state on
        /// disk, such as releasing the players for another server. With
        /// `restart.keep-players` it runs before the new program takes over. Ask in `load`,
        /// `enable` or any later call, also in `disable`; a plugin's calls run in the order it
        /// asked for them.
        ///
        /// The plugin is disabled by then. `done` runs on a thread of its own, without the lock of
        /// a `serialized` plugin, beside those of the other plugins. It may block, for a database
        /// for example. All plugins together have 10 seconds: after that the console names those
        /// that are not done, and the server ends without them, also in the middle of their work.
        /// Of the host's functions only the log answers it, and since 1.5 the saved records of the
        /// players: `saved_data` and `saved_record` of `soulshale.players`. Every other is
        /// [`status::DISABLED`].
        ///
        /// Those two give what the last save left on disk, also of a player who was online until
        /// the stop, never an older state. With `saved` 0 they answer [`status::ERROR`] for every
        /// player. When a plugin provides the player data store, which is closed by then, they
        /// answer [`status::UNSUPPORTED`]: that plugin has the records.
        ///
        /// There is no call when the process crashes or is killed, for a plugin whose `disable`
        /// did not run to its end, and for no plugin when the server had to end without one that
        /// did not return from `disable`. So it can speed up a release, but the next start has to
        /// do what is left. After a crash of a world the server still stops in order: `done` runs
        /// with `saved` 0.
        ///
        /// [`status::LIMIT`] beyond 16 calls of one plugin, [`status::WRONG_PHASE`] once the last
        /// save is over.
        fn after_last_save(plugin: PluginId, spec: In<LastSaveSpec>) [host];
    }
}

unit!(Lifecycle);
