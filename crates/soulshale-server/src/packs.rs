//! The asynchronous `reloadResources` of `/reload` and `/datapack`: packs are opened and loaded
//! on a worker thread, and the results swapped in at the next global pre-phase. Dynamic
//! registries keep what was loaded at start, like Vanilla. An element of a reloadable registry
//! that fails to load fails the whole reload (the previous data stays) and the start
//! ([`checked_game_data`]), like Vanilla's `RegistryDataLoader`. The packs themselves are
//! command execution's ([`DataPacks`]).

pub(crate) mod check;

use std::sync::Arc;

use soulshale_abi::data::pack_effect;
use soulshale_command_exec::pack_problems::{self, Opened, PackProblem};
use soulshale_command_exec::packs::{PackChange, Refused, Reload};
use soulshale_datapack::repository::Pack;
use soulshale_datapack::{LoadedPacks, OpenedPack};
use soulshale_gamedata::GameData;
use soulshale_gamedata::registry_errors::{self, ElementError};
use soulshale_protocol::packets::common::RegistryTags;
use soulshale_protocol::text::Component;

use crate::commands::CommandSource;
use crate::commands::functions::{self, FunctionLibrary};
use crate::global::Global;
use crate::systems::RegistryTags as TagMap;

pub(crate) use soulshale_command_exec::packs::{
    DataPacks, Selected, layers, registry_tags, select,
};

/// What a reload loaded, ready to be swapped in.
struct Reloaded {
    /// The pack directories of the structure templates.
    template_roots: Vec<std::path::PathBuf>,
    tags: Option<(Arc<TagMap>, Vec<RegistryTags>)>,
    functions: FunctionLibrary,
    /// Loot tables, predicates, item modifiers, recipes and the item and block data read
    /// from tags.
    game: Option<Arc<soulshale_gamedata::GameData>>,
    advancements: Arc<soulshale_game::advancements::Advancements>,
    advancement_roots: Vec<std::path::PathBuf>,
}

/// Loads the `opened` packs (off the tick thread): the tags of the existing registries and the
/// functions. `problems` gets what is wrong with their files. `only_checked` (the packs are not
/// used): goes on after registry errors, and logs neither them nor what is left out.
fn load(
    global: &Global,
    frame: &Arc<crate::frame::Frame>,
    opened: &Opened,
    only_checked: bool,
    problems: &mut Vec<PackProblem>,
) -> Result<Reloaded, String> {
    let data_packs = &global.systems.packs;
    problems.extend_from_slice(&opened.unopened);
    let packs = &*opened.packs;
    let (tags, game) = match data_packs.loaded() {
        Some(loaded) => {
            let reloaded = loaded.reload(packs).map_err(|e| {
                problems.push(opened.failure(pack_effect::FAILS_RELOAD, &e));
                e.to_string()
            })?;
            for warning in &reloaded.warnings {
                if !only_checked {
                    log::warn!("{warning}");
                }
                problems.push(opened.left_out(warning));
            }
            let game = crate::blocks::game_data_with(
                Some(&reloaded),
                data_packs.plugin_recipes.snapshot(),
            );
            problems.extend(game.loot.left_out().iter().map(|l| opened.left_out(l)));
            (
                Some((
                    registry_tags(&reloaded),
                    soulshale_net::network_tags(&reloaded),
                )),
                Some(Arc::new(game)),
            )
        }
        None => (None, None),
    };
    // `ReloadableServerRegistries` first: the functions parse against the new advancements,
    // then (`ReloadableServerResources`) against the new loot data.
    let advancements = Arc::new(crate::commands::load_advancements(
        packs,
        &global.systems.game.plugin_advancements(),
    ));
    let mut errors = game.as_deref().map(game_errors).unwrap_or_default();
    errors.extend_from_slice(advancements.errors());
    problems.extend(element_problems(opened, pack_effect::FAILS_RELOAD, &errors));
    if !only_checked {
        check_registries(&errors)?;
        log::info!("Loaded {} advancements", advancements.len());
    }
    let mut omissions = functions::Omissions {
        quiet: only_checked,
        ..functions::Omissions::default()
    };
    let functions = functions::load(
        &global.parts(),
        &**frame,
        packs,
        (
            game.clone(),
            tags.as_ref().map(|(tags, _)| Arc::clone(tags)),
            Some(Arc::clone(&advancements)),
        ),
        &mut omissions,
    );
    problems.extend(omissions.list.iter().map(|l| opened.left_out(l)));
    let roots = layers(packs);
    Ok(Reloaded {
        advancement_roots: roots.clone(),
        template_roots: roots,
        tags,
        functions,
        game,
        advancements,
    })
}

/// Registry loading errors with their files.
fn element_problems(opened: &Opened, effect: u32, errors: &[ElementError]) -> Vec<PackProblem> {
    errors
        .iter()
        .map(|e| opened.problem(effect, (e.registry, &e.id), None, &e.message))
        .collect()
}

