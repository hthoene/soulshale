//! Players that plugins keep from being pushed on their own client (`PUSHED_ON_CLIENT`). A client
//! moves only its own player away from others, and asks the collision rule of the team it sees that
//! player in. So only this client gets another rule: its player's team of the scoreboard again with
//! `never`, or, in no team, one without settings and with the empty name, which changes neither the
//! name nor the place in the player list. In a team that a plugin sends as a packet, that plugin
//! decides the rule.
//!
//! What such a client has is followed here: the server's team packets, and those of plugins. The
//! packets of the scoreboard and of plugins themselves are never changed, held back or reordered.
//! Clients nobody asked for are not in the map, and get the scoreboard as everybody.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};

use soulshale_game::player::PacketSink;
use soulshale_game::scoreboard::{CollisionRule, Scoreboard, Team};
use soulshale_plugin_host::lockcheck::{CheckedMutex, CheckedMutexGuard};
use soulshale_protocol::packets::play::clientbound::{SetPlayerTeam, TeamAction, TeamParameters};
use soulshale_protocol::text::Component;
use soulshale_protocol::{Packet as _, SharedPacket};
use soulshale_server_state::player_list::PlayerList;

use crate::teams::parameters;

/// The name of the team for a player in none: the player list sorts by it, and a player without a
/// team by the empty text.
const NAMELESS: &str = "";

/// The clients whose teams differ from the scoreboard they see. Locked after that scoreboard.
#[derive(Debug)]
pub struct Pushes {
    /// Whether the map has clients; changes only under its lock.
    any: AtomicBool,
    clients: CheckedMutex<BTreeMap<u128, Client>>,
}

/// The teams one client has, as far as they concern its own player.
#[derive(Debug)]
struct Client {
    /// The player's name in teams.
    name: String,
    /// `PUSHED_ON_CLIENT`.
    pushed: bool,
    /// The team the client has the player in, without [`Self::own`].
    team: Option<String>,
    /// The client has the player in our team without a name.
    own: bool,
    /// The scoreboard or a plugin uses the empty name for a team of its own.
    name_taken: bool,
    /// The team of the scoreboard whose rule is `never` only for this client.
    ruled: Option<String>,
    /// Teams of the scoreboard whose settings a plugin replaced with a packet.
    replaced: BTreeSet<String>,
}

fn never() -> i32 {
    CollisionRule::Never.id()
}

/// A team without any effect but its rule. Its only member must not see itself while invisible,
/// which is why that option is off.
fn nameless(player: &str) -> SetPlayerTeam {
    let settings = TeamParameters {
        display_name: Component::empty(),
        prefix: Component::empty(),
        suffix: Component::empty(),
        nametag_visibility: 0,
        collision_rule: never(),
        color: None,
        options: 1,
    };
    SetPlayerTeam {
        name: NAMELESS.to_owned(),
        action: TeamAction::Add(Box::new(settings), vec![player.to_owned()]),
    }
}

fn settings(team: &Team, rule: Option<i32>) -> SetPlayerTeam {
    let mut settings = parameters(team);
    if let Some(rule) = rule {
        settings.collision_rule = rule;
    }
    SetPlayerTeam {
        name: team.name.clone(),
        action: TeamAction::Change(settings),
    }
}

/// The team packet `body` is.
pub fn team_packet(body: &[u8]) -> Option<SetPlayerTeam> {
    let mut fields = soulshale_protocol::codec::Reader::new(body);
    if fields.varint().ok()? != SetPlayerTeam::ID {
        return None;
    }
    soulshale_protocol::Decode::decode(&mut fields).ok()
}

fn names(packet: &SetPlayerTeam, player: &str) -> bool {
    match &packet.action {
        TeamAction::Add(_, members) | TeamAction::Join(members) | TeamAction::Leave(members) => {
            members.iter().any(|m| m == player)
        }
        TeamAction::Remove | TeamAction::Change(_) => false,
    }
}

impl Client {
    /// A client that has only what the scoreboard it sees sent, if it sees one.
    fn new(name: &str, board: Option<&Scoreboard>) -> Client {
        Client {
            name: name.to_owned(),
            pushed: true,
            team: board.and_then(|b| b.team_of(name)).map(|t| t.name.clone()),
            own: false,
            name_taken: board.is_some_and(|b| b.team(NAMELESS).is_some()),
            ruled: None,
            replaced: BTreeSet::new(),
        }
    }

    /// Whether the client has just what the scoreboard sent, so nobody needs to follow it.
    fn plain(&self, board: Option<&Scoreboard>) -> bool {
        self.pushed
            && !self.own
            && self.ruled.is_none()
            && self.replaced.is_empty()
            && self.team.as_deref()
                == (board.and_then(|b| b.team_of(&self.name))).map(|t| t.name.as_str())
            && self.name_taken == board.is_some_and(|b| b.team(NAMELESS).is_some())
    }

