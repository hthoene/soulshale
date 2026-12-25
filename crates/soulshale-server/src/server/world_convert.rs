//! The files of an extra world before it is built: which format they are in, and with
//! `storage.convert-world` their conversion. For a world that loads while the server runs this
//! happens on a preparation thread ([`super::world_prep::Preparations`]), so the worlds tick on.
//!
//! The thread owns the world's folder lock and its reserved key until it hands them back with
//! the result, and it needs nothing from the server thread meanwhile. So the server thread may
//! wait for it, which only a plugin's `worlds.open` does.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};

use soulshale_datapack::LoadedPacks;
use soulshale_handover::Wait;
use soulshale_storage::WorldFormat;
use soulshale_storage::format::{self, Interrupted};

use super::{Server, StartError, WorldId, WorldLock, world_prep};
use crate::dimensions::Reserved;

/// An extra world that is being opened.
pub(super) struct Opening {
    pub(super) id: WorldId,
    pub(super) place: crate::worlds::WorldFolder,
    /// The generator and the spawn its creator gave.
    pub(super) generator: String,
    pub(super) spawn: Option<([f64; 3], f32)>,
    pub(super) new_world: bool,
    /// Nobody deletes its files until it is open.
    pub(super) reserved: Reserved,
    pub(super) lock: WorldLock,
}

/// The files of an extra world and what their conversion needs.
pub(super) struct WorldFiles {
    pub(super) config: soulshale_config::Config,
    /// The server folder.
    pub(super) dir: PathBuf,
    pub(super) place: crate::worlds::WorldFolder,
    /// The dimension whose folder has the chunks ([`crate::worlds::SavedWorld::files`]).
    pub(super) files: String,
    /// The world's dimension key and type.
    pub(super) key: String,
    pub(super) kind: String,
    pub(super) packs: Option<Arc<LoadedPacks>>,
    pub(super) world_gen: crate::world_setup::WorldGen,
    pub(super) threads: usize,
    /// A backup copies the worlds' folders now: no file changes its place.
    pub(super) copied: bool,
}

/// The files and the format they are in now.
type Settled = (WorldFiles, Result<WorldFormat, StartError>);

/// What a preparation thread takes; `None` once somebody did.
type Job = Arc<Mutex<Option<(Opening, WorldFiles)>>>;

/// A world whose files are settled on a preparation thread.
pub(super) struct Converting {
    job: Job,
    done: Receiver<(Opening, Settled)>,
}

impl std::fmt::Debug for Converting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Converting").finish_non_exhaustive()
    }
}

fn take(job: &Job) -> Option<(Opening, WorldFiles)> {
    job.lock().unwrap_or_else(PoisonError::into_inner).take()
}

impl WorldFiles {
    pub(super) fn dimension_dir(&self) -> PathBuf {
        self.place.dimension_dir(&self.files)
    }

    /// Finishes or undoes what a stopped conversion left, then converts the files if
    /// `storage.convert-world` asks for it; the format they are in now. A conversion that fails
    /// leaves the world as it was.
    pub(super) fn settle(&self) -> Result<WorldFormat, StartError> {
        let (config, dir) = (&self.config, self.dir.as_path());
        let relative = self.place.relative(dir);
        let dims = [self.dimension_dir()];
        if self.copied
            && format::has_old_names(&self.place.path, &dims)
                .map_err(|e| StartError::io(&self.place.path, &e))?
        {
            return Err(StartError::Io(
                "its files must be renamed once for this version, which cannot happen while a \
                 backup copies them; load it again when the backup is finished"
                    .into(),
            ));
        }
        let plan = self
            .place
            .write(|| crate::world_format::plan_in(config, dir, &relative, &dims))?;
        if plan.convert_to.is_none() {
            return Ok(plan.format);
        }
        let [chunks] = dims;
        if self.copied {
            let begun = format::finish_interrupted(
                dir,
                &self.place.path,
                std::slice::from_ref(&chunks),
                None,
            );
            let begun = begun.map_err(|e| StartError::io(&self.place.path, &e))?;
            if let Interrupted::Pending(_) = begun {
                return Err(StartError::Io(
                    "its conversion was interrupted and cannot go on while a backup runs; load \
                     it again when the backup is finished"
                        .into(),
                ));
            }
            log::info!(
                "World \"{relative}\" is not converted while a backup runs, but when it is \
                 loaded the next time"
            );
            return Ok(plan.format);
        }
        let info = crate::world_setup::world_info(
            self.packs.as_deref(),
            chunks,
            &self.key,
            &self.kind,
            self.world_gen.seed,
        )?;
        Ok(crate::world_format::convert_on_start(
            plan,
            config,
            dir,
            &relative,
            &[info],
            &self.world_gen,
            self.threads,
        ))
    }

    /// [`WorldFiles::settle`] with these files; a crash in it is an error.
    fn settled(self) -> Settled {
        let format = catch_unwind(AssertUnwindSafe(|| self.settle()));
        let crashed = |_| Err(StartError::Io("the conversion of its files crashed".into()));
        (self, format.unwrap_or_else(crashed))
    }
}

impl Converting {
    /// The world and its settled files: waits for the thread that has them, or settles them here
    /// when none took them yet.
    pub(super) fn wait(self) -> Result<(Opening, Settled), StartError> {
        if let Some((opening, files)) = take(&self.job) {
            return Ok((opening, files.settled()));
        }
        // Lends the worlds this thread has to those that wait for them meanwhile.
        soulshale_handover::owner_wait(Wait::Conversion, || match self.done.try_recv() {
            Ok(settled) => Some(Ok(settled)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(StartError::Io(
                "the thread that converts its files is gone".into(),
            ))),
        })
    }
}

impl Server {
    /// Settles the files of a world on a preparation thread, then opens it.
    pub(super) fn convert_later(&mut self, opening: Opening, mut files: WorldFiles) {
        // The other half ticks the worlds.
        files.threads = (files.threads / 2).max(1);
        let key = files.key.clone();
        let (sender, done) = mpsc::channel();
        self.preparing.insert(key.clone(), opening.id);
        let job: Job = Arc::new(Mutex::new(Some((opening, files))));
        let converting = Converting {
            job: Arc::clone(&job),
            done,
        };
        self.converting.insert(key.clone(), converting);
        let handle = self.handle();
        let preparing = key.clone();
        let run = move || {
            if let Some((opening, files)) = take(&job) {
                // Nobody takes it when the server is gone.
                let _ = sender.send((opening, files.settled()));
            }
            handle.run_global(move |server| server.converted(&key, &job));
        };
        self.prepare_later(world_prep::Preparation {
            key: preparing,
            run: Box::new(run),
        });
    }

    /// The preparation thread is done with `job`, the files of the world `key`: opens the world
    /// unless a plugin's `worlds.open` did.
    fn converted(&mut self, key: &str, job: &Job) {
        self.preparation_ended();
        // A later load of the same world has a job of its own.
        let same = |c: &Converting| Arc::ptr_eq(&c.job, job);
        if !self.converting.get(key).is_some_and(same) {
            return;
        }
        let Some(converting) = self.converting.remove(key) else {
            return;
        };
        let opened = converting
            .wait()
            .and_then(|(opening, settled)| self.open_settled(opening, settled, true));
        match opened {
            Ok(id) if self.global.world.dimensions.is_loaded(id) => self.announce_world(id),
            Ok(_) => {}
            Err(e) => {
                self.forget_preparation(key);
                self.load_failed(key, &e.to_string());
            }
        }
    }
}
