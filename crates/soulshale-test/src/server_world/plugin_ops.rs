//! What only plugins and clients that leave do to a scenario's players: `sight`, `leave` and
//! `rejoin`.

use super::ServerWorld;

impl ServerWorld {
    /// [`ScenarioWorld::sight`](crate::world::ScenarioWorld::sight).
    pub(super) fn set_sight(&mut self, sight: &crate::scenario::SightOp) -> Result<(), String> {
        let uuid_of = |name: &str| match name.strip_prefix("uuid:") {
            Some(hex) => u128::from_str_radix(hex, 16).map_err(|_| format!("bad uuid `{name}`")),
            None => (self.names.iter())
                .find(|(_, n)| n == name)
                .map(|(u, _)| *u)
                .ok_or_else(|| format!("no scenario entity `{name}`")),
        };
        let entity = uuid_of(&sight.entity)?;
        let viewer = sight.viewer.as_deref().map(uuid_of).transpose()?;
        self.server
            .set_sight(viewer, entity, sight.sees)
            .map_err(|e| format!("{sight:?}: {e}"))
    }

    /// [`ScenarioWorld::leave`](crate::world::ScenarioWorld::leave).
    pub(super) fn end_connection(&mut self, name: &str) -> Result<(), String> {
        let players = self.players.len();
        // Without its sender the connection has ended.
        self.players.retain(|(n, _)| n != name);
        self.client_players.retain(|(n, _)| n != name);
        self.captures.retain(|(n, _)| n != name);
        if self.players.len() == players {
            return Err(format!("no player `{name}` to leave"));
        }
        Ok(())
    }

    /// [`ScenarioWorld::rejoin`](crate::world::ScenarioWorld::rejoin).
    pub(super) fn join_again(&mut self, name: &str) -> Result<(), String> {
        let joined = self.joined.iter().find(|(s, _)| s.name == name).cloned();
        let (spec, index) = joined.ok_or_else(|| format!("`{name}` never joined"))?;
        self.add_player(&spec, index)
    }
}
