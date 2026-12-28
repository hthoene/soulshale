//! The server's data packs (`MinecraftServer.packRepository`): which packs are selected at
//! start (`configurePackRepository`), the repository and what a reload needs to load and swap
//! them in. The reload itself (`reloadResources`) is the server's.

use soulshale_abi::data::pack_effect;
use soulshale_plugin_host::lockcheck::{CheckedMutex, CheckedMutexGuard};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, mpsc};

use soulshale_datapack::repository::{self, DataPackConfig, Pack, PackRepository};
use soulshale_datapack::{LoadedPacks, OpenedPack};
use soulshale_storage::level_dat::LevelData;

use crate::pack_problems::{Opened, PackProblem};
use crate::systems::RegistryTags as TagMap;
use soulshale_server_state::parts::WorldState;

fn lock<T>(m: &CheckedMutex<T>) -> CheckedMutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The most reloads that have not ended when a plugin starts another one: each waits on a thread of
/// its own. Commands may start more, as in Vanilla.
const MAX_RELOADS: usize = 4;

/// The pack repository and what reloads need.
#[derive(Debug)]
pub struct DataPacks {
    repository: CheckedMutex<PackRepository>,
    /// `WorldData.enabledFeatures`: fixed when the server starts.
    pub features: Vec<String>,
    /// Where zip packs are extracted.
    cache: PathBuf,
    /// What was loaded at start; reloads keep its registries. `None` without the Vanilla pack.
    loaded: Option<Arc<LoadedPacks>>,
    /// Held while a reload or a rebuild of the plugin recipes loads.
    reloading: CheckedMutex<()>,
    /// Disconnected when the last reload that was started has ended ([`DataPacks::spawn`]).
    last_reload: CheckedMutex<Option<mpsc::Receiver<()>>>,
    reloads: CheckedMutex<Reloads>,
    /// Counts the reloads applied: the loaded packs changed (session recordings start anew).
    applied: AtomicU64,
    /// Reloads load on the calling thread (the parity harness, whose ticks must not depend on
    /// how fast a worker loads); they are still applied at the next global pre-phase.
    synchronous: bool,
    /// Whether a check of data packs runs ([`DataPacks::start_check`]).
    checking: Arc<AtomicBool>,
    /// The recipes plugins added (`soulshale.recipes`), loaded with the packs' recipes.
    pub plugin_recipes: crate::plugin_recipes::PluginRecipes,
}

/// A selection of packs and `level.dat`'s `DataPacks` for it.
#[derive(Clone, Debug)]
struct Selection {
    ids: Vec<String>,
    config: DataPackConfig,
}

/// How far the reloads are.
#[derive(Debug)]
struct Reloads {
    /// The number of the last reload that was started, so a failed one restores the selection
    /// only if no other followed.
    generation: u64,
    /// The selection that was loaded last, at the start or by a reload: what a failed reload
    /// falls back to.
    loaded: Selection,
    /// Shared with each [`Reload`] that has not ended.
    running: Arc<()>,
    /// The selection in the repository: that of the last reload that was started, or of the one
    /// a failed reload fell back to. `level.dat` gets it once it is loaded.
    current: Selection,
    /// The pack folders in use, then those of each reload that is loaded but not applied yet.
    roots: VecDeque<Vec<PathBuf>>,
}

/// A started reload ([`DataPacks::begin`]).
#[derive(Clone, Debug)]
pub struct Reload {
    generation: u64,
    selection: Selection,
    /// What the folder has that cannot be used.
    pub unusable: Vec<PackProblem>,
    _running: Arc<()>,
}

impl Reload {
    /// Its number, which no other reload of this run has.
    pub fn number(&self) -> u64 {
        self.generation
    }
}

/// A plugin's change of the selected packs. All take the new packs too, as `/reload` does.
#[derive(Clone, Copy, Debug)]
pub enum PackChange<'a> {
    /// The selected packs.
    Reload,
    /// And this one, at a place or where it goes by default.
    Enable(&'a str, Option<PackPlace<'a>>),
    /// Without this one.
    Disable(&'a str),
}

/// A place in the load order (`/datapack enable <name> before|after <existing>`).
#[derive(Clone, Copy, Debug)]
pub enum PackPlace<'a> {
    /// Right before this pack.
    Before(&'a str),
    /// Right after this pack.
    After(&'a str),
}

/// Why a [`PackChange`] is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No such pack.
    Unknown,
    /// It is there but cannot be used, with the reason.
    Unusable(String),
    /// It needs these features, which the world lacks.
    Features(String),
    /// Feature packs cannot be disabled.
    FeaturePack,
    /// The pack that names its place is not selected.
    Beside(String),
    /// Its place is beside itself.
    BesideItself,
    /// [`MAX_RELOADS`] reloads have not ended.
    TooMany,
}

