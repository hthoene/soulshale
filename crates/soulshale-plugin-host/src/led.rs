//! A command line of a plugin that goes to players first (`execute as <player> at @s …`) or changes
//! one it names (`clear <player>`), run in the worlds they are in: from the middle of a tick it
//! reaches no other world else, or only after what the plugin writes there next.

use std::sync::PoisonError;

use soulshale_abi::WorldHandle;

use crate::ServerHost;
use crate::lockcheck::CheckedMutex;

/// The commands of such lines.
const LEADING: [&str; 12] = [
    "execute",
    "attribute",
    "clear",
    "effect",
    "enchant",
    "experience",
    "gamemode",
    "give",
    "item",
    "kill",
    "recipe",
    "xp",
];

/// What a command line that waits may do to players: a later line or write to the same of one of
/// them comes after it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Touches {
    /// It may concern a player of another world that it does not name.
    pub elsewhere: bool,
    /// It may change or copy what a player carries.
    pub items: bool,
    /// It may change the effects of a player.
    pub effects: bool,
}

impl Touches {
    pub const NOTHING: Self = Self {
        elsewhere: false,
        items: false,
        effects: false,
    };
    pub const ITEMS: Self = Self {
        items: true,
        ..Self::NOTHING
    };
    pub const EFFECTS: Self = Self {
        effects: true,
        ..Self::NOTHING
    };
    pub const ALL: Self = Self {
        elsewhere: true,
        items: true,
        effects: true,
    };

    /// Whether both have something in common.
    pub fn meets(self, other: Self) -> bool {
        self.elsewhere && other.elsewhere
            || self.items && other.items
            || self.effects && other.effects
    }

    #[must_use]
    pub(crate) fn and(self, other: Self) -> Self {
        Self {
            elsewhere: self.elsewhere || other.elsewhere,
            items: self.items || other.items,
            effects: self.effects || other.effects,
        }
    }
}

/// Whether `line` may be one: told from its text, so that others cost nothing.
pub(crate) fn may_lead(line: &str) -> bool {
    let line = line.trim_start();
    let line = line.strip_prefix('/').unwrap_or(line);
    let line = line.strip_prefix("minecraft:").unwrap_or(line);
    line.split_once(' ')
        .is_some_and(|(command, _)| LEADING.contains(&command))
}

/// Where a player is with the line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    /// No world ran the line for it.
    Open,
    /// The world of this index was asked to, when it had the player.
    Asked(u32),
    /// It had its turn: never a second one, also in a world it goes to meanwhile.
    Done,
}

/// The players a line goes to. Each world runs it for those that are there and had no turn yet.
#[derive(Debug)]
pub struct Led(CheckedMutex<Vec<(u128, Turn)>>);

impl Led {
    pub fn new(players: Vec<u128>) -> Self {
        let open = players.into_iter().map(|p| (p, Turn::Open));
        Led(CheckedMutex::new("host.led", open.collect()))
    }

    /// Whether `player` has its turn now, which is its only one.
    pub fn reach(&self, player: u128) -> bool {
        let mut players = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let open = players
            .iter_mut()
            .find(|(p, turn)| *p == player && *turn != Turn::Done);
        open.map(|(_, turn)| *turn = Turn::Done).is_some()
    }

    /// The next world to run the line in: the one of the first player that had no turn and whose
    /// world was not asked since it is there.
    pub(crate) fn next(&self, server: &dyn ServerHost) -> Option<WorldHandle> {
        let mut online = Vec::new();
        server.player_worlds(&mut |player, world| online.push((player, world)));
        let mut players = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let mut next = None;
        for (player, turn) in players.iter_mut().filter(|(_, turn)| *turn != Turn::Done) {
            let Some(&(_, world)) = online.iter().find(|(p, _)| p == player) else {
                continue;
            };
            let asked = Turn::Asked(world.index);
            if *turn != asked && world.index == next.get_or_insert(world).index {
                *turn = asked;
            }
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lines_to_players_may_lead() {
        for line in [
            "execute as Ann at @s run x",
            " /minecraft:execute at Ann run x",
            "clear Ann",
        ] {
            assert!(may_lead(line), "{line}");
        }
        for line in [
            "tp Ann 0 0 0",
            "executes",
            "clear",
            "say execute as Ann",
            "",
        ] {
            assert!(!may_lead(line), "{line}");
        }
    }

    #[test]
    fn each_player_has_one_turn() {
        let led = Led::new(vec![1, 2]);
        assert!(led.reach(1) && !led.reach(1) && !led.reach(3));
        assert!(led.reach(2));
    }
}
