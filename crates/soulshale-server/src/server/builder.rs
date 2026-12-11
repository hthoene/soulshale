//! The server builder: its options and the start of a server.

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;

/// Configures and starts a server. Slots are filled here before startup; whatever is not
/// filled gets the built-in implementation.
#[derive(Debug)]
pub struct ServerBuilder {
    dir: PathBuf,
    scheduler: Slot<dyn Scheduler>,
    entity_tracker: Slot<dyn EntityTrackerProvider>,
    chunk_storage: Slot<dyn ChunkStoreProvider>,
    chunk_generator: Slot<dyn ChunkGeneratorProvider>,
    light_engine: Slot<dyn LightEngineProvider>,
    vanilla_pack: VanillaPack,
    network: bool,
    version: String,
    /// The parity harness drives the server (`test-support`).
    pub(super) harness: bool,
    /// Wraps whatever fills the `chunk-generator` slot (`test-support`).
    pub(super) wrap_generator: Option<GeneratorWrap>,
    memory_release: Option<fn()>,
    thread_memory_release: Option<fn()>,
    memory_reserve: Option<fn() -> Option<u64>>,
    /// [`ServerBuilder::sleep`].
    sleep: bool,
    /// Overrides `plugins.enabled` ([`ServerBuilder::plugins`]).
    plugins: Option<bool>,
    /// [`ServerBuilder::inherit`].
    inherited: Option<soulshale_net::Inherited>,
    /// [`ServerBuilder::adopt`].
    handed: Option<soulshale_net::handover::Package>,
}

/// A wrapper around the provider that fills the `chunk-generator` slot.
pub(super) struct GeneratorWrap(pub(super) Box<dyn FnOnce(GeneratorBox) -> GeneratorBox + Send>);

type GeneratorBox = Box<dyn ChunkGeneratorProvider>;

impl std::fmt::Debug for GeneratorWrap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GeneratorWrap")
    }
}

impl ServerBuilder {
    /// A server running in `dir` (config files and worlds).
    pub fn new(dir: impl Into<PathBuf>) -> ServerBuilder {
        ServerBuilder {
            dir: dir.into(),
            scheduler: Slot::new("scheduler"),
            entity_tracker: Slot::new("entity-tracker"),
            chunk_storage: Slot::new("chunk-storage"),
            chunk_generator: Slot::new("chunk-generator"),
            light_engine: Slot::new("light-engine"),
            vanilla_pack: VanillaPack::default(),
            network: true,
            harness: false,
            wrap_generator: None,
            memory_release: None,
            thread_memory_release: None,
            memory_reserve: None,
            sleep: false,
            plugins: None,
            inherited: None,
            handed: None,
            version: format!(
                "Soulshale {} (Minecraft {})",
                env!("CARGO_PKG_VERSION"),
                soulshale_data::version::VERSION_ID
            ),
        }
    }

    /// The allocator's way to return freed memory to the system (`malloc_trim`, `mi_collect`):
    /// the server calls it after bursts of work ([`crate::budget::Budget::release_memory`]).
    pub fn memory_release(&mut self, release: fn()) -> &mut Self {
        self.memory_release = Some(release);
        self
    }

    /// The allocator's way to return what the calling thread keeps, for allocators whose
    /// [`ServerBuilder::memory_release`] reaches only the calling thread (`mi_collect`): each
    /// long-lived thread then runs it at its next idle point after every memory release.
    pub fn thread_memory_release(&mut self, release: fn()) -> &mut Self {
        self.thread_memory_release = Some(release);
        self
    }

    /// The allocator's way to tell how much freed memory it keeps for reuse, in bytes
    /// (`soulshale memory`).
    pub fn memory_reserve(&mut self, reserve: fn() -> Option<u64>) -> &mut Self {
        self.memory_reserve = Some(reserve);
        self
    }

    /// Lets the server sleep (`performance.sleep`): [`Server::run_or_sleep`] then ends with
    /// [`Ended::Sleep`] once the paused empty server is due, and the caller keeps the listener
    /// until a player logs in. The server binary sets it.
    pub fn sleep(&mut self, on: bool) -> &mut Self {
        self.sleep = on;
        self
    }

    /// Overrides `plugins.enabled` of the configuration (off: the static build that cannot
    /// load plugins).
    pub fn plugins(&mut self, on: bool) -> &mut Self {
        self.plugins = Some(on);
        self
    }

