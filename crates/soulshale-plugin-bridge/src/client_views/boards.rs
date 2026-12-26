//! Scoreboards of plugins (Bukkit's `getNewScoreboard`): a Vanilla scoreboard with the main
//! scoreboard's sync (objectives reach the clients while they are in a display slot, teams
//! always), shown to the players that see it instead of the main one.

use soulshale_game::player::PacketSink;
use soulshale_game::scoreboard::Scoreboard;
use soulshale_plugin_host::api::Result;

use super::{Locked, Owned, owned, require};
use crate::PluginFrame;
use soulshale_command_exec::scoreboard::ScoreboardSync;

/// A board of a plugin; its sync's receivers are the players that see it now.
#[derive(Debug)]
pub(super) struct Board {
    pub(super) owner: String,
    scores: Scoreboard,
    pub(super) sync: ScoreboardSync,
}

impl Owned for Board {
    fn owner(&self) -> &str {
        &self.owner
    }
}

impl Board {
    pub(super) fn new(owner: &str) -> Board {
        Board {
            owner: owner.to_owned(),
            scores: Scoreboard::new(),
            sync: ScoreboardSync::default(),
        }
    }

    fn send_changes(&mut self, global: &dyn PluginFrame) {
        soulshale_command_exec::scoreboard::send_changes(
            &global.parts(),
            &mut self.sync,
            &mut self.scores,
        );
    }

    /// Shows the board to a player: all of it.
    fn give(&mut self, global: &dyn PluginFrame, sink: &dyn PacketSink, player: u128) {
        let packets = self.sync.entire(&self.scores);
        let pushes = &global.parts().systems.game.pushes;
        pushes.give(player, sink, &self.scores, &packets);
        self.sync.receivers.insert(player);
    }

    /// Takes the board from a player's client.
    fn take(&mut self, global: &dyn PluginFrame, sink: &dyn PacketSink, player: u128) {
        if self.sync.receivers.remove(&player) {
            let packets = self.sync.removal(&self.scores);
            let pushes = &global.parts().systems.game.pushes;
            pushes.take(player, sink, &self.scores, &packets);
        }
    }
}

/// Runs `f` with the scoreboard a player sees while none of its changes go out; `None` before the
/// player got one. `current`: its pending changes go out first.
pub(super) fn with_seen<R>(
    global: &dyn PluginFrame,
    player: u128,
    current: bool,
    f: impl FnOnce(Option<&Scoreboard>) -> R,
) -> R {
    let views = &global.plugin().client_views;
    let mut state = views.used().then(|| views.lock());
    if let Some(state) = state.as_mut()
        && let Some(handle) = state.board_of.get(&player).copied()
        && let Some(board) = state.boards.get_mut(&handle)
    {
        if current {
            board.send_changes(global);
        }
        let seen = board.sync.receivers.contains(&player);
        return f(seen.then_some(&board.scores));
    }
    soulshale_command_exec::scoreboard::with_seen(&global.parts(), player, current, f)
}

/// Runs `f` on a board of the plugin and sends its viewers what changed (also when `f` fails
/// after a change).
pub(super) fn change<R>(
    state: &mut Locked<'_>,
    global: &dyn PluginFrame,
    owner: &str,
    handle: u64,
    f: impl FnOnce(&mut Scoreboard) -> Result<R>,
) -> Result<R> {
    let board = owned(&mut state.boards, owner, handle)?;
    let result = f(&mut board.scores);
    board.send_changes(global);
    result
}

/// `board_show`: the player's client forgets the scoreboard it sees and gets the other one.
pub(super) fn show(
    state: &mut Locked<'_>,
    global: &dyn PluginFrame,
    owner: &str,
    player: u128,
    handle: u64,
) -> Result<()> {
    let sink = require(global, player)?;
    if handle != 0 {
        owned(&mut state.boards, owner, handle)?;
    }
    let old = state.board_of.get(&player).copied();
    if old == (handle != 0).then_some(handle) {
        return Ok(());
    }
    match old {
        Some(old) => {
            if let Some(board) = state.boards.get_mut(&old) {
                board.take(global, sink.as_ref(), player);
            }
        }
        None => {
            soulshale_command_exec::scoreboard::take_from(&global.parts(), sink.as_ref(), player);
        }
    }
    if handle == 0 {
        state.board_of.remove(&player);
        soulshale_command_exec::scoreboard::send_all(&global.parts(), sink.as_ref(), player);
    } else if let Some(board) = state.boards.get_mut(&handle) {
        board.give(global, sink.as_ref(), player);
        state.board_of.insert(player, handle);
    }
    Ok(())
}

/// A joining player that sees a board (after a reconfiguration) gets it; `false` when it sees
/// the main scoreboard.
pub(super) fn send_shown(
    state: &mut Locked<'_>,
    global: &dyn PluginFrame,
    sink: &dyn PacketSink,
    player: u128,
) -> bool {
    let Some(&handle) = state.board_of.get(&player) else {
        return false;
    };
    match state.boards.get_mut(&handle) {
        Some(board) => {
            board.give(global, sink, player);
            true
        }
        None => false,
    }
}

/// `board_release`, also of a disabled plugin's boards: its viewers see the main scoreboard
/// again.
pub(super) fn release(
    state: &mut Locked<'_>,
    global: &dyn PluginFrame,
    owner: &str,
    handle: u64,
) -> Result<()> {
    owned(&mut state.boards, owner, handle)?;
    let Some(mut board) = state.boards.remove(&handle) else {
        return Ok(());
    };
    state.board_of.retain(|_, h| *h != handle);
    for player in std::mem::take(&mut board.sync.receivers) {
        if let Some(sink) = super::sink_of(global, player) {
            board.sync.receivers.insert(player);
            board.take(global, sink.as_ref(), player);
            soulshale_command_exec::scoreboard::send_all(&global.parts(), sink.as_ref(), player);
        }
    }
    Ok(())
}
