use std::collections::BTreeSet;
use std::sync::Mutex;

use super::*;
use crate::scoreboard::ScoreboardSync;

const ALEX: u128 = 1;

/// The scoreboard of a client, which refuses what the real one refuses.
#[derive(Clone, Debug, Default, PartialEq)]
struct Seen {
    teams: BTreeMap<String, (TeamParameters, BTreeSet<String>)>,
    /// How often a player was to leave a team it is not in: the real client throws.
    errors: usize,
}

impl Seen {
    fn team_of(&self, player: &str) -> Option<&str> {
        let mut of = self.teams.iter().filter(|(_, t)| t.1.contains(player));
        let team = of.next().map(|(name, _)| name.as_str());
        assert!(of.next().is_none(), "in two teams: {self:?}");
        team
    }

    fn got(&mut self, packet: SetPlayerTeam) {
        let joins = match &packet.action {
            TeamAction::Add(_, members) | TeamAction::Join(members) => members.clone(),
            _ => Vec::new(),
        };
        match packet.action {
            TeamAction::Add(settings, _) => {
                let team = self.teams.entry(packet.name.clone());
                let members = team.or_insert_with(|| ((*settings).clone(), BTreeSet::new()));
                members.0 = *settings;
            }
            TeamAction::Remove => drop(self.teams.remove(&packet.name)),
            TeamAction::Change(settings) => {
                if let Some(team) = self.teams.get_mut(&packet.name) {
                    team.0 = *settings;
                }
            }
            TeamAction::Leave(members) => {
                if let Some(team) = self.teams.get_mut(&packet.name) {
                    for m in &members {
                        self.errors += usize::from(!team.1.remove(m));
                    }
                }
            }
            TeamAction::Join(_) => {}
        }
        if self.teams.contains_key(&packet.name) {
            for member in joins {
                for team in self.teams.values_mut() {
                    team.1.remove(&member);
                }
                self.teams.get_mut(&packet.name).unwrap().1.insert(member);
            }
        }
    }
}

#[derive(Debug, Default)]
struct Sink(Mutex<Vec<Vec<u8>>>);

impl PacketSink for Sink {
    fn send_body(&self, body: Vec<u8>) -> bool {
        self.0.lock().unwrap().push(body);
        true
    }
    fn send_shared(&self, packet: &Arc<SharedPacket>) -> bool {
        self.send_body(packet.body().to_vec())
    }
    fn close(&self) {}
    fn is_closed(&self) -> bool {
        false
    }
    fn latency_ms(&self) -> u32 {
        0
    }
}

