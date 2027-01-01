//! [`OfflinePlayer`]: a player the server knows, online or not (Bukkit's `OfflinePlayer`):
//! its name, play times, saved data and its places on the operator, whitelist and ban
//! lists. Everything here works from any thread; reading saved data reads files on the
//! calling thread, so do it off the game ([`scheduler::run_async`](crate::scheduler::run_async)).

use soulshale_abi::Uuid;
use soulshale_abi::players::KnownPlayer;
use soulshale_abi::server::access_list;
use soulshale_abi::slots::player_record;

use crate::ctx::Ctx;
use crate::error::{ErrorCode, Result};
use crate::player::Player;
use crate::raw;
use crate::server::{self, Ban};

mod lookup;

/// When a player played, in milliseconds since the Unix epoch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PlayTimes {
    /// The server had saved data of it before its current (offline: last) join
    /// (`hasPlayedBefore`).
    pub played_before: bool,
    /// Its first join.
    pub first_played: i64,
    /// The last save of its data before its current join (offline: the last one).
    pub last_played: i64,
    /// Its current (offline: last) join.
    pub last_login: i64,
    /// The last time it was online: now for an online player.
    pub last_seen: i64,
}

/// A player the server has data of or knows by name, online or not (Bukkit's
/// `OfflinePlayer`); cheap to keep.
#[derive(Clone, Copy, Debug)]
pub struct OfflinePlayer {
    /// Its UUID.
    pub uuid: Uuid,
    /// When the server last saw it in milliseconds since the Unix epoch: now when it is
    /// online, else its last login the user cache keeps; 0 when unknown.
    pub last_seen: i64,
}

