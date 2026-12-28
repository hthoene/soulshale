//! `soulshale.data`'s `check_packs`: what a reload and the next start would make of a change of
//! the data packs. It loads them as those do, on a thread of its own, and drops the result.
//!
//! It must leave the running server alone. The repository is a copy, and zip packs are extracted
//! into a folder that goes with the check ([`PackCheck`]). The settings of the world are only read
//! ([`WorldGen::load`]), the generators share nothing with those of the server and keep no file of
//! their searches ([`BuiltInGenerators::check`]). A reload does not wait for it.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use soulshale_abi::data::pack_effect;
use soulshale_abi::status;
use soulshale_command_exec::pack_problems::{Opened, PackProblem, limited, merge};
use soulshale_command_exec::packs::{PackChange, PackCheck, Refused, choose};
use soulshale_data::dynamic_registries::{DIMENSION, WORLD};
use soulshale_data::names::registry;
use soulshale_datapack::repository::{Pack, PackSource};
use soulshale_datapack::{LoadedPacks, elements_dir, files, filter::PackFilter};
use soulshale_plugin_bridge::{PackProblems, PackSelection};
use soulshale_plugin_host::api::{Error, Result as ApiResult};
use soulshale_worldgen::parts::SharedParts;
use soulshale_worldgen::template::StructureTemplateManager;

use super::{Reloaded, element_problems, game_errors, load};
use crate::frame::Frame;
use crate::world_setup::{BuiltInGenerators, WorldGen, world_info};

/// What the generators of a check need of the start.
#[derive(Debug)]
pub(crate) struct CheckSettings {
    pub(crate) config: Arc<soulshale_config::Config>,
    /// [`crate::budget::MemoryPlan::dense_chunks`].
    pub(crate) dense_chunks: usize,
    /// [`crate::budget::MemoryPlan::worldgen_cache_shift`].
    pub(crate) worldgen_cache_shift: u32,
}

impl CheckSettings {
    pub(crate) fn new(
        config: &soulshale_config::Config,
        memory: &crate::budget::MemoryPlan,
    ) -> Self {
        Self {
            config: Arc::new(config.clone()),
            dense_chunks: memory.dense_chunks,
            worldgen_cache_shift: memory.worldgen_cache_shift,
        }
    }
}

/// Why a change of the packs is refused, for the plugin.
pub(crate) fn refused(why: &Refused) -> Error {
    match why {
        Refused::Unknown => Error::not_found("no such data pack"),
        Refused::Unusable(reason) => {
            Error::not_found(format!("the data pack cannot be used: {reason}"))
        }
        Refused::Features(missing) => Error::invalid(format!(
            "the data pack needs features the world does not have: {missing}"
        )),
        Refused::FeaturePack => Error::invalid("a feature pack cannot be disabled"),
        Refused::Beside(id) => Error::invalid(format!(
            "the data pack {id} is not enabled, so no other one can be put beside it"
        )),
        Refused::BesideItself => Error::invalid("a data pack cannot be put beside itself"),
        Refused::TooMany => Error::new(
            soulshale_abi::status::LIMIT,
            "4 reloads of the data packs have not ended yet",
        ),
    }
}

/// The problems of the packs `selection` selects; waits for them.
///
/// # Errors
/// As [`begin`], and when the check panicked.
pub(crate) fn check(
    frame: &Arc<Frame>,
    selection: PackSelection<'_>,
) -> ApiResult<Vec<PackProblem>> {
    let (tell, end) = std::sync::mpsc::channel();
    let reply = Box::new(move |found| tell.send(found).unwrap_or_default());
    begin(frame, selection, reply)?;
    end.recv().unwrap_or_else(|_| {
        Err(Error::new(
            status::ERROR,
            "the check ended without an answer",
        ))
    })
}

/// Finds the problems of the packs `selection` selects on a thread of its own; `reply` gets them.
///
/// # Errors
/// When the change is refused, while another check runs, or when the system starts no thread.
pub(crate) fn begin(
    frame: &Arc<Frame>,
    selection: PackSelection<'_>,
    reply: PackProblems,
) -> ApiResult<()> {
    frame.pack_check.get().ok_or_else(Error::wrong_phase)?;
    frame.handle.get().ok_or_else(Error::wrong_phase)?;
    let running = (frame.global.systems.packs)
        .start_check()
        .ok_or_else(|| Error::new(status::LIMIT, "another check of data packs is running"))?;
    let (packs, unusable) = select(frame, selection)?;
    let frame = Arc::clone(frame);
    // The caller's stack may be small, and a panic must not reach it.
    let work = move || {
        let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let settings = frame.pack_check.get()?;
            Some(problems(&frame, settings, &running, &packs))
        }));
        // Another one may begin when the plugin hears of it.
        drop(running);
        frame.on_server(|server| server.release_memory_soon());
        reply(match found {
            Ok(Some(mut problems)) => {
                problems.extend(unusable);
                Ok(limited(problems))
            }
            Ok(None) => Err(Error::wrong_phase()),
            Err(_) => Err(Error::new(status::ERROR, "the check panicked, see the log")),
        });
    };
    soulshale_platform::thread::named("Data pack check".to_owned())
        .spawn(work)
        .map_err(|e| Error::new(status::ERROR, format!("no thread for the check: {e}")))?;
    Ok(())
}