/// The end of `reloadResources` on the server thread: the new tags and functions
/// (`#minecraft:load` runs next tick); players and joining clients get the tags.
fn apply(
    global: &Global,
    frame: &std::sync::Arc<crate::frame::Frame>,
    reloaded: Reloaded,
    network: Option<&soulshale_net::Network>,
) {
    if let Some((tags, network_tags)) = reloaded.tags {
        let damage = tags.get(soulshale_data::names::registry::DAMAGE_TYPE);
        global
            .world
            .level
            .damage_types
            .set_tags(|name| damage?.get(name).map(Vec::as_slice));
        global.systems.game.set_tags(tags);
        // `PlayerList.reloadResources`.
        global.roster.players.broadcast(
            &soulshale_protocol::packets::play::clientbound::UpdateTags {
                registries: network_tags.clone(),
            },
            None,
        );
        if let Some(network) = network {
            network.set_tags(
                &soulshale_protocol::packets::configuration::clientbound::UpdateTags {
                    registries: network_tags,
                },
            );
        }
    }
    global.systems.game.set_functions(reloaded.functions);
    // `StructureTemplateManager.onResourceManagerReload`.
    global.world.templates.reload(reloaded.template_roots);
    if let Some(game) = reloaded.game {
        // `PlayerList.reloadResources`: the recipes go to every player.
        let packet = soulshale_protocol::SharedPacket::of(&game.recipes.update_packet());
        global.world.set_game(game);
        *global
            .world
            .recipes_packet
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::clone(&packet);
        global.roster.players.broadcast_shared(&packet, None);
        crate::plugin_recipes::send_recipe_books(global, frame);
    }
    // `ServerAdvancementManager` reload; `PlayerAdvancements.reload` per online player.
    global
        .systems
        .game
        .set_advancements(reloaded.advancements, reloaded.advancement_roots);
    crate::progress::reload_advancements(global, frame);
    global.systems.packs.mark_applied();
}

/// `ReloadCommand.reloadPacks` (`MinecraftServer.reloadResources`): selects `ids` at once (so
/// the next commands see the selection, as after Vanilla's blocking reload), loads them on a
/// worker thread and swaps the results in at the next global pre-phase. A failure restores
/// the selection of the packs that were loaded last (so the failed packs are not disabled and the
/// next `/reload` tries them again), unless another reload followed, and is reported to `source`
/// with `commands.reload.failure`. `level.dat` gets the selection once it is loaded. After the swap
/// plugins get `RESOURCES_RELOADED`, and then as after a failure `RESOURCES_RELOAD_FINISH`, with `cause`
/// (`soulshale_abi::events::reload_cause`).
pub(crate) fn reload(
    global: &Global,
    frame: &Arc<crate::frame::Frame>,
    ids: &[String],
    source: &CommandSource,
    cause: u32,
) {
    let started = global.systems.packs.begin(ids);
    run(global, frame, started, source.clone(), cause);
}

/// [`reload`] with a plugin's change of the packs; the number of the reload.
///
/// # Errors
/// When the change is refused; nothing happens then.
pub(crate) fn reload_changed(
    frame: &Arc<crate::frame::Frame>,
    change: PackChange<'_>,
) -> Result<u64, Refused> {
    let mut source = CommandSource::new(
        Arc::<crate::frame::Frame>::clone(frame),
        crate::commands::SourceKind::Server,
        4,
        crate::world::WorldId(0),
        soulshale_base::Vec3::ZERO,
        (0.0, 0.0),
        None,
    );
    source.silent = true;
    let global = &frame.global;
    let started = global.systems.packs.begin_change(change)?;
    let number = started.0.number();
    let cause = soulshale_abi::events::reload_cause::PLUGIN;
    run(global, frame, started, source, cause);
    Ok(number)
}

/// Loads and applies a reload that was started.
fn run(
    global: &Global,
    frame: &Arc<crate::frame::Frame>,
    (reload, packs): (Reload, Vec<Pack>),
    source: CommandSource,
    cause: u32,
) {
    let Some(global) = global.arc() else {
        return;
    };
    let run = Arc::new(Run {
        global: Arc::clone(&global),
        frame: Arc::clone(frame),
        reload,
        packs,
        source,
        cause,
    });
    if global.systems.packs.is_synchronous() {
        run.load();
        return;
    }
    let work = Arc::clone(&run);
    if let Err(e) = global.systems.packs.spawn(move || work.load()) {
        let problem = PackProblem::new(pack_effect::FAILS_RELOAD, e.to_string());
        run.fail(&e, vec![problem]);
    }
}

/// A reload between its start and its end.
struct Run {
    global: Arc<Global>,
    frame: Arc<crate::frame::Frame>,
    reload: Reload,
    packs: Vec<Pack>,
    source: CommandSource,
    cause: u32,
}

