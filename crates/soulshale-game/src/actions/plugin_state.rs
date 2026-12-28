use crate::state::Entities;
use soulshale_nbt::Compound;
use soulshale_world::entity::EntityId;

pub(crate) trait PluginStateActions {
    fn load_paper(ents: &mut Entities, id: EntityId, foreign: &Compound);
}