/// `ReloadCommand.discoverNewPacks`: the selected packs of `repo` and every new one that is not
/// `disabled`.
pub fn with_new_packs(repo: &PackRepository, disabled: &[String]) -> Vec<String> {
    let mut selected = repo.selected().to_vec();
    for pack in repo.available() {
        if !disabled.contains(&pack.id) && !selected.contains(&pack.id) {
            selected.push(pack.id.clone());
        }
    }
    selected
}

/// The packs `change` selects from `repo`, in load order; `features` are the world's.
///
/// # Errors
/// When the pack it names cannot be enabled or disabled.
pub fn choose(
    repo: &PackRepository,
    disabled: &[String],
    features: &[String],
    change: PackChange<'_>,
) -> Result<Vec<String>, Refused> {
    let find = |id: &str| {
        repo.get(id).ok_or_else(|| match repo.unusable().get(id) {
            Some(reason) => Refused::Unusable(reason.clone()),
            None => Refused::Unknown,
        })
    };
    let mut selected = with_new_packs(repo, disabled);
    match change {
        PackChange::Reload => {}
        PackChange::Enable(id, place) => {
            let pack = find(id)?;
            if !repository::features_allowed(&pack.features, features) {
                let missing = repository::missing_features(features, &pack.features);
                return Err(Refused::Features(missing));
            }
            if let Some(place) = place {
                // Also one that is selected: a new pack just was, at the default place.
                selected.retain(|s| s != id);
                selected.insert(index_of(place, id, &selected)?, id.to_owned());
            } else if !selected.iter().any(|s| s == id) {
                selected.insert(default_place(pack, &selected), id.to_owned());
            }
        }
        PackChange::Disable(id) => {
            if is_fixed(find(id)?) {
                return Err(Refused::FeaturePack);
            }
            selected.retain(|s| s != id);
        }
    }
    Ok(selected)
}

/// Where `place` of the pack `id` is in `selected`, which does not have it.
fn index_of(place: PackPlace<'_>, id: &str, selected: &[String]) -> Result<usize, Refused> {
    let (PackPlace::Before(other) | PackPlace::After(other)) = place;
    if other == id {
        return Err(Refused::BesideItself);
    }
    let index = (selected.iter().position(|s| s == other))
        .ok_or_else(|| Refused::Beside(other.to_owned()))?;
    Ok(match place {
        PackPlace::Before(_) => index,
        PackPlace::After(_) => index.saturating_add(1),
    })
}

/// Whether `pack` is a feature pack, which stays selected.
pub fn is_fixed(pack: &Pack) -> bool {
    !pack.features.is_empty() && pack.source == repository::PackSource::Feature
}

/// `Pack.Position.insert`: where a pack that is enabled goes in `selected`.
pub fn default_place(pack: &Pack, selected: &[String]) -> usize {
    match pack.position {
        repository::Position::Top => selected.len(),
        repository::Position::Bottom => 0,
    }
}

/// The packs selected at start.
#[derive(Debug)]
pub struct Selected {
    pub packs: DataPacks,
    /// `level.dat`'s new `DataPacks`.
    pub config: DataPackConfig,
    /// The selected packs, opened, in load order.
    pub opened: Vec<OpenedPack>,
}