impl Run {
    /// Loads the packs and has them applied; the reload fails when that panics.
    fn load(&self) {
        let work = std::panic::AssertUnwindSafe(|| self.load_packs());
        if std::panic::catch_unwind(work).is_err() {
            let reason = "loading the data packs panicked";
            let problem = PackProblem::new(pack_effect::FAILS_RELOAD, reason);
            self.fail(&reason, vec![problem]);
        }
    }

    fn load_packs(&self) {
        let data_packs = &self.global.systems.packs;
        let _serial = data_packs.serial();
        // What the reload applied before this one replaced.
        data_packs.remove_outdated(&[]);
        let opened = data_packs.open(&self.packs);
        let mut problems = self.reload.unusable.clone();
        match load(&self.global, &self.frame, &opened, false, &mut problems) {
            Ok(reloaded) => self.apply(reloaded, problems),
            Err(e) => {
                data_packs.remove_outdated(&layers(&opened.packs));
                self.fail(&e, problems);
            }
        }
    }

    /// Swaps the results in at the next global pre-phase and tells the plugins.
    fn apply(&self, reloaded: Reloaded, left_out: Vec<PackProblem>) {
        let Some(handle) = self.frame.handle.get() else {
            return;
        };
        let packs = &self.global.systems.packs;
        let roots = reloaded.template_roots.clone();
        packs.loaded_by(&self.global.world, &self.reload, roots);
        let applied = Arc::clone(&self.global);
        let (cause, number) = (self.cause, self.reload.number());
        handle.run_global(move |server| {
            let frame = Arc::clone(server.frame());
            apply(&applied, &frame, reloaded, server.network());
            server.share_game_data();
            server.release_memory_soon();
            tell(server, false, (cause, number), left_out);
        });
    }

    /// Falls back to the packs loaded last and tells the source and the plugins.
    fn fail(&self, e: &dyn std::fmt::Display, problems: Vec<PackProblem>) {
        log::warn!("Failed to execute reload: {e}");
        self.global.systems.packs.failed(&self.reload);
        self.source.send_failure(
            &self.global.parts(),
            Component::translatable("commands.reload.failure", vec![]),
        );
        if let Some(handle) = self.frame.handle.get() {
            let ended = (self.cause, self.reload.number());
            handle.run_global(move |server| tell(server, true, ended, problems));
        }
    }
}

/// Tells the plugins that the reload `(cause, number)` was applied or `failed`.
fn tell(
    server: &mut crate::server::Server,
    failed: bool,
    (cause, number): (u32, u64),
    problems: Vec<PackProblem>,
) {
    let problems = pack_problems::limited(problems);
    let records: Vec<_> = problems.iter().map(PackProblem::record).collect();
    server.fire_global(|plugins| plugins.resources_reload_ended(failed, cause, number, &records));
}

/// The registry loading errors of the reloadable registries in `game`: loot tables,
/// predicates, item modifiers, context providers, slot sources and recipes.
fn game_errors(game: &GameData) -> Vec<ElementError> {
    let mut errors = game.loot.broken().to_vec();
    errors.extend_from_slice(&game.recipes.broken);
    errors
}

/// `RegistryDataLoader.logErrors`: logs every registry loading error, grouped by registry;
/// `Err` when there is one.
fn check_registries(errors: &[ElementError]) -> Result<(), String> {
    if errors.is_empty() {
        return Ok(());
    }
    log::error!(
        "Registry loading errors:\n{}",
        registry_errors::report(errors)
    );
    Err(format!(
        "Failed to load registries due to errors: {} broken data pack files (listed above)",
        errors.len()
    ))
}

/// The game data of the packs loaded at start ([`crate::blocks::game_data`]), with the
/// advancements of `opened` read meanwhile to check them: registry loading errors stop the
/// start, like Vanilla's `Main` (`--safeMode` loads the Vanilla data pack only).
pub(crate) fn checked_game_data(
    packs: Option<&LoadedPacks>,
    opened: &[OpenedPack],
) -> Result<GameData, crate::server::StartError> {
    let (game, advancement_errors) = std::thread::scope(|scope| {
        let advancements = scope.spawn(|| {
            crate::commands::load_advancements(opened, &std::collections::BTreeMap::new())
                .errors()
                .to_vec()
        });
        let game = crate::blocks::game_data(packs);
        let errors = advancements
            .join()
            .unwrap_or_else(|e| std::panic::resume_unwind(e));
        (game, errors)
    });
    let mut errors = if packs.is_some() {
        game_errors(&game)
    } else {
        Vec::new()
    };
    errors.extend(advancement_errors);
    check_registries(&errors).map_err(|e| {
        crate::server::StartError::Io(format!(
            "{e}. Failed to load datapacks, can't proceed with server load. You can either fix \
             your datapacks or reset to vanilla with --safeMode"
        ))
    })?;
    Ok(game)
}