    fn drop_own(&mut self, sink: &dyn PacketSink) {
        if std::mem::take(&mut self.own) {
            sink.send(&SetPlayerTeam {
                name: NAMELESS.to_owned(),
                action: TeamAction::Remove,
            });
        }
    }

    /// Before the client gets a packet about team `name`: ours goes when it has the same name.
    fn before(&mut self, name: &str, sink: &dyn PacketSink) {
        if name == NAMELESS {
            self.drop_own(sink);
        }
    }

    /// The client got `packet`, from a plugin or from the scoreboard.
    fn got(&mut self, packet: &SetPlayerTeam, plugin: bool, board: Option<&Scoreboard>) {
        let team = packet.name.as_str();
        let me = names(packet, &self.name);
        match &packet.action {
            TeamAction::Add(..) | TeamAction::Change(_) => {
                self.unruled(team);
                if plugin && board.is_some_and(|b| b.team(team).is_some()) {
                    self.replaced.insert(team.to_owned());
                } else {
                    self.replaced.remove(team);
                }
                if matches!(packet.action, TeamAction::Add(..)) {
                    self.name_taken |= team == NAMELESS;
                }
            }
            TeamAction::Remove => self.lost(team),
            TeamAction::Join(_) | TeamAction::Leave(_) => {}
        }
        if !me {
            return;
        }
        if !matches!(packet.action, TeamAction::Leave(_)) {
            self.team = Some(team.to_owned());
        } else if self.team.as_deref() == Some(team) {
            self.team = None;
        }
    }

    /// Sends the client the changes of the scoreboard it sees; `teams`: the team packets of them.
    fn follow(
        &mut self,
        board: &Scoreboard,
        packets: &[Arc<SharedPacket>],
        teams: &[Option<SetPlayerTeam>],
        sink: &dyn PacketSink,
    ) {
        for (packet, team) in packets.iter().zip(teams) {
            if let Some(team) = team {
                self.before(&team.name, sink);
            }
            sink.send_shared(packet);
            if let Some(team) = team {
                self.got(team, false, Some(board));
            }
        }
        self.settle(board, sink);
    }

    fn unruled(&mut self, team: &str) {
        if self.ruled.as_deref() == Some(team) {
            self.ruled = None;
        }
    }

    /// The client has no team `team` any more.
    fn lost(&mut self, team: &str) {
        self.unruled(team);
        self.replaced.remove(team);
        if self.team.as_deref() == Some(team) {
            self.team = None;
        }
        self.name_taken &= team != NAMELESS;
    }

    /// Gives the client the rule it should have now, and `board`'s rule back where it no longer
    /// needs another one.
    fn settle(&mut self, board: &Scoreboard, sink: &dyn PacketSink) {
        // In a team of the scoreboard with the scoreboard's settings.
        let team = (self.team.as_deref())
            .filter(|t| !self.pushed && !self.replaced.contains(*t))
            .and_then(|t| board.team(t))
            .filter(|t| t.collision_rule != CollisionRule::Never);
        let ruled = team.map(|t| t.name.clone());
        if self.ruled != ruled {
            if let Some(old) = self.ruled.as_deref().and_then(|t| board.team(t)) {
                sink.send(&settings(old, None));
            }
            if let Some(team) = team {
                sink.send(&settings(team, Some(never())));
            }
            self.ruled = ruled;
        }
        let own = !self.pushed && self.team.is_none() && !self.name_taken;
        if !own {
            self.drop_own(sink);
        } else if !self.own {
            sink.send(&nameless(&self.name));
            self.own = true;
        }
    }
}

type Clients<'a> = CheckedMutexGuard<'a, BTreeMap<u128, Client>>;

impl Default for Pushes {
    fn default() -> Self {
        Pushes {
            any: AtomicBool::new(false),
            clients: CheckedMutex::new("systems.pushes", BTreeMap::new()),
        }
    }
}

impl Pushes {
    fn lock(&self) -> Clients<'_> {
        self.clients.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a client is followed; that can only begin under the lock of the scoreboard it sees.
    pub(crate) fn in_use(&self) -> bool {
        self.any.load(Ordering::Acquire)
    }

