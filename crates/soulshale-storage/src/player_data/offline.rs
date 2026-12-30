//! Changes of the records of offline players, asked for by plugins: single keys of the data or
//! whole records. They wait behind the server's own writes of the player, and none is accepted
//! while the server has or reads the player's live state.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use soulshale_nbt::{Compound, List, Tag};

use super::waiting::Covers;
use super::{JsonFile, MENU_RETURN, PlayerData, PlayerDataStore, number};

impl PlayerDataStore {
    /// Runs `write`, a change of the records of an offline player. Refused (`false`) while the
    /// player joins or `online()` says it is online: then its live state is the truth, and it is
    /// saved over the change. Also from the last save of a stop on.
    fn change_offline(
        &self,
        uuid: u128,
        online: impl FnOnce() -> bool,
        write: impl FnOnce(),
    ) -> bool {
        // Held until the change is queued: a join that begins meanwhile reads it.
        let joining = self.joining.lock().unwrap_or_else(PoisonError::into_inner);
        if joining.contains(&uuid) || online() || self.ended.load(Ordering::Relaxed) {
            return false;
        }
        // A join that could not read the records was refused: there is no player that started
        // without them, whose state this would protect them from.
        self.unreadable
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&uuid);
        write();
        drop(joining);
        true
    }

    /// The last save of a stop begins: no change of an offline player is accepted any more. Those
    /// accepted before are queued.
    pub fn end_offline_changes(&self) {
        let _joining = self.joining.lock().unwrap_or_else(PoisonError::into_inner);
        self.ended.store(true, Ordering::Relaxed);
    }

    /// Changes the data of an offline player (an editor of offline inventories): the
    /// top-level keys of `root` (in the current format) replace those of the file, the
    /// others stay. Queued like [`update`](Self::update). Refused (`false`) while the player
    /// joins or `online()` says it is online, and once the server saved for the last time.
    pub fn merge_offline(
        &self,
        uuid: u128,
        mut root: Compound,
        online: impl FnOnce() -> bool,
    ) -> bool {
        // What is written is in the current format whatever the caller says.
        root.remove("DataVersion");
        remove_own_marks(&mut root);
        let covers = if root.get("Pos").is_some() && root.get("Inventory").is_some() {
            Covers::Record
        } else {
            Covers::Part
        };
        let change = move |data: &mut PlayerData| {
            let mut merged = data.to_nbt();
            for (key, tag) in root.iter() {
                merged.insert(key, tag.clone());
            }
            *data = PlayerData::from_nbt(merged);
        };
        self.change_offline(uuid, online, || {
            self.queue_data(uuid, change, covers, false);
            self.request_commit();
        })
    }

    /// Replaces the whole data of an offline player: nothing of the old record stays, but the
    /// receipt of the last menu deposit this server returned to it ([`MENU_RETURN`]). Without that
    /// the deposit would be returned a second time. Queued and refused as
    /// [`merge_offline`](Self::merge_offline).
    pub fn replace_offline(
        &self,
        uuid: u128,
        data: WholeRecord,
        online: impl FnOnce() -> bool,
    ) -> bool {
        let change = move |old: &mut PlayerData| {
            let receipt = old.other.remove(MENU_RETURN);
            *old = data.0;
            if let Some(receipt) = receipt {
                old.other.insert(MENU_RETURN, receipt);
            }
        };
        self.change_offline(uuid, online, || {
            self.queue_data(uuid, change, Covers::Record, false);
            self.request_commit();
        })
    }

    /// Replaces a JSON record of an offline player with `text`, which
    /// [`check_json`] accepted. Refused as [`merge_offline`](Self::merge_offline).
    pub fn replace_json_offline(
        &self,
        kind: JsonFile,
        uuid: u128,
        text: String,
        online: impl FnOnce() -> bool,
    ) -> bool {
        self.change_offline(uuid, online, || self.save_json(kind, uuid, text))
    }
}

/// Removes what only this server's own files may say of a player: the receipt of a menu deposit,
/// and the mark of items set aside, which would add the items of an older record.
fn remove_own_marks(root: &mut Compound) {
    root.remove(MENU_RETURN);
    root.remove(crate::set_aside::MARK);
}

/// A whole player record from elsewhere, in the current format
/// ([`PlayerDataStore::replace_offline`]).
#[derive(Clone, Debug)]
pub struct WholeRecord(PlayerData);

impl WholeRecord {
    /// Takes over `root`, upgraded as a join does it. Refused, with the reason: a record without
    /// its data version, one of a newer version or one too old to be upgraded completely, and one
    /// that is not whole.
    pub fn new(mut root: Compound) -> Result<WholeRecord, String> {
        check_version(root.get("DataVersion").and_then(Tag::as_i64))?;
        let numbers = |tag: &Tag| match tag {
            Tag::List(List(items)) => {
                items.len() == 3
                    && (items.iter()).all(|t| number(Some(t)).is_some_and(f64::is_finite))
            }
            _ => false,
        };
        if !root.get("Pos").is_some_and(numbers) {
            return Err("the record is not whole: it has no position (`Pos`)".to_owned());
        }
        if !matches!(root.get("Inventory"), Some(Tag::List(_))) {
            return Err("the record is not whole: it has no `Inventory`".to_owned());
        }
        remove_own_marks(&mut root);
        Ok(WholeRecord(PlayerData::from_nbt(root)))
    }

    /// The record with `change` made to all of it.
    #[must_use]
    pub fn map(self, change: impl FnOnce(Compound) -> Compound) -> WholeRecord {
        WholeRecord(PlayerData::from_nbt(change(self.0.to_nbt())))
    }
}

/// Whether records of the data version `version` can be taken over completely.
fn check_version(version: Option<i64>) -> Result<(), String> {
    let newest = i64::from(soulshale_data::version::DATA_VERSION);
    let oldest = i64::from(crate::datafix::pre120::OLDEST_RECORD);
    match version {
        None => Err("the record has no `DataVersion`".to_owned()),
        Some(v) if v > newest => Err(format!(
            "the record has the data version {v}, this server reads versions up to {newest}"
        )),
        Some(v) if v < oldest => Err(format!(
            "the record has the data version {v}, which is too old: items would be missing"
        )),
        Some(_) => Ok(()),
    }
}

/// Whether the next join can read `text` as the record `kind`; else why not.
pub fn check_json(kind: JsonFile, text: &str) -> Result<(), String> {
    if text.len() as u64 > crate::files::MAX_FILE {
        return Err("the record is too large".to_owned());
    }
    let root: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("the record is no valid JSON: {e}"))?;
    let root = root.as_object().ok_or("the record is no JSON object")?;
    check_version(root.get("DataVersion").and_then(serde_json::Value::as_i64))?;
    if kind == JsonFile::Stats && !root.get("stats").is_some_and(serde_json::Value::is_object) {
        return Err("the record has no object `stats`".to_owned());
    }
    Ok(())
}

#[cfg(test)]
#[path = "offline_tests.rs"]
mod tests;