/// The packs `selection` selects, and those that cannot be used.
fn select(frame: &Frame, selection: PackSelection<'_>) -> ApiResult<(Vec<Pack>, Vec<PackProblem>)> {
    let data_packs = &frame.global.systems.packs;
    let disabled = data_packs.disabled();
    let mut repo = data_packs.repository().clone();
    repo.reload();
    let added;
    let change = match selection {
        PackSelection::Of(change) => change,
        PackSelection::WithFile(path, place) => {
            added = repo.add_path(path).map_err(Error::not_found)?;
            PackChange::Enable(&added, place)
        }
    };
    let chosen = choose(&repo, &disabled, &data_packs.features, change);
    let (ids, named) = match (chosen, change) {
        (Ok(ids), _) => (ids, None),
        // A reload with this one is refused.
        (Err(Refused::Unusable(_)), PackChange::Enable(id, _) | PackChange::Disable(id)) => {
            let others = choose(&repo, &disabled, &data_packs.features, PackChange::Reload);
            (others.map_err(|e| refused(&e))?, Some(id))
        }
        (Err(e), _) => return Err(refused(&e)),
    };
    let unusable = repo.unusable().iter().map(|(id, reason)| {
        let effect = if named == Some(id) {
            pack_effect::FAILS_RELOAD
        } else {
            pack_effect::LEFT_OUT
        };
        PackProblem::of_pack(effect, id, reason)
    });
    Ok((repo.packs(&ids), unusable.collect()))
}

/// Loads `packs` as a reload does and, when it matters, as a start does.
fn problems(
    frame: &Arc<Frame>,
    settings: &CheckSettings,
    running: &PackCheck,
    packs: &[Pack],
) -> Vec<PackProblem> {
    let global = &frame.global;
    let opened = running.open(packs);
    let mut problems = Vec::new();
    let reloaded = load(global, frame, &opened, true, &mut problems);
    let Some(loaded) = global.systems.packs.loaded() else {
        fails_start_too(&mut problems, |_| true);
        return problems;
    };
    if let Ok(reloaded) = reloaded {
        problems.extend(heightmap_tags(&opened, &reloaded));
        // The game data goes before that of the start is made.
        drop(reloaded);
    }
    if !has_start_data(loaded) && !packs.iter().zip(&opened.packs).any(adds_start_data) {
        // The start reads the same registries, so it finds the same errors.
        fails_start_too(&mut problems, |_| true);
        return problems;
    }
    fails_start_too(&mut problems, |p| p.registry == registry::ADVANCEMENT);
    merge(&mut problems, start_problems(frame, settings, &opened));
    problems
}

/// Notes that the start fails too for those of `problems` that fail a reload and are `also` read
/// the same way at the start.
fn fails_start_too(problems: &mut [PackProblem], also: impl Fn(&PackProblem) -> bool) {
    for problem in problems {
        if problem.effect & pack_effect::FAILS_RELOAD != 0 && also(problem) {
            problem.effect |= pack_effect::FAILS_START;
        }
    }
}

/// The heightmap tags the start needs ([`crate::world_setup::install_facts`]) and `reloaded` lacks.
fn heightmap_tags(opened: &Opened, reloaded: &Reloaded) -> Vec<PackProblem> {
    let blocks = (reloaded.tags.as_ref()).and_then(|(tags, _)| tags.get(registry::BLOCK));
    crate::world_setup::HEIGHTMAP_TAGS
        .iter()
        .filter(|tag| blocks.is_none_or(|blocks| !blocks.contains_key(tag.name())))
        .map(|tag| {
            let id = format!("#{}", tag.name());
            let message = "the start needs this tag";
            opened.problem(
                pack_effect::FAILS_START,
                (registry::BLOCK, &id),
                None,
                message,
            )
        })
        .collect()
}

/// Whether the registries the server read at its start have entries that are not Vanilla's.
fn has_start_data(loaded: &LoadedPacks) -> bool {
    let mut entries = loaded
        .registries()
        .iter()
        .flat_map(soulshale_datapack::DynamicRegistry::entries);
    entries.any(|e| !e.known)
}

/// Whether a pack has files, or hides some of lower packs, that only a start reads.
fn adds_start_data((pack, opened): (&Pack, &soulshale_datapack::OpenedPack)) -> bool {
    if !matches!(pack.source, PackSource::World | PackSource::Plugin) {
        return false;
    }
    opened.layers.iter().any(|layer| {
        let namespaces = files::read_dir(&layer.join("data")).into_iter().flatten();
        PackFilter::of(layer).is_some()
            || namespaces.filter_map(Result::ok).any(|namespace| {
                let mut dirs = WORLD
                    .iter()
                    .chain(DIMENSION.iter())
                    .map(|r| elements_dir(r));
                dirs.any(|dir| files::is_dir(&namespace.path().join(dir)))
            })
    })
}