    /// The clients, `None` without any. One that is added in between is added under the lock of
    /// the scoreboard it sees, which the caller holds.
    fn used(&self) -> Option<Clients<'_>> {
        self.in_use().then(|| self.lock())
    }

    fn done(&self, clients: &Clients<'_>) {
        self.any.store(!clients.is_empty(), Ordering::Release);
    }

    /// `PUSHED_ON_CLIENT` of a player.
    pub fn pushed(&self, player: u128) -> bool {
        (self.used()).is_none_or(|clients| clients.get(&player).is_none_or(|c| c.pushed))
    }

    /// Sets `PUSHED_ON_CLIENT` of a player that sees `board` (`None`: it has none yet).
    pub fn set(
        &self,
        (player, name): (u128, &str),
        sink: &dyn PacketSink,
        board: Option<&Scoreboard>,
        pushed: bool,
    ) {
        let mut clients = self.lock();
        let client = clients
            .entry(player)
            .or_insert_with(|| Client::new(name, board));
        client.pushed = pushed;
        if let Some(board) = board {
            client.settle(board, sink);
        }
        if client.plain(board) {
            clients.remove(&player);
        }
        self.done(&clients);
    }

    /// Sends the changes of `board` to the players that see it.
    pub(crate) fn broadcast(
        &self,
        players: &PlayerList,
        receivers: &BTreeSet<u128>,
        board: &Scoreboard,
        packets: &[Arc<SharedPacket>],
    ) {
        if packets.is_empty() {
            return;
        }
        let Some(mut clients) = self.used() else {
            players.broadcast_all_to(packets, |p| receivers.contains(&p.0));
            return;
        };
        let teams: Vec<_> = packets.iter().map(|p| team_packet(p.body())).collect();
        if teams.iter().all(Option::is_none) {
            players.broadcast_all_to(packets, |p| receivers.contains(&p.0));
            return;
        }
        players.broadcast_all_to(packets, |p| {
            receivers.contains(&p.0) && !clients.contains_key(&p.0)
        });
        let sinks = players.sinks_that(|p| receivers.contains(&p.0) && clients.contains_key(&p.0));
        for (player, sink) in sinks {
            let Some(client) = clients.get_mut(&player.0) else {
                continue;
            };
            client.follow(board, packets, &teams, sink.as_ref());
            if client.plain(Some(board)) {
                clients.remove(&player.0);
            }
        }
        self.done(&clients);
    }

    /// Sends a player all of `board`, `packets`.
    pub fn give(
        &self,
        player: u128,
        sink: &dyn PacketSink,
        board: &Scoreboard,
        packets: &[Arc<SharedPacket>],
    ) {
        let mut clients = self.used();
        let mut client = clients.as_mut().and_then(|c| c.get_mut(&player));
        if let Some(client) = client.as_mut()
            && board.team(NAMELESS).is_some()
        {
            client.before(NAMELESS, sink);
            client.name_taken = true;
        }
        for packet in packets {
            sink.send_shared(packet);
        }
        let Some(client) = client else {
            return;
        };
        client.replaced.retain(|t| board.team(t).is_none());
        if client
            .ruled
            .as_deref()
            .is_some_and(|t| board.team(t).is_some())
        {
            client.ruled = None;
        }
        if let Some(team) = board.team_of(&client.name) {
            client.team = Some(team.name.clone());
        }
        client.settle(board, sink);
        let plain = client.plain(Some(board));
        if let Some(mut clients) = clients.filter(|_| plain) {
            clients.remove(&player);
            self.done(&clients);
        }
    }

    /// Takes `board` from a player with `packets`; the next one it sees follows ([`Self::give`]).
    pub fn take(
        &self,
        player: u128,
        sink: &dyn PacketSink,
        board: &Scoreboard,
        packets: &[Arc<SharedPacket>],
    ) {
        let mut clients = self.used();
        for packet in packets {
            sink.send_shared(packet);
        }
        if let Some(client) = clients.as_mut().and_then(|c| c.get_mut(&player)) {
            for team in board.teams() {
                client.lost(&team.name);
            }
        }
    }

    /// Sends a team packet of a plugin to a player that sees `board`, with `send`.
    pub fn send(
        &self,
        (player, name): (u128, &str),
        sink: &dyn PacketSink,
        board: Option<&Scoreboard>,
        packet: &SetPlayerTeam,
        send: impl FnOnce() -> bool,
    ) -> bool {
        let mut clients = self.lock();
        let concerned = clients.contains_key(&player)
            || packet.name == NAMELESS
            || board.is_some_and(|b| b.team(&packet.name).is_some())
            || names(packet, name);
        if !concerned {
            drop(clients);
            return send();
        }
        let client = clients
            .entry(player)
            .or_insert_with(|| Client::new(name, board));
        client.before(&packet.name, sink);
        let sent = send();
        client.got(packet, true, board);
        if let Some(board) = board {
            client.settle(board, sink);
        }
        if client.plain(board) {
            clients.remove(&player);
        }
        self.done(&clients);
        sent
    }

    /// A player left the server, or (`reconfigured`) comes back with a client that forgot its
    /// teams.
    pub fn left(&self, player: u128, reconfigured: bool) {
        let Some(mut clients) = self.used() else {
            return;
        };
        if let Some(old) = clients.remove(&player)
            && reconfigured
            && !old.pushed
        {
            let mut client = Client::new(&old.name, None);
            client.pushed = false;
            clients.insert(player, client);
        }
        self.done(&clients);
    }
}

#[cfg(test)]
#[path = "pushed_tests.rs"]
mod tests;