    /// The listening socket (and the connection that woke the server) of a server that slept
    /// in this process, taken over instead of binding.
    pub fn inherit(&mut self, inherited: soulshale_net::Inherited) -> &mut Self {
        self.inherited = Some(inherited);
        self
    }

    /// The version shown in the startup log (default: `Soulshale <version> (Minecraft <id>)`);
    /// the server binary adds its commit.
    pub fn version(&mut self, version: impl Into<String>) -> &mut Self {
        self.version = version.into();
        self
    }

    /// Where the Vanilla data pack comes from (default: downloaded once into `cache/`).
    pub fn vanilla_pack(&mut self, pack: VanillaPack) -> &mut Self {
        self.vanilla_pack = pack;
        self
    }

    /// The listening socket and players a previous server process handed over
    /// ([`soulshale_net::handover::Package::inherited`]).
    pub fn adopt(&mut self, package: soulshale_net::handover::Package) -> &mut Self {
        self.handed = Some(package);
        self
    }

    /// Whether the network listens (default `true`). Without it the server only takes
    /// virtual connections ([`Server::open_virtual`]); for tests.
    pub fn network(&mut self, on: bool) -> &mut Self {
        self.network = on;
        self
    }

    /// Fills the `scheduler` slot with an embedded implementation.
    pub fn scheduler(&mut self, scheduler: Box<dyn Scheduler>) -> Result<&mut Self, SlotError> {
        self.scheduler.fill(scheduler, Origin::Embedded)?;
        Ok(self)
    }

    /// Fills the `entity-tracker` slot with an embedded implementation.
    pub fn entity_tracker(
        &mut self,
        provider: Box<dyn EntityTrackerProvider>,
    ) -> Result<&mut Self, SlotError> {
        self.entity_tracker.fill(provider, Origin::Embedded)?;
        Ok(self)
    }

    /// Fills the `chunk-storage` slot with an embedded implementation.
    pub fn chunk_storage(
        &mut self,
        provider: Box<dyn ChunkStoreProvider>,
    ) -> Result<&mut Self, SlotError> {
        self.chunk_storage.fill(provider, Origin::Embedded)?;
        Ok(self)
    }

    /// Fills the `chunk-generator` slot with an embedded implementation.
    pub fn chunk_generator(
        &mut self,
        provider: Box<dyn ChunkGeneratorProvider>,
    ) -> Result<&mut Self, SlotError> {
        self.chunk_generator.fill(provider, Origin::Embedded)?;
        Ok(self)
    }

    /// Fills the `light-engine` slot with an embedded implementation.
    pub fn light_engine(
        &mut self,
        provider: Box<dyn LightEngineProvider>,
    ) -> Result<&mut Self, SlotError> {
        self.light_engine.fill(provider, Origin::Embedded)?;
        Ok(self)
    }