impl Sink {
    fn take(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

/// Two scoreboards, the server's and a plugin's, and Alex, who sees one of them.
#[derive(Default)]
struct Game {
    boards: [(Scoreboard, ScoreboardSync); 2],
    shown: usize,
    /// Whether Alex has a scoreboard.
    receives: bool,
    pushes: Pushes,
    sink: Sink,
}

const TEAMS: [&str; 3] = ["a", "b", ""];

impl Game {
    /// What [`Pushes::broadcast`] does for Alex, and what everybody else gets.
    fn flush(&mut self) {
        for (i, (board, sync)) in self.boards.iter_mut().enumerate() {
            let events = board.take_events();
            let packets = sync.packets(board, events);
            if i != self.shown || !self.receives {
                continue;
            }
            let teams: Vec<_> = packets.iter().map(|p| team_packet(p.body())).collect();
            let mut clients = self.pushes.lock();
            match clients.get_mut(&ALEX) {
                Some(client) => client.follow(board, &packets, &teams, &self.sink),
                None => packets.iter().for_each(|p| _ = self.sink.send_shared(p)),
            }
        }
    }

    fn give(&mut self) {
        let (board, sync) = &self.boards[self.shown];
        self.pushes
            .give(ALEX, &self.sink, board, &sync.entire(board));
        self.receives = true;
    }

    fn plugin(&self, name: &str, action: TeamAction) {
        let packet = SetPlayerTeam {
            name: name.to_owned(),
            action,
        };
        let board = self.receives.then_some(&self.boards[self.shown].0);
        let sink: &dyn PacketSink = &self.sink;
        let send = || sink.send(&packet);
        (self.pushes).send((ALEX, "Alex"), &self.sink, board, &packet, send);
    }

    /// One thing that happens; whether the client starts over. `has`: whether the client has a
    /// team.
    fn act(
        &mut self,
        (what, n, m): (u32, usize, usize),
        off: bool,
        has: impl Fn(&str) -> bool,
    ) -> bool {
        let team = TEAMS[n % TEAMS.len()];
        let who = ["Alex", "Alex", "Bea"][m % 3];
        let rule = CollisionRule::ALL[m % 4];
        let settings = || {
            let mut team = Team::new("x");
            team.collision_rule = rule;
            team.prefix = Component::text("plugin");
            parameters(&team)
        };
        let board = &mut self.boards[m % 2].0;
        match what {
            0 => _ = board.add_team(team),
            1 => _ = board.remove_team(team),
            2 | 3 => _ = board.join_team(who, team),
            4 => _ = board.leave_team(who),
            5 => _ = board.modify_team(team, |t| t.collision_rule = rule),
            6 => _ = board.modify_team(team, |t| t.prefix = Component::text(who)),
            7 => {
                self.flush();
                let (board, sync) = &self.boards[self.shown];
                self.pushes
                    .take(ALEX, &self.sink, board, &sync.removal(board));
                self.shown = 1 - self.shown;
                self.give();
            }
            8 => {
                let name = ["p", "p", "a", ""][n % 4];
                self.plugin(name, TeamAction::Add(settings(), vec![who.to_owned()]));
            }
            // What a plugin does to a team that the client does not have is not followed: the
            // client ignores it, and the player keeps the usual rule.
            9 => self.plugin("p", TeamAction::Remove),
            10 => self.plugin(["p", "a", "b"][n % 3], TeamAction::Change(settings())),
            11 => self.plugin(["p", "a"][n % 2], TeamAction::Leave(vec![who.to_owned()])),
            12 if has(["p", "a", "b"][n % 3]) => {
                self.plugin(
                    ["p", "a", "b"][n % 3],
                    TeamAction::Join(vec![who.to_owned()]),
                );
            }
            13 => {
                let pushed = self.pushes.pushed(ALEX);
                self.pushes.left(ALEX);
                (self.pushes).set((ALEX, "Alex"), &self.sink, None, || pushed);
                self.receives = false;
                self.flush();
                self.give();
                return true;
            }
            14 | 15 if off => {
                self.flush();
                let board = &self.boards[self.shown].0;
                (self.pushes).set((ALEX, "Alex"), &self.sink, Some(board), || what == 15);
            }
            _ => {}
        }
        false
    }
}

/// Whatever happens to its teams, the client of a player with the property has all it has without
/// it, but for the rule of the player's own team, and gets no packet it cannot take. The packets of
/// the server and of plugins themselves are the same.
#[test]
fn only_the_rule_of_the_own_team_changes_on_the_client() {
    let mut seed = 1u32;
    let mut random = |n: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) % n
    };
    let (mut nameless_seen, mut ruled_seen, mut plugin_seen) = (0, 0, 0);
    for _ in 0..400 {
        let mut games = [Game::default(), Game::default()];
        games.iter_mut().for_each(Game::give);
        let mut seen = [Seen::default(), Seen::default()];
        let mut log = Vec::new();
        for _ in 0..60 {
            let act = (random(16), random(12) as usize, random(12) as usize);
            log.push(act);
            let mut packets = Vec::new();
            for (i, game) in games.iter_mut().enumerate() {
                if game.act(act, i == 0, |t| seen[i].teams.contains_key(t)) {
                    seen[i] = Seen {
                        errors: seen[i].errors,
                        ..Seen::default()
                    };
                }
                game.flush();
                let new = game.sink.take();
                for body in &new {
                    seen[i].got(team_packet(body).unwrap());
                }
                packets.push(new);
            }
            // The other one's packets are all there, in order.
            let mut ours = packets[0].iter();
            assert!(packets[1].iter().all(|p| ours.any(|o| o == p)), "{log:?}");
            let [with, without] = &seen;
            let off = !games[0].pushes.pushed(ALEX);
            let mut expected = without.clone();
            let board = &games[0].boards[games[0].shown].0;
            match without.team_of("Alex").map(str::to_owned) {
                None if off && !without.teams.contains_key("") => {
                    let TeamAction::Add(settings, _) = nameless("Alex").action else {
                        unreachable!()
                    };
                    let members = BTreeSet::from(["Alex".to_owned()]);
                    expected.teams.insert(String::new(), (*settings, members));
                    nameless_seen += 1;
                }
                // The settings are the scoreboard's, not a plugin's.
                Some(team)
                    if off
                        && board
                            .team(&team)
                            .is_some_and(|t| *parameters(t) == without.teams[&team].0) =>
                {
                    expected.teams.get_mut(&team).unwrap().0.collision_rule = never();
                    // The same settings by a plugin are the plugin's.
                    if with.teams[&team].0 == expected.teams[&team].0 {
                        ruled_seen += 1;
                    } else {
                        expected = without.clone();
                        plugin_seen += 1;
                    }
                }
                _ => {}
            }
            assert_eq!(*with, expected, "off: {off}, {log:?}");
        }
        // Back to 1: nothing stays.
        games[0].act((15, 0, 0), true, |_| false);
        for body in games[0].sink.take() {
            seen[0].got(team_packet(&body).unwrap());
        }
        assert_eq!(seen[0], seen[1], "{log:?}");
    }
    assert!(
        nameless_seen > 1000 && ruled_seen > 1000,
        "{nameless_seen} {ruled_seen}"
    );
    assert!(
        plugin_seen < ruled_seen / 20,
        "{plugin_seen} of {ruled_seen}"
    );
}
