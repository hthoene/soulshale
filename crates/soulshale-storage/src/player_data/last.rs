//! Reads after the last save of a stop: the state it left, for plugins that hand the players to
//! another server. An older state there would double or lose items, so there is none instead.

use std::io;
use std::sync::PoisonError;

use super::{JsonFile, PlayerData, PlayerDataStore, RecordId};

/// Why a closed [`PlayerDataStore`] has no last state of a player. Found in an [`io::Error`] by
/// [`NoLastState::of`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoLastState {
    /// Not everything is saved.
    NotSaved,
    /// The records are in another store than the server's files, which is closed.
    OtherStore,
}

impl std::fmt::Display for NoLastState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotSaved => {
                "the last save failed: what is on disk of the players may be an older state"
            }
            Self::OtherStore => {
                "the players are not in the server's files but in a plugin's store, which is \
                 closed after the last save: read them there"
            }
        })
    }
}

impl std::error::Error for NoLastState {}

impl NoLastState {
    fn into_error(self) -> io::Error {
        io::Error::other(self)
    }

    /// The reason in `error`, if it is one.
    pub fn of(error: &io::Error) -> Option<NoLastState> {
        error.get_ref()?.downcast_ref().copied()
    }
}

impl PlayerDataStore {
    /// [`PlayerDataStore::load`] of a closed store.
    pub(super) fn load_last(&self, saved: bool, uuid: u128) -> io::Result<Option<PlayerData>> {
        self.check_last(saved, (uuid, None))?;
        let data = self.merger.records.read_data(uuid)?;
        Ok(data.map(PlayerData::from_nbt))
    }

    /// [`PlayerDataStore::load_json`] of a closed store.
    pub(super) fn load_last_json(
        &self,
        saved: bool,
        kind: JsonFile,
        uuid: u128,
    ) -> io::Result<Option<String>> {
        self.check_last(saved, (uuid, Some(kind)))?;
        self.merger.records.read_json(kind, uuid)
    }

    /// An error unless the store has the last state of `id`.
    fn check_last(&self, saved: bool, id: RecordId) -> io::Result<()> {
        if !self.merger.records.reads_when_closed() {
            return Err(NoLastState::OtherStore.into_error());
        }
        let unsaved = || {
            let unsaved = self.merger.unsaved.lock();
            let unsaved = unsaved.unwrap_or_else(PoisonError::into_inner);
            unsaved.contains_key(&id)
        };
        if !saved || self.merger.waits(id.0) || unsaved() {
            return Err(NoLastState::NotSaved.into_error());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use soulshale_nbt::Compound;

    use super::super::{PlayerFiles, PlayerRecordStore as _};
    use super::*;

    fn level(name: &str) -> std::path::PathBuf {
        let pid = soulshale_platform::process::id();
        let dir = soulshale_platform::env::temp_dir().join(format!("soulshale-last-{name}-{pid}"));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// The running server goes on with `.dat_old`; the closed one never gives that state away.
    #[test]
    fn a_closed_store_gives_no_older_version() {
        let level = level("older");
        let files = PlayerFiles::new(&level);
        for n in [1, 2] {
            let data = Compound::new().with("XpLevel", n);
            files.write_data(7, &data).unwrap();
        }
        let store = PlayerDataStore::files(&level);
        let file = level.join(format!("players/data/{}.dat", super::super::uuid_string(7)));
        std::fs::write(file, b"broken").unwrap();
        assert!(store.load(7).unwrap().is_some());
        store.close(true);
        assert!(store.load(7).is_err());
        assert!(store.load(8).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&level);
    }
}