    /// Loads the configuration, starts the threads and creates the worlds.
    pub fn start(self) -> Result<Server, StartError> {
        crash::install_hook();
        let started = Instant::now();
        let mut phases = crate::startup::StartupPhases::new();
        crate::startup::log_starting(&self.version);
        let dir = self.dir;
        fs::create_dir_all(&dir).map_err(|e| StartError::io(&dir, e))?;
        log::info!("Loading properties");
        let mut config = Config::load(&dir)?;
        if let Some(on) = self.plugins {
            config.server.plugins.enabled = on;
        }
        log::info!("Using profile {}", config.profile);
        let (budget, hardware) = crate::hardware::Hardware::setup(&dir, &mut config, self.network);
        if config.profile != Profile::Vanilla {
            log::info!(
                "Profile \"{}\": {}. Set profile = \"vanilla\" for the most exact Vanilla \
                 behaviour.",
                config.profile,
                config.profile.summary()
            );
        }
        if let VanillaOr::Value(distance) = config
            .world_rules("minecraft:overworld")
            .distances
            .simulation_distance
        {
            log::info!(
                "Simulation distance {distance} (performance.distances.simulation-distance); \
                 set it to \"vanilla\" to use simulation-distance={} of server.properties",
                config.properties.simulation_distance
            );
        }
        if !crate::eula::check(&dir).map_err(|e| StartError::io(&dir, e))? {
            return Err(StartError::Eula(crate::eula::file(&dir)));
        }
        phases.lap("config");

        // Plugins load first: they register commands, events and slot providers. The Vanilla
        // data pack (downloaded and unpacked on the first start) is prepared meanwhile, once
        // the Open Bukkit Layer and its Java runtime are installed.
        let (plugins, packet_tap, vanilla) =
            crate::plugins::load(&dir, &config, &self.vanilla_pack, || {
                crate::net::VanillaRoot::start(&self.vanilla_pack, &dir)
            });
        phases.lap("plugins");
        let parallel = config.server.tick.parallel_dimensions;
        // One worker per core at a lower OS priority: the tick threads take a core whenever they
        // need one, generation gets every core they leave.
        if let Some(release) = self.memory_release {
            budget.set_memory_release(release);
        }
        budget.set_thread_memory_release(self.thread_memory_release.unwrap_or(|| {}));
        if let Some(reserve) = self.memory_reserve {
            budget.set_memory_reserve(reserve);
        }
        log::info!("Hardware budget: {}", budget.describe());
        let workers = match config.server.threads.compute {
            0 => budget.default_workers(),
            n => usize::from(n),
        };
        let (scheduler, origin) = match self.scheduler.take() {
            Some(filled) => filled,
            None => {
                // Tick helpers for the parallel tick phases: one per core besides the tick
                // thread, at the tick threads' priority (the workers run below it).
                let phase_threads = match config.server.threads.tick_phases {
                    0 => budget.limits().default_workers(),
                    n => usize::from(n),
                };
                let pool = ComputePool::with_budget(
                    workers,
                    phase_threads.saturating_sub(1),
                    Arc::clone(&budget),
                )
                .map_err(|e| StartError::io(&dir, e))?;
                (Box::new(pool) as Box<dyn Scheduler>, Origin::BuiltIn)
            }
        };
        log::info!(
            "Slot scheduler: {origin} ({} compute workers)",
            scheduler.workers()
        );
        let compute = Compute::new(Arc::from(scheduler))
            .with_phase_threads(usize::from(config.server.threads.tick_phases));
        phases.lap("pools");
        let (tracker_provider, origin) = self
            .entity_tracker
            .take()
            .unwrap_or_else(|| (Box::new(ChunkTrackerProvider), Origin::BuiltIn));
        log::info!("Slot entity-tracker: {origin}");

        let level_name = config.properties.level_name.clone();
        let level_dir = dir.join(&level_name);
        let session_lock = backup::lock_and_restore(&dir, &level_dir, &config)?;
        let layout = crate::world_format::layout(&config);
        let writer = FileWriter::start().map_err(|e| StartError::io(&level_dir, e))?;
        let player_store = PlayerDataStore::new(&level_dir).with_writer(writer.clone());
        phases.lap("lock");
        // Mojang's profile key signers are fetched while the data packs load.
        let services_keys = (config.properties.online_mode && self.network).then(|| {
            std::thread::spawn(|| {
                soulshale_net::services::fetch_profile_keys(Duration::from_secs(10))
            })
        });
        let prepared = crate::net::prepare(
            &config,
            &dir,
            &level_dir,
            (&self.vanilla_pack, vanilla, &plugins),
            &player_store,
            &mut phases,
        )?;
        // The dimensions come from the data packs and `world_gen_settings.dat`; the layout and
        // the format are settled for all of them before a chunk is read.
        let dimensions = prepared.world_gen.dimensions(prepared.packs.as_ref());
        let names: Vec<&str> = dimensions.names().collect();
        let moved = soulshale_storage::layout::adopt_layout(&dir, &level_name, layout, &names)
            .map_err(|e| StartError::Io(format!("world layout of \"{level_name}\": {e}")))?;
        for line in moved {
            log::warn!("storage.layout = {layout:?}: {line}");
        }
        let format_plan = crate::world_format::plan(&config, &dir, &level_name, &dimensions)?;
        let chat = chat_settings(&config, services_keys);
        phases.lap("layout");
        let level_setup = crate::level::LevelSetup {
            level_name: level_name.clone(),
            game_type: crate::players::game_mode_id(config.properties.gamemode),
            hardcore: config.properties.hardcore,
            spawn: prepared
                .worlds
                .first()
                .map_or((soulshale_base::Vec3::ZERO, 0.0), |w| w.level.spawn),
        };
        let mut world_players = prepared.worlds.into_iter();
        let packs = prepared.packs.map(Arc::new);
        let crate::packs::Selected {
            packs: data_packs,
            config: pack_config,
            opened: opened_packs,
        } = prepared.selected;
        // Block behaviour reads its tags in every world, also without the noise generator.
        if let Some(packs) = packs.as_deref() {
            soulshale_worldgen::behaviour::init(packs);
        }
        phases.lap("behaviour tags");
        let spawn_known = prepared.spawn_known;
        let seed = prepared.world_gen.seed;
        let world_gen = prepared.world_gen.clone();
        let mut behaviours = soulshale_game::block::Behaviours::vanilla();
        if config.server.redstone.implementation
            == soulshale_config::RedstoneImplementation::AlternateCurrent
        {
            soulshale_game::block::redstone::alternate_current::install(&mut behaviours);
        }
        let behaviours = Arc::new(behaviours);
        phases.lap("block behaviours");
        let spawn_table = crate::world_setup::spawn_table(packs.as_deref()).map(Arc::new);
        if let Some(t) = &spawn_table {
            soulshale_game::mob::spawn::install_table(Arc::clone(t));
        }
        phases.lap("spawn table");
        let slot = |name: &str, origin: &Origin| log::info!("Slot {name}: {origin}");
        let compression = crate::world_format::anvil_compression(&config);
        let world_format = if format_plan.convert_to.is_some() {
            let infos = dimensions
                .iter()
                .map(|(_, d, kind)| {
                    crate::world_setup::world_info(
                        packs.as_deref(),
                        layout.dimension_dir(&dir, &level_name, d),
                        d,
                        kind,
                        seed,
                    )
                })
                .collect::<Result<Vec<_>, _>>()?;
            crate::world_format::convert_on_start(
                format_plan,
                &config,
                &dir,
                &level_name,
                &infos,
                workers,
            )
        } else {
            format_plan.format
        };
        if world_format == WorldFormat::Soulshale && config.server.plugins.enabled {
            crate::plugins::region_readers::warn_own_format(&dir.join("plugins"), &level_name);
        }
        let own_level = i32::from(config.server.storage.compression_level);
        let upgrades = match world_format {
            WorldFormat::Soulshale => {
                soulshale_storage::upgrade::Upgrades::load(&dir.join(&level_name))
                    .map_err(|e| StartError::Io(format!("world \"{level_name}\": {e}")))?
            }
            WorldFormat::Anvil => soulshale_storage::upgrade::Upgrades::none(),
        };
        phases.lap("world format");
        let storage_rules = &config.server.storage;
        let io = IoPool::new(usize::from(storage_rules.io_threads))
            .map_err(|e| StartError::Io(format!("cannot start the storage IO threads: {e}")))?;
        crate::budget::hook_storage_threads(&budget, &io, &writer);
        let store_settings = StoreSettings {
            sync: config.properties.sync_chunk_writes,
            read_ahead: storage_rules.read_ahead,
            // Under a memory limit at most 1/32 of it per dimension (32 MiB at 1 GiB).
            read_cache: budget.cache_bytes(
                1.0 / 32.0,
                0,
                (storage_rules.read_cache as usize) << 20,
            ),
            max_open_files: storage_rules.max_open_files as usize,
        };
        let (storage_provider, origin) = self.chunk_storage.take().unwrap_or_else(|| {
            (
                Box::new(RegionStoreProvider {
                    format: world_format,
                    pool: io.clone(),
                    settings: store_settings,
                }),
                Origin::BuiltIn,
            )
        });
        let built_in_storage =
            matches!(origin, Origin::BuiltIn).then(|| (io.clone(), store_settings));
        let save_settings = SaveSettings {
            dimension: DimensionId(0),
            tick_budget: Duration::from_micros(u64::from(
                config.server.storage_autosave.tick_budget,
            )),
            min_chunks_per_tick: config.server.storage_autosave.min_chunks_per_tick as usize,
            commit_interval: u64::from(storage_rules.commit_interval) * 20,
            max_backlog: (storage_rules.max_pending_writes as usize) << 20,
            // Under a memory limit 1/32 of it per dimension (32 MiB at 1 GiB).
            max_unsaved_unloaded: budget.cache_bytes(
                1.0 / 32.0,
                budget.memory_plan().min_unsaved_unloaded,
                64 << 20,
            ),
        };
        slot("chunk-storage", &origin);
        let terrains = crate::world_setup::GeneratorsByDimension::default();
        let extra_gens = crate::world_setup::ExtraWorldGens::default();
        log::info!("World format: {}", world_format.name());
        // `StructureTemplateManager`: one cache for world generation, structure blocks and
        // commands, like Vanilla's.
        let templates = Arc::new(
            soulshale_worldgen::template::StructureTemplateManager::for_world(
                packs
                    .as_deref()
                    .map(|p| p.roots().to_vec())
                    .unwrap_or_default(),
                level_dir.join("generated"),
            ),
        );
        // Compact templates: 1/128 of a memory limit (8 MiB at 1 GiB), 4 to 16 MiB.
        templates.set_cache_limit(budget.cache_bytes(1.0 / 128.0, 4 << 20, 16 << 20));
        phases.lap("templates");
        let built_in_generators = {
            let packs = packs.clone();
            let world_gen = prepared.world_gen;
            let created = Arc::clone(&terrains);
            let extra = Arc::clone(&extra_gens);
            let templates = Arc::clone(&templates);
            let config = Arc::new(config.clone());
            let dense_chunks = budget.memory_plan().dense_chunks;
            // Java's own `Math` results for the rare ulp-sensitive decisions (#300): only in the
            // `vanilla` profile, with a runtime already installed; its JVM starts on first use.
            let java_math = (config.profile == Profile::Vanilla)
                .then(|| crate::plugins::java_binary(&dir.join("plugins")))
                .flatten()
                .and_then(|java| soulshale_base::jmath::JavaMath::new(&java))
                .map(|t| Arc::new(t) as Arc<dyn soulshale_base::jmath::MathOracle>);
            move || -> Box<dyn ChunkGeneratorProvider> {
                Box::new(crate::world_setup::BuiltInGenerators {
                    packs,
                    world_gen,
                    created,
                    extra: Arc::clone(&extra),
                    templates: Arc::clone(&templates),
                    config: Arc::clone(&config),
                    dense_chunks,
                    java_math: java_math.clone(),
                })
            }
        };
        let (generator_provider, origin): (Box<dyn ChunkGeneratorProvider>, Origin) =
            match self.chunk_generator.take() {
                Some((embedded, origin)) => {
                    if let Some((id, _)) = crate::plugins::chunk_generator::take_chunk_generator(
                        &plugins,
                        built_in_generators,
                    ) {
                        return Err(StartError::Slot(SlotError {
                            slot: "chunk-generator",
                            existing: origin,
                            rejected: Origin::Plugin(id),
                        }));
                    }
                    (embedded, origin)
                }
                None => match crate::plugins::chunk_generator::take_chunk_generator(
                    &plugins,
                    built_in_generators.clone(),
                ) {
                    Some((id, provider)) => (Box::new(provider), Origin::Plugin(id)),
                    None => (built_in_generators(), Origin::BuiltIn),
                },
            };
        let generator_provider = match self.wrap_generator {
            Some(GeneratorWrap(wrap)) => wrap(generator_provider),
            None => generator_provider,
        };
        // Plugin chunk populators run after the steps of whichever generator fills the slot.
        let generator_provider =
            crate::plugins::with_populators(generator_provider, plugins.chunk_populators());
        slot("chunk-generator", &origin);
        let (light_provider, origin) = self
            .light_engine
            .take()
            .unwrap_or_else(|| (Box::new(BfsLightEngineProvider), Origin::BuiltIn));
        slot("light-engine", &origin);
        phases.lap("slots");
        let executor = Arc::new(crate::world_setup::ComputeExecutor::new(
            compute.clone(),
            Arc::clone(&budget),
            false,
        ));
        let plugin_executor = Arc::new(crate::world_setup::ComputeExecutor::new(
            compute.clone(),
            Arc::clone(&budget),
            true,
        ));

        let clock = Clock::new();
        let max_players = usize::try_from(config.properties.max_players).unwrap_or(0);
        let mut commands = crate::commands::build_dispatcher(command_limits(&config), &config);
        crate::plugins::command_tree::register(
            &mut commands,
            &plugins.command_trees(),
            soulshale_game::commands::CommandId::Plugin,
        );
        phases.lap("commands");
        let game = Arc::new(crate::blocks::game_data(packs.as_deref()));
        let game_slot = crate::global::GameSlot::new(Arc::clone(&game), self.harness);
        phases.lap("game data");
        let recipes_packet = soulshale_protocol::SharedPacket::of(&game.recipes.update_packet());
        phases.lap("recipe packet");
        let level = crate::level::LevelState::load(
            &level_dir,
            packs.as_deref(),
            crate::survival::difficulty(config.properties.difficulty),
            &level_setup,
            writer.clone(),
        );
        level.set_data_configuration(&pack_config, Some(&data_packs.features));
        phases.lap("level state");
        // `MinecraftServer.randomSequences`: shared by all worlds and `/random`, restored from
        // the saved data with the game systems before the first tick.
        let random_sequences = Arc::new(std::sync::Mutex::new(
            soulshale_game::random_sequences::RandomSequences::new(seed),
        ));
        let server_icon = crate::admin::server_icon_png(&dir, &config.properties.level_name);
        let operator = crate::operator::OperatorState::load(&dir);
        // Maintenance mode from the last run: the server list shows its message at once.
        let motd = operator.maintenance_on().then(|| {
            soulshale_protocol::text::Component::text(config.server.maintenance.motd.clone())
        });
        let global = Arc::new_cyclic(|this| Global {
            clock,
            players: PlayerList::new(max_players),
            network_ids: Arc::new(NetworkIds::new()),
            chat,
            chat_types: prepared.chat_types,
            access: crate::access::Access::load(
                &dir,
                config.properties.white_list,
                config.properties.op_permission_level,
                config.properties.enforce_whitelist,
            ),
            handle: std::sync::OnceLock::new(),
            connections: std::sync::OnceLock::new(),
            voice: std::sync::OnceLock::new(),
            bedrock: std::sync::OnceLock::new(),
            commands: std::sync::RwLock::new(Arc::new(commands)),
            online_mode: config.properties.online_mode,
            dimensions: dimensions.clone(),
            level,
            seed,
            registries: prepared.registries.clone(),
            game_data: game_slot,
            recipes_packet: std::sync::RwLock::new(recipes_packet),
            spawn_protection: config.properties.spawn_protection.into(),
            allow_flight: config.properties.allow_flight,
            systems: crate::systems::GameSystems::new(
                level_dir.clone(),
                u8::try_from(config.properties.function_permission_level).unwrap_or(2),
                Arc::clone(&random_sequences),
            ),
            packs: data_packs.with_loaded(packs.clone(), self.harness),
            templates,
            tick_rate: std::sync::Mutex::new(TickRateManager::default()),
            tick_times: std::sync::Mutex::new(crate::tick_rate::TickTimes::default()),
            diagnostics: crate::diagnostics::Diagnostics::new(),
            force_game_mode: config.properties.force_gamemode,
            language: {
                let language = Arc::new(prepared.language);
                soulshale_game::player::language::install_language(Arc::clone(&language));
                language
            },
            broadcast_console_to_ops: config.properties.broadcast_console_to_ops,
            broadcast_rcon_to_ops: config.properties.broadcast_rcon_to_ops,
            plugins,
            packet_tap,
            item_stacks: Arc::default(),
            plugin_chunk_work: std::sync::atomic::AtomicBool::new(false),
            replay_guard: (!config.server.debug.replay_library.is_empty())
                .then(|| Arc::new(crate::replay_guard::Guard::default())),
            version: self.version.clone(),
            motd: std::sync::Mutex::new(motd),
            server_data: std::sync::RwLock::new(crate::admin::server_data(
                soulshale_protocol::text::Component::text(config.properties.motd.clone()),
                server_icon.clone(),
            )),
            server_icon,
            operator,
            this: this.clone(),
        });
        phases.lap("global");
        let services =
            crate::plugins::Services::new(&global, &compute, &config, &dir, &player_store);
        global.plugins.set_server(Arc::new(services));
        if let Some(packs) = packs.as_deref() {
            global.systems.set_tags(crate::packs::registry_tags(packs));
        }
        phases.lap("registry tags");
        global.systems.set_spawn(level_setup.spawn.0);
        if let Some(table) = &spawn_table {
            let _ = global.systems.mob_spawns.set(Arc::clone(table));
        }
        crate::commands::load_game_systems(&global, &opened_packs);
        phases.lap("game systems");
        crate::commands::install_map_explorer(&global);
        crate::commands::install_local_time();
        phases.lap("map explorer");
        let watch = Arc::new(WatchState::new(
            config.server.watchdog.early_warning_after.get(),
            config.server.watchdog.warning_interval,
        ));
        let heartbeat = Arc::new(Heartbeat::new("Server thread"));
        watch.register(Arc::clone(&heartbeat));
        let (sender, receiver) = mpsc::channel();
        phases.lap("watchdog state");

        // The port opens before the worlds are built and a new world searches its spawn: the
        // server list answers at once, and a client that connects meanwhile waits in the login
        // until the first tick, which runs after the spawn is ready, the plugins are enabled and
        // queued commands and `#minecraft:load` wait, all in the order of a start without it.
        let net = NetState::start(
            &config,
            &dir,
            prepared.configuration,
            (self.network, self.inherited),
            global.chat.enforce_secure,
            Arc::clone(&global.language),
            Arc::clone(&global.packet_tap),
            match config.server.threads.network {
                0 => budget.limits().default_network_threads(),
                n => usize::from(n),
            },
            budget.thread_release().is_some().then(|| {
                let budget = Arc::clone(&budget);
                soulshale_net::IdleHook(Arc::new(move || budget.release_thread_memory()))
            }),
            // One core: the writers frame and compress after the tick, not in the middle of it.
            budget.scarce().then(Arc::default),
            self.handed,
        )?;
        let _ = global.connections.set(net.network.connections());
        if budget.thread_release().is_some() {
            budget.add_idle_waker(net.network.idle_waker());
        }
        if !config.properties.online_mode {
            log::warn!("**** SERVER IS RUNNING IN OFFLINE/INSECURE MODE!");
        }
        if let Some((frontend, _)) = &net.bedrock {
            let forms = frontend.forms();
            forms.set_handler(Arc::new(crate::plugins::BedrockForms(Arc::downgrade(
                &global,
            ))));
            let _ = global.bedrock.set(forms);
        }
        let wake = sender.clone();
        net.network.set_arrival_waker(Box::new(move || {
            let _ = wake.send(ServerMsg::Arrivals);
        }));
        phases.lap("network");

        crate::startup::log_preparing(&level_name);
        let biomes = crate::world_setup::biomes(packs.as_deref());
        let factory = crate::worlds::WorldFactory {
            trees: {
                let trees =
                    crate::world_setup::tree_features(packs.as_deref(), biomes.as_deref(), seed);
                phases.lap("tree features");
                trees
            },
            packs: packs.clone(),
            biomes,
            tracker: tracker_provider,
            storage: storage_provider,
            built_in_storage,
            generator: generator_provider,
            light: light_provider,
            executor: executor as Arc<dyn soulshale_world::chunks::Executor>,
            plugin_executor: plugin_executor as Arc<dyn soulshale_world::chunks::Executor>,
            compression,
            own_level,
            save: save_settings,
            scarce: budget.scarce(),
            memory_limit: budget.limits().memory,
            memory_plan: *budget.memory_plan(),
            harness: self.harness,
            behaviours,
            terrains,
            extra_gens,
            writer: writer.clone(),
            random_sequences,
            spawn_table,
            seed,
            format: world_format,
        };
        let mut worlds = Vec::with_capacity(dimensions.len());
        let mut generators_stored = false;
        let mut plugin_overworld = false;
        for (id, dimension, kind) in dimensions.iter() {
            let players = world_players
                .next()
                .ok_or_else(|| StartError::Io("world setup missing".to_owned()))?;
            let generation = config.world_rules(dimension).generation;
            let bukkit = crate::generator_choice::bukkit_world_name(&level_name, dimension)
                .and_then(|name| crate::generator_choice::bukkit_yml(&dir, &name));
            let (generator, store) = crate::generator_choice::resolve(
                dimension,
                crate::generator_choice::stored(&global.level, &level_dir, dimension),
                crate::generator_choice::configured(&generation, None, bukkit.as_deref()),
                !spawn_known,
                generation.switch,
            )
            .map_err(StartError::Io)?;
            if store {
                global.level.set_generator(dimension, &generator);
                generators_stored = true;
            }
            if worlds.is_empty() {
                plugin_overworld = crate::generator_choice::is_plugin(&generator);
            }
            let place = crate::worlds::WorldPlace {
                dir: layout.dimension_dir(&dir, &level_name, dimension),
                seed: world_gen.seed_of(dimension),
                format: world_format,
                upgrades: Arc::clone(&upgrades),
                world_gen: &world_gen,
                name: &level_name,
                generator,
                keep_without_generator: spawn_known && !dimension.starts_with("minecraft:"),
            };
            worlds.push(factory.build(&global, &config, id, (dimension, kind), &place, players)?);
            phases.lap("build world");
        }
        // An existing world stores its choice at once; a new one with its first save, which
        // also writes its spawn (`level.dat` without a spawn makes the next start search one).
        if generators_stored && spawn_known {
            global.level.save_level_dat();
        }
        if !spawn_known {
            startup::initial_spawn(
                &mut worlds,
                &global,
                world_gen.flat_spawn_height(),
                plugin_overworld,
            );
        }
        phases.lap("initial spawn");
        startup::prepare_dimensions(&mut worlds, &global);
        phases.lap("prepare levels");
        let mut owned = if parallel {
            log::info!("Dimensions tick in parallel");
            Worlds::Parallel(Vec::with_capacity(worlds.len()))
        } else {
            log::info!("Dimensions tick sequentially");
            Worlds::Sequential(Vec::with_capacity(worlds.len()))
        };
        let routes = Arc::new(std::sync::RwLock::new(Vec::with_capacity(worlds.len())));
        for world in worlds {
            attach_world(
                &mut owned, &routes, world, &compute, &budget, &global, &sender, &watch,
            )?;
        }
        let worlds = owned;
        phases.lap("attach worlds");

        let watchdog = Watchdog::start(
            Arc::clone(&watch),
            clock,
            config.properties.max_tick_time,
            crash::emergency_save(Arc::clone(&routes), Arc::clone(&global)),
            crash::EMERGENCY_SAVE_TIME,
        )
        .map_err(|e| StartError::io(&dir, e))?;

        let mut server = Server {
            dir,
            config,
            hardware,
            compute,
            budget,
            global,
            worlds,
            routes,
            sender,
            receiver,
            global_queue: VecDeque::new(),
            tick_count: 0,
            next_tick: 0,
            empty_ticks: 0,
            memory_settle_ticks: 0,
            generators_released: true,
            sleep: idle::Sleep::new(self.sleep && self.network),
            last_join_hint: None,
            warmed_up: false,
            ticks_until_autosave: 0,
            average_tick_nanos: 0.0,
            last_tick_nanos: 0,
            tick_log: open_tick_log(),
            running: true,
            crashed: None,
            heartbeat,
            watch,
            watchdog: Some(watchdog),
            net: Some(net),
            test_bots: Vec::new(),
            replay: replay::Viewer::default(),
            plugin_reload: None,
            dupe_waiting: Vec::new(),
            joins_this_tick: 0,
            pre_logins: None,
            layout,
            player_store,
            factory,
            extra_locks: soulshale_base::hash::FxHashMap::default(),
            preparing: soulshale_base::hash::FxHashMap::default(),
            world_gen,
            next_backup: Instant::now(),
            backup: None,
            io,
            _session_lock: session_lock,
        };
        server.init_backups();
        server.ticks_until_autosave = server.autosave_interval();
        let _ = server.global.handle.set(server.handle());
        if let Some(net) = &server.net {
            crate::admin::start_rcon(&server.config, &net.network, server.handle());
            crate::admin::start_query(&server.config, &net.network, Arc::clone(&net.query));
        }
        server.open_extra_worlds();
        let global = Arc::clone(&server.global);
        global
            .plugins
            .enable_all(&mut lent::LentWorlds::new(&mut server));
        crate::voice::start(&server.config, &global);
        phases.lap("extra worlds, plugins");
        let bots = server.config.server.debug.test_bots;
        if bots > 0
            && let Some(opener) = server.virtual_opener()
        {
            log::warn!("Starting {bots} test bot(s) (debug.test-bots); not for production use");
            server.test_bots = crate::test_bot::uuids(bots);
            crate::test_bot::spawn(opener, bots);
        }
        phases.lap("finish");
        phases.log();
        crate::startup::log_done(started);
        // Loading the data packs and worlds peaks well above what stays.
        server.release_memory_soon();
        Ok(server)
    }
}
