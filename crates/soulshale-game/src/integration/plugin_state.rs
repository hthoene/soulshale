use crate::actions::{Game, PluginStateActions};
use crate::state::Entities;
use soulshale_nbt::Compound;
use soulshale_world::entity::EntityId;

impl PluginStateActions for Game {
    #[inline(always)]
    fn load_paper(ents: &mut Entities, id: EntityId, foreign: &Compound) {
        ents.load_paper(id, foreign);
    }

    #[inline(always)]
    fn save_live_keys(ents: &Entities, id: EntityId, out: &mut Compound) {
        ents.save_live_keys(id, out);
    }
}