/// Selects the packs at start (`Main.loadOrCreateConfig` and
/// `MinecraftServer.configurePackRepository`): `level.dat`'s `DataPacks` and
/// `enabled_features`, or `initial-enabled-packs`/`initial-disabled-packs` for a new world.
/// `plugin_packs` are the plugin packages that are data packs too
/// ([`soulshale_plugin_host::PluginHost::data_packs`]), `deferred` the world packs they leave
/// for the first reload ([`soulshale_plugin_host::PluginHost::deferred_packs`]). `safe_mode` (`--safeMode`) selects
/// the Vanilla pack only.
pub fn select(
    vanilla: Option<PathBuf>,
    level_dir: &Path,
    cache: &Path,
    initial: (&str, &str),
    (plugin_packs, deferred): (Vec<(String, PathBuf)>, Vec<String>),
    safe_mode: bool,
) -> Selected {
    let defaults = || -> Vec<String> {
        repository::DEFAULT_FEATURES
            .iter()
            .map(|f| (*f).to_owned())
            .collect()
    };
    let (config, features, init) = if let Some(level) = LevelData::read(level_dir).ok().flatten() {
        let config = level
            .data_packs()
            .map_or_else(DataPackConfig::vanilla, |(enabled, disabled)| {
                DataPackConfig { enabled, disabled }
            });
        let features = level.enabled_features().map_or_else(defaults, |f| {
            f.into_iter()
                .filter(|f| repository::FEATURE_FLAGS.contains(&f.as_str()))
                .collect()
        });
        (config, features, false)
    } else {
        // `Splitter.on(',').trimResults()`.
        let split = |s: &str| s.split(',').map(|p| p.trim().to_owned()).collect();
        let config = DataPackConfig {
            enabled: split(initial.0),
            disabled: split(initial.1),
        };
        (config, defaults(), true)
    };
    let mut repo = PackRepository::new(vanilla, level_dir.join("datapacks"));
    repo.set_plugin_packs(plugin_packs);
    repo.defer(deferred);
    let (config, features) = if safe_mode {
        log::warn!("Safe mode active, only vanilla datapack will be loaded");
        repository::configure_safe_mode(&mut repo, &features, init)
    } else {
        repository::configure(&mut repo, &config, &features, init)
    };
    let cache = cache.join("datapacks");
    let opened = open(&repo.packs(repo.selected()), &cache).packs;
    let selection = Selection {
        ids: repo.selected().to_vec(),
        config: config.clone(),
    };
    let reloads = Reloads {
        generation: 0,
        loaded: selection.clone(),
        running: Arc::new(()),
        current: selection,
        roots: VecDeque::from([layers(&opened)]),
    };
    Selected {
        packs: DataPacks {
            repository: CheckedMutex::new("packs.repository", repo),
            features,
            cache,
            loaded: None,
            reloading: CheckedMutex::new("packs.reloading", ()),
            last_reload: CheckedMutex::new("packs.last_reload", None),
            reloads: CheckedMutex::new("packs.reloads", reloads),
            applied: AtomicU64::new(0),
            synchronous: false,
            checking: Arc::default(),
            plugin_recipes: crate::plugin_recipes::PluginRecipes::default(),
        },
        config,
        opened,
    }
}

/// Opens `packs`; a pack that cannot be opened is left out (logged). Zip packs are extracted into
/// `cache`.
pub fn open(packs: &[Pack], cache: &Path) -> Opened {
    let mut opened = Opened::default();
    for pack in packs {
        match pack.open(cache) {
            Ok(files) => {
                opened.packs.push(files);
                opened.ids.push(pack.id.clone());
            }
            Err(e) => {
                log::error!("Failed to open data pack {}: {e}", pack.id);
                opened.unopened.push(PackProblem {
                    pack: pack.id.clone(),
                    ..PackProblem::new(pack_effect::LEFT_OUT, e.reason())
                });
            }
        }
    }
    opened
}

/// The folders of `opened`, in load order.
pub fn layers(opened: &[OpenedPack]) -> Vec<PathBuf> {
    opened.iter().flat_map(|p| p.layers.clone()).collect()
}

/// The tags of all registries of `packs` (`GameSystems::set_tags`), shared with `packs`.
pub fn registry_tags(packs: &LoadedPacks) -> Arc<TagMap> {
    packs.all_tags()
}

impl DataPacks {
    /// The packs as loaded at start; `synchronous` reloads load on the calling thread.
    #[must_use]
    pub fn with_loaded(self, loaded: Option<Arc<LoadedPacks>>, synchronous: bool) -> DataPacks {
        self.remove_outdated(&[]);
        // What a check left that the server's end cut off.
        let _ = soulshale_platform::fs::remove_dir_all(self.check_folder());
        DataPacks {
            loaded,
            synchronous,
            ..self
        }
    }