/// What a start finds in the packs: broken registry entries, errors of the game data that is made
/// of them, and the first error of each dimension: that of the entry the mistake is in, once for all
/// dimensions that use it, else that of the dimension.
fn start_problems(
    frame: &Arc<Frame>,
    settings: &CheckSettings,
    opened: &Opened,
) -> Vec<PackProblem> {
    const FAILS: u32 = pack_effect::FAILS_START;
    let (packs, broken) = match soulshale_datapack::load_with_broken(&opened.packs) {
        Ok(loaded) => loaded,
        Err(e) => return vec![opened.failure(FAILS, &e)],
    };
    let mut problems: Vec<PackProblem> = broken
        .iter()
        .map(|b| {
            let (file, reason) = (b.error.path(), b.error.reason());
            opened.problem(FAILS, (b.registry, &b.id), file, &reason)
        })
        .collect();
    problems.extend(packs.warnings.iter().map(|w| opened.left_out(w)));
    {
        let game = crate::blocks::game_data(Some(&packs));
        problems.extend(element_problems(opened, FAILS, &game_errors(&game)));
    }
    let server_dir = frame.operator.dir();
    let level_dir = &frame.global.systems.game.level_dir;
    dimensions(
        settings,
        (server_dir, level_dir),
        packs,
        |(registry, id), error| {
            let known =
                |p: &PackProblem| p.effect & FAILS != 0 && p.registry == registry && p.id == id;
            if problems.iter().any(known) {
                return;
            }
            // The machine's paths are nobody's business.
            let message = if server_dir.is_absolute() {
                error.replace(&format!("{}/", server_dir.display()), "")
            } else {
                error.to_owned()
            };
            problems.push(opened.problem(FAILS, (registry, id), None, &message));
        },
    );
    problems
}

/// Makes the generator of each dimension the start opens, one after the other; `failed` gets the
/// first error of each with the registry and id of the entry it is in: the dimension itself (without
/// an id: the settings of all) or what it uses.
fn dimensions(
    settings: &CheckSettings,
    (server_dir, level_dir): (&Path, &Path),
    mut packs: LoadedPacks,
    mut failed: impl FnMut((&str, &str), &str),
) {
    let all = (registry::DIMENSION, "");
    let world_gen = match WorldGen::load(level_dir) {
        Ok(saved) => saved.unwrap_or_else(WorldGen::empty),
        Err(e) => return failed(all, &e.to_string()),
    };
    let mut world_gen = world_gen.bake(Some(&packs));
    let mut broken = false;
    for (dimension, error) in world_gen.broken_types() {
        broken = true;
        failed((registry::DIMENSION, dimension), &error);
    }
    if broken {
        return;
    }
    let stored = crate::world_format::stored_dir(&settings.config, server_dir);
    if let Err(e) = world_gen.name_types(Some(&mut packs), stored) {
        return failed(all, &e.to_string());
    }
    let closed = soulshale_config::closed_dimensions(server_dir);
    let packs = Arc::new(packs);
    let generated = level_dir.join("generated");
    let templates = StructureTemplateManager::for_world(packs.roots().to_vec(), generated);
    let generators = BuiltInGenerators {
        packs: Some(Arc::clone(&packs)),
        world_gen,
        created: Arc::default(),
        extra: Arc::new(Mutex::new(HashMap::default())),
        parts: Arc::new(SharedParts::new(Arc::new(templates))),
        config: Arc::clone(&settings.config),
        dense_chunks: settings.dense_chunks,
        worldgen_cache_shift: settings.worldgen_cache_shift,
        java_math: None,
    };
    for (dimension, kind) in generators.world_gen.stems() {
        if closed.iter().any(|(closed, _)| *closed == dimension) {
            continue;
        }
        let dir = soulshale_storage::dimension_dir(level_dir, dimension);
        let world = match world_info(Some(&packs), dir, dimension, kind, 0) {
            Ok(world) => world,
            Err(e) => {
                let e = e.to_string();
                let types = packs.registry(registry::DIMENSION_TYPE);
                if types.is_some_and(|types| types.get(kind).is_some()) {
                    // Only the type itself can be wrong then.
                    let e = e.trim_start_matches(&format!("{dimension}: "));
                    failed((registry::DIMENSION_TYPE, kind), e);
                } else {
                    failed((registry::DIMENSION, dimension), &e);
                }
                continue;
            }
        };
        if let Err(e) = generators.check(&world) {
            match e.entry() {
                Some(e) => failed((e.registry, &e.id), &e.message),
                None => failed((registry::DIMENSION, dimension), &e.to_string()),
            }
        }
    }
}