fn not_found_none<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.code() == ErrorCode::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl OfflinePlayer {
    /// The player of a UUID (whether the server knows it or not).
    pub fn of(uuid: Uuid) -> OfflinePlayer {
        OfflinePlayer { uuid, last_seen: 0 }
    }

    fn known(k: &KnownPlayer) -> OfflinePlayer {
        let covers = k.size as usize >= std::mem::offset_of!(KnownPlayer, last_seen) + 8;
        OfflinePlayer {
            uuid: k.player,
            last_seen: if covers { k.last_seen } else { 0 },
        }
    }

    /// The players of a `KnownPlayer` list with their names.
    fn list(
        call: impl FnOnce(&mut dyn FnMut(&KnownPlayer)) -> Result<()>,
    ) -> Result<Vec<(OfflinePlayer, String)>> {
        let mut players = Vec::new();
        let names = raw::strings(|name| {
            call(&mut |k| {
                players.push(OfflinePlayer::known(k));
                // SAFETY: the host's string is valid during the push.
                name(unsafe { crate::text::str(k.name) });
            })
        })?;
        Ok(players.into_iter().zip(names).collect())
    }

    /// Every player with saved data in the default world, online ones included (Bukkit's
    /// `getOfflinePlayers`), each with its name as the server knows it (empty when unknown).
    pub fn all() -> Result<Vec<(OfflinePlayer, String)>> {
        OfflinePlayer::list(|out| raw::players::known(out))
    }

    /// A player by name as the server knows it (online players, the user cache, operators,
    /// whitelist and bans), with the name as it spells it; no request to the services.
    pub fn find(name: &str) -> Result<(OfflinePlayer, String)> {
        OfflinePlayer::list(|out| raw::players::find_known(name, out))?
            .into_iter()
            .next()
            .ok_or_else(|| crate::Error::new(ErrorCode::NotFound, "no player of that name"))
    }

    /// Its profile completed (`soulshale.players` `lookup_profile` by UUID): the session
    /// server's JSON object `{"id", "name", "properties"}`. With
    /// [`profile_flag::TEXTURES`](soulshale_abi::players::profile_flag::TEXTURES) it carries the skin.
    /// Waits for Mojang's services: call it from a background task or an own thread, or pass
    /// [`profile_flag::CACHED`](soulshale_abi::players::profile_flag::CACHED).
    pub fn profile(&self, flags: u32) -> Result<String> {
        raw::players::lookup_profile("", self.uuid, flags)
    }

    /// The profile of any name (`lookup_profile` by name), as [`OfflinePlayer::profile`]: in
    /// online mode the account service resolves a name the server does not know.
    pub fn lookup(name: &str, flags: u32) -> Result<String> {
        raw::players::lookup_profile(name, Uuid::from_u128(0), flags)
    }

    /// [`OfflinePlayer::profile`] that does not wait, from any place: `done` gets the profile on the
    /// global owner, once, unless this plugin or the server stops before. WebAssembly plugins use
    /// this one: while they wait for `profile`, the server can have to wait for them.
    ///
    /// # Errors
    /// [`ErrorCode::Limit`] while 32 lookups of the plugin have not ended, and for unknown flags.
    /// `done` does not run then; what else goes wrong it gets as its result.
    pub fn begin_profile(
        &self,
        flags: u32,
        done: impl FnOnce(&Ctx<'_>, Result<String>) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        lookup::begin("", self.uuid, flags, Box::new(done))
    }

    /// [`OfflinePlayer::lookup`] that does not wait, as [`OfflinePlayer::begin_profile`].
    ///
    /// # Errors
    /// As [`OfflinePlayer::begin_profile`], and for a name no player can have.
    pub fn begin_lookup(
        name: &str,
        flags: u32,
        done: impl FnOnce(&Ctx<'_>, Result<String>) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        lookup::begin(name, Uuid::from_u128(0), flags, Box::new(done))
    }

    /// The online player, if it is online.
    pub fn online(self) -> Result<Option<Player>> {
        Ok(raw::values(raw::players::online)?
            .into_iter()
            .any(|p| p.to_u128() == self.uuid.to_u128())
            .then(|| Player::new(self.uuid)))
    }

    /// Its name: the online player's, else the one the server's user cache, operator,
    /// whitelist or ban lists know; `None` when none does.
    pub fn name(self) -> Result<Option<String>> {
        if self.online()?.is_some()
            && let Some(name) = not_found_none(raw::players::name(self.uuid))?
        {
            return Ok(Some(name));
        }
        Ok(OfflinePlayer::all()?
            .into_iter()
            .find(|(p, n)| p.uuid.to_u128() == self.uuid.to_u128() && !n.is_empty())
            .map(|(_, n)| n))
    }

    /// When it played; `None` for a player that never played. Saved data that is there and cannot
    /// be read (damaged) is an error, never `None`.
    pub fn play_times(self) -> Result<Option<PlayTimes>> {
        Ok(
            not_found_none(raw::players::play_times(self.uuid))?.map(|t| PlayTimes {
                played_before: t.played_before != 0,
                first_played: t.first_played,
                last_played: t.last_played,
                last_login: t.last_login,
                last_seen: t.last_seen,
            }),
        )
    }

    /// Whether it ever played here (`hasPlayedBefore` of an offline player).
    pub fn has_played(self) -> Result<bool> {
        Ok(self.play_times()?.is_some())
    }

    /// Its saved data (`players/data/<uuid>.dat`) as uncompressed NBT with a named root
    /// compound, in this version's format; for an online player the last save. Its statistics and
    /// advancements are files of their own ([`OfflinePlayer::saved_statistics`],
    /// [`OfflinePlayer::saved_advancements`]). `None` for
    /// none; data that is there and cannot be read (damaged) is an error
    /// ([`ErrorCode::Other`](crate::ErrorCode::Other)), never `None`. The save may still be on its way to the file: whether it survives a kill of the
    /// server tells [`OfflinePlayer::data_on_disk`].
    pub fn saved_data(self) -> Result<Option<Vec<u8>>> {
        not_found_none(raw::players::saved_data(self.uuid))
    }

    /// Whether its last save (its quit, `save_live`, [`OfflinePlayer::save_data`], an
    /// autosave) is on disk, so it survives a kill of the server. Answers at once. Before a
    /// plugin confirms something that must not be undone (a payment), it reads
    /// [`OfflinePlayer::saved_data`], sees the change in it, and asks this until it is `true`:
    /// that state or a newer one is on disk then.
    pub fn data_on_disk(self) -> Result<bool> {
        raw::players::data_on_disk(self.uuid)
    }

    /// Replaces the top-level keys of its saved data with those of `nbt` (uncompressed, a
    /// named root compound); `WrongPhase` while it is online or joining. Keys `nbt` does not have
    /// stay, for example the armour the player wears. For a player that comes from another
    /// server use [`OfflinePlayer::replace_data`].
    pub fn save_data(self, nbt: &[u8]) -> Result<()> {
        raw::players::save_data(self.uuid, nbt)
    }

    /// Replaces its whole saved data with `nbt`, what [`OfflinePlayer::saved_data`] gave on this or
    /// another server: nothing of the old data stays, also no key this plugin does not know.
    ///
    /// Statistics and advancements are files of their own and not part of it: a player that moves
    /// also needs [`OfflinePlayer::replace_statistics`] and
    /// [`OfflinePlayer::replace_advancements`].
    ///
    /// The write is queued behind those the server made before, such as the save of a player that
    /// just left; every join after this call reads it. A server killed before it is on disk starts
    /// with the old data: [`OfflinePlayer::data_on_disk`] tells. Since `soulshale.players` 1.39, as
    /// the functions for the statistics and advancements.
    ///
    /// # Errors
    /// `WrongPhase` while it is online or joining, and once the server saves for the last time at a
    /// stop. `InvalidArgument` for data the next join could not read: without `DataVersion`, `Pos`
    /// or `Inventory`, or of a newer Minecraft version than this server's. Older data is upgraded.
    /// Nothing changes then.
    pub fn replace_data(self, nbt: &[u8]) -> Result<()> {
        raw::players::replace_record(self.uuid, player_record::DATA, nbt)
    }

    /// Its statistics file (`players/stats/<uuid>.json`): Vanilla's JSON with its `DataVersion`;
    /// for an online player the last save. `None` when it has none; a file that cannot be read is
    /// an error. Not part of [`OfflinePlayer::saved_data`].
    pub fn saved_statistics(self) -> Result<Option<String>> {
        self.saved_json(player_record::STATS)
    }

    /// Replaces its whole statistics file with `json`, as [`OfflinePlayer::saved_statistics`] gave
    /// it.
    ///
    /// # Errors
    /// As [`OfflinePlayer::replace_data`]; the JSON needs `DataVersion` and `stats`.
    pub fn replace_statistics(self, json: &str) -> Result<()> {
        raw::players::replace_record(self.uuid, player_record::STATS, json.as_bytes())
    }

    /// Its advancements file (`players/advancements/<uuid>.json`), as
    /// [`OfflinePlayer::saved_statistics`].
    pub fn saved_advancements(self) -> Result<Option<String>> {
        self.saved_json(player_record::ADVANCEMENTS)
    }

    /// Replaces its whole advancements file with `json`, as [`OfflinePlayer::saved_advancements`]
    /// gave it. Without rewards or messages.
    ///
    /// # Errors
    /// As [`OfflinePlayer::replace_data`]; the JSON needs `DataVersion`.
    pub fn replace_advancements(self, json: &str) -> Result<()> {
        raw::players::replace_record(self.uuid, player_record::ADVANCEMENTS, json.as_bytes())
    }

    fn saved_json(self, record: u32) -> Result<Option<String>> {
        let bytes = not_found_none(raw::players::saved_record(self.uuid, record))?;
        (bytes.map(String::from_utf8).transpose())
            .map_err(|_| crate::Error::new(ErrorCode::Other, "the record is not UTF-8"))
    }

    fn on(self, list: u32) -> Result<bool> {
        raw::server::access_get(list, self.uuid, "")
    }

    fn set_on(self, list: u32, on: bool, reason: &str) -> Result<()> {
        server::set_access(list, (self.uuid, ""), on, &Ban::new(reason))
    }

    /// Whether it is an operator.
    pub fn is_op(self) -> Result<bool> {
        self.on(access_list::OPERATOR)
    }

    /// Makes it an operator with `op-permission-level` or takes that away. With a level:
    /// [`server::set_operator`].
    pub fn set_op(self, op: bool) -> Result<()> {
        self.set_on(access_list::OPERATOR, op, "")
    }

    /// Whether the whitelist lets it in (`PlayerList.isWhiteListed`): also `true` for operators, and
    /// for everybody while the whitelist is off, so it does not tell whether the whitelist is on
    /// ([`server::whitelist_on`]) or who is on it ([`OfflinePlayer::whitelisted`]). For whether the
    /// player could join, bans included: [`OfflinePlayer::may_join`].
    pub fn is_whitelisted(self) -> Result<bool> {
        self.on(access_list::WHITELIST)
    }

    /// Puts it on the whitelist or takes it off.
    pub fn set_whitelisted(self, on: bool) -> Result<()> {
        self.set_on(access_list::WHITELIST, on, "")
    }

    /// Whether it is banned now; a ban that is over does not count.
    pub fn is_banned(self) -> Result<bool> {
        self.on(access_list::BAN)
    }

    /// Whether the server's lists let it join now, as the login decides it: it is not banned (a ban
    /// that is over does not count, one of an operator does), and the whitelist is off, or it is on
    /// it or an operator. Says nothing about what else can refuse a login: a ban of its IP address
    /// ([`server::is_ip_banned`]), the player limit, maintenance and plugins.
    pub fn may_join(self) -> Result<bool> {
        Ok(!self.is_banned()? && self.is_whitelisted()?)
    }

    /// Bans it for good with a reason (empty: none). An online player is kicked. A ban with an
    /// end or by somebody: [`server::ban`]; one that kicks nobody: `access_write` of
    /// [`raw::server`].
    pub fn ban(self, reason: &str) -> Result<()> {
        self.set_on(access_list::BAN, true, reason)
    }

    /// Lifts its ban.
    pub fn pardon(self) -> Result<()> {
        self.set_on(access_list::BAN, false, "")
    }

    /// The operators. With their names and levels: [`server::operators`].
    pub fn operators() -> Result<Vec<OfflinePlayer>> {
        OfflinePlayer::access_members(access_list::OPERATOR)
    }

    /// The players on the whitelist. With their names: [`server::whitelist`].
    pub fn whitelisted() -> Result<Vec<OfflinePlayer>> {
        OfflinePlayer::access_members(access_list::WHITELIST)
    }

    /// The banned players. With their names and bans: [`server::bans`].
    pub fn banned() -> Result<Vec<OfflinePlayer>> {
        OfflinePlayer::access_members(access_list::BAN)
    }

    fn access_members(list: u32) -> Result<Vec<OfflinePlayer>> {
        Ok(raw::values(|out| raw::server::access_list(list, out))?
            .into_iter()
            .map(OfflinePlayer::of)
            .collect())
    }
}

impl From<Player> for OfflinePlayer {
    fn from(player: Player) -> OfflinePlayer {
        OfflinePlayer::of(player.uuid())
    }
}