    /// Held while a reload or a rebuild of the plugin recipes loads, so they are applied in
    /// the order they loaded in.
    pub fn serial(&self) -> CheckedMutexGuard<'_, ()> {
        lock(&self.reloading)
    }

    /// Whether reloads load on the calling thread (tests).
    pub fn is_synchronous(&self) -> bool {
        self.synchronous
    }

    /// The folders of the packs that were loaded last, in load order.
    pub fn roots(&self) -> Vec<PathBuf> {
        lock(&self.reloads)
            .roots
            .back()
            .cloned()
            .unwrap_or_default()
    }

    /// How many reloads were applied since the start.
    pub fn applied(&self) -> u64 {
        self.applied.load(Ordering::Acquire)
    }

    /// The selected packs in load order: id and, for a pack of the world's `datapacks`
    /// folder, its folder or zip file.
    pub fn selected_sources(&self) -> Vec<(String, Option<PathBuf>)> {
        let repo = self.repository();
        repo.selected_packs()
            .into_iter()
            .map(|p| {
                let file = (p.source == repository::PackSource::World).then(|| p.path().to_owned());
                (p.id.clone(), file)
            })
            .collect()
    }

    /// The packs as loaded at start (`None` without the Vanilla pack).
    pub fn loaded(&self) -> Option<&Arc<LoadedPacks>> {
        self.loaded.as_ref()
    }

    /// The repository, locked for one command.
    pub fn repository(&self) -> CheckedMutexGuard<'_, PackRepository> {
        lock(&self.repository)
    }

    /// Starts a reload of the packs `ids`: selects them and returns those that are there.
    /// `level.dat` keeps the packs loaded last until these are loaded ([`DataPacks::loaded_by`]):
    /// a server that ends before starts with packs that load.
    pub fn begin(&self, ids: &[String]) -> (Reload, Vec<Pack>) {
        let mut reloads = lock(&self.reloads);
        start(&mut reloads, &mut self.repository(), ids)
    }

    /// [`DataPacks::begin`] of the packs a plugin's `change` selects, once the folder was looked
    /// at again.
    ///
    /// # Errors
    /// When the change is refused; no reload is started.
    pub fn begin_change(&self, change: PackChange<'_>) -> Result<(Reload, Vec<Pack>), Refused> {
        // Held from the choice on: the change of another thread does not get lost.
        let mut reloads = lock(&self.reloads);
        if Arc::strong_count(&reloads.running) > MAX_RELOADS {
            return Err(Refused::TooMany);
        }
        let mut repo = self.repository();
        repo.reload();
        let disabled = &reloads.current.config.disabled;
        let ids = choose(&repo, disabled, &self.features, change)?;
        Ok(start(&mut reloads, &mut repo, &ids))
    }

    /// The disabled packs of the selection in the repository.
    pub fn disabled(&self) -> Vec<String> {
        lock(&self.reloads).current.config.disabled.clone()
    }

    /// `reload` loaded the pack folders `roots` and is about to be applied: later reloads that
    /// fail fall back to it, and `level.dat` gets its `DataPacks`. Called in the order the reloads
    /// are applied in.
    pub fn loaded_by(&self, world: &WorldState, reload: &Reload, roots: Vec<PathBuf>) {
        let mut reloads = lock(&self.reloads);
        reloads.loaded = reload.selection.clone();
        reloads.roots.push_back(roots);
        world
            .level
            .set_data_configuration(&reloads.loaded.config, None);
    }

    /// `reload` failed: sets the selection to the one loaded last, unless another reload
    /// followed.
    pub fn failed(&self, reload: &Reload) {
        let mut reloads = lock(&self.reloads);
        if reloads.generation != reload.generation {
            return;
        }
        self.repository().set_selected(&reloads.loaded.ids);
        reloads.current = reloads.loaded.clone();
    }

    /// Where the zip packs of a check are extracted: apart from those in use, which a second
    /// version of the same file must not replace. Servers may share the cache.
    fn check_folder(&self) -> PathBuf {
        use std::hash::{DefaultHasher, Hash as _, Hasher as _};
        let mut hasher = DefaultHasher::new();
        self.repository().folder().hash(&mut hasher);
        let name = format!("datapacks-check-{:016x}", hasher.finish());
        self.cache.with_file_name(name)
    }

    /// Starts a check of data packs; `None` while another one runs.
    pub fn start_check(&self) -> Option<PackCheck> {
        if self.checking.swap(true, Ordering::AcqRel) {
            return None;
        }
        Some(PackCheck {
            checking: Arc::clone(&self.checking),
            folder: self.check_folder(),
        })
    }

    /// Removes the older extractions of the zip packs in use and of those with a folder in
    /// `opened`; what is in use or about to be applied stays. Only while nothing loads
    /// ([`DataPacks::serial`]).
    pub fn remove_outdated(&self, opened: &[PathBuf]) {
        let keep: Vec<PathBuf> = lock(&self.reloads)
            .roots
            .iter()
            .flatten()
            .cloned()
            .collect();
        repository::remove_outdated(&self.cache, opened, &keep);
    }

    /// Runs `work` of a reload on a thread of its own once the reload started before it has
    /// ended: they load and are applied in the order they were started in.
    ///
    /// # Errors
    /// When the thread cannot be started.
    pub fn spawn(&self, work: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
        let (running, ended) = mpsc::channel();
        let previous = lock(&self.last_reload).replace(ended);
        soulshale_platform::thread::named("Reload".to_owned()).spawn(move || {
            // Dropped at the end, also by a panic.
            let _running: mpsc::Sender<()> = running;
            if let Some(previous) = previous {
                let _ = previous.recv();
            }
            work();
        })?;
        Ok(())
    }

    /// Opens `packs` with this repository's zip cache.
    pub fn open(&self, packs: &[Pack]) -> Opened {
        open(packs, &self.cache)
    }

    /// Counts a reload as applied: its pack folders are the ones in use.
    pub fn mark_applied(&self) {
        lock(&self.reloads).roots.pop_front();
        self.applied.fetch_add(1, Ordering::AcqRel);
    }
}

