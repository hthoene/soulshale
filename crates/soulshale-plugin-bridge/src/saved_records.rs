//! The saved records of players for plugins: the data, the statistics and the advancements, read
//! and, for offline players, changed.

use soulshale_abi::slots::player_record;
use soulshale_abi::status;
use soulshale_plugin_host::api::{Error, Result};
use soulshale_storage::player_data::{JsonFile, NoLastState, WholeRecord, check_json};

use super::Services;
use crate::player_list::Uuid;

/// `players.saved_data`.
pub(super) fn saved_data(services: &Services, player: u128) -> Result<Vec<u8>> {
    let root = services
        .player_store
        .load_nbt(player)
        .map_err(|e| unreadable(services, player, &e, "cannot read the player's data"))?
        .ok_or_else(|| Error::not_found("the player has no saved data"))?;
    let mut out = Vec::new();
    soulshale_nbt::write::write_named("", &root, &mut out)
        .map_err(|_| Error::code(status::ERROR))?;
    Ok(out)
}

/// The error of a read that failed. After the last save of a stop the plugin gets the reason.
fn unreadable(services: &Services, player: u128, e: &std::io::Error, what: &'static str) -> Error {
    match NoLastState::of(e) {
        Some(why @ NoLastState::NotSaved) => Error::new(status::ERROR, why.to_string()),
        Some(why @ NoLastState::OtherStore) => Error::new(status::UNSUPPORTED, why.to_string()),
        None => {
            services.player_store.log_unreadable(player, e);
            Error::new(status::ERROR, what)
        }
    }
}

/// `players.save_data`.
pub(super) fn save_data(services: &Services, player: u128, mut nbt: &[u8]) -> Result<()> {
    let root = soulshale_nbt::read::read_named(&mut nbt, &mut soulshale_nbt::read::Budget::file())
        .map(super::items::own_commands)
        .map_err(|_| Error::invalid("the data is no NBT compound"))?;
    let global = services.live()?;
    if services.player_store.merge_offline(player, root, || {
        global.parts().roster.players.is_taken(Uuid(player))
    }) {
        Ok(())
    } else {
        Err(not_offline())
    }
}

/// `players.saved_record`.
pub(super) fn saved_record(services: &Services, player: u128, record: u32) -> Result<Vec<u8>> {
    let Some(kind) = json_record(record)? else {
        return saved_data(services, player);
    };
    services
        .player_store
        .load_json(kind, player)
        .map_err(|e| unreadable(services, player, &e, "cannot read the player's record"))?
        .map(String::into_bytes)
        .ok_or_else(|| Error::not_found("the player has no such record"))
}

/// `players.replace_record`.
pub(super) fn replace_record(
    services: &Services,
    player: u128,
    record: u32,
    mut data: &[u8],
) -> Result<()> {
    let kind = json_record(record)?;
    let global = services.live()?;
    let online = || global.parts().roster.players.is_taken(Uuid(player));
    let store = &services.player_store;
    let replaced = if let Some(kind) = kind {
        let text =
            std::str::from_utf8(data).map_err(|_| Error::invalid("the record is not UTF-8"))?;
        check_json(kind, text).map_err(Error::invalid)?;
        store.replace_json_offline(kind, player, text.to_owned(), online)
    } else {
        let root =
            soulshale_nbt::read::read_named(&mut data, &mut soulshale_nbt::read::Budget::file())
                .map_err(|_| Error::invalid("the data is no NBT compound"))?;
        // Marked once it has the current format, whose names the marks go by.
        let whole = WholeRecord::new(root).map_err(Error::invalid)?;
        store.replace_offline(player, whole.map(super::items::own_commands), online)
    };
    if replaced { Ok(()) } else { Err(not_offline()) }
}

/// The JSON record that the `player_record` constant `record` names; `None` for the data.
fn json_record(record: u32) -> Result<Option<JsonFile>> {
    match record {
        player_record::DATA => Ok(None),
        player_record::STATS => Ok(Some(JsonFile::Stats)),
        player_record::ADVANCEMENTS => Ok(Some(JsonFile::Advancements)),
        _ => Err(Error::invalid("unknown record")),
    }
}

/// The refusal of a change of an offline player's records.
fn not_offline() -> Error {
    Error::new(
        status::WRONG_PHASE,
        "the player is online or joining, or the server has saved for the last time",
    )
}