/// Selects `ids` in `repo` for a new reload.
fn start(reloads: &mut Reloads, repo: &mut PackRepository, ids: &[String]) -> (Reload, Vec<Pack>) {
    reloads.generation = reloads.generation.wrapping_add(1);
    repo.set_selected(ids);
    reloads.current = Selection {
        ids: repo.selected().to_vec(),
        config: repo.config(true),
    };
    let unusable = repo.unusable().iter();
    let reload = Reload {
        generation: reloads.generation,
        selection: reloads.current.clone(),
        unusable: unusable
            .map(|(id, reason)| PackProblem::of_pack(pack_effect::LEFT_OUT, id, reason))
            .collect(),
        _running: Arc::clone(&reloads.running),
    };
    (reload, repo.packs(repo.selected()))
}

/// A running check of data packs ([`DataPacks::start_check`]).
#[derive(Debug)]
pub struct PackCheck {
    checking: Arc<AtomicBool>,
    folder: PathBuf,
}

impl PackCheck {
    /// Opens `packs` with a zip cache of its own, which goes with the check.
    pub fn open(&self, packs: &[Pack]) -> Opened {
        open(packs, &self.folder)
    }
}

impl Drop for PackCheck {
    fn drop(&mut self) {
        let _ = soulshale_platform::fs::remove_dir_all(&self.folder);
        self.checking.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_goes_to_its_place() {
        let name = format!("soulshale-pack-place-{}", soulshale_platform::process::id());
        let folder = soulshale_platform::env::temp_dir().join(name);
        let format = soulshale_data::version::DATA_PACK_VERSION.0;
        for pack in ["a", "b", "c", "off"] {
            let dir = folder.join(pack);
            soulshale_platform::fs::create_dir_all(dir.join("data")).unwrap();
            let meta = format!(
                r#"{{"pack": {{"description": "", "min_format": {format}, "max_format": {format}}}}}"#
            );
            soulshale_platform::fs::write(dir.join("pack.mcmeta"), meta).unwrap();
        }
        let mut repo = PackRepository::new(None, folder.clone());
        repo.reload();
        repo.set_selected(&["file/a".to_owned(), "file/b".to_owned()]);
        let _ = soulshale_platform::fs::remove_dir_all(&folder);
        let off = ["file/off".to_owned()];
        let enable = |id, place| {
            let change = PackChange::Enable(id, place);
            choose(&repo, &off, &[], change).map(|ids| ids.join(" ").replace("file/", ""))
        };
        let ok = |order: &str| Ok(order.to_owned());
        assert_eq!(enable("file/off", None), ok("a b c off"));
        let before = |id| Some(PackPlace::Before(id));
        let after = |id| Some(PackPlace::After(id));
        assert_eq!(enable("file/off", before("file/a")), ok("off a b c"));
        assert_eq!(enable("file/off", after("file/a")), ok("a off b c"));
        // `c` is new, so it is selected either way; `a` moves.
        assert_eq!(enable("file/c", before("file/b")), ok("a c b"));
        assert_eq!(enable("file/a", after("file/b")), ok("b a c"));

        let refused = Err(Refused::Beside("file/off".to_owned()));
        assert_eq!(enable("file/a", before("file/off")), refused);
        assert_eq!(enable("file/a", after("file/off")), refused);
        let unknown = Err(Refused::Beside("file/no".to_owned()));
        assert_eq!(enable("file/a", after("file/no")), unknown);
        assert_eq!(
            enable("file/a", after("file/a")),
            Err(Refused::BesideItself)
        );
    }
}
