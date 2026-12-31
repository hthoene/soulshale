//! The entities a plugin callback inside the game reaches: those its event lends or its level
//! holds, and the writes on them.

use soulshale_abi::Uuid;
use soulshale_game::entities::Entities;
use soulshale_game::hooks::{DamageWorld, HookWorld, LentWrites};
use soulshale_game::level::Level;
use soulshale_game::survival::DamageSource;
use soulshale_nbt::{Compound, Tag};
use soulshale_plugin_host::api::write_behind::WriteBehind;
use soulshale_plugin_host::api::{Error, Owned, Result, World};
use soulshale_server_state::WorldId;
use soulshale_world::entity::EntityId;

use super::{LevelView, PluginFrame, ReadWorld, entity_ops, player_props};

impl crate::Hooks<'_> {
    /// The view of an event of the whole `level`: its handlers read it, and hurt and kill its players
    /// at once.
    pub fn level_view<'v>(&'v self, level: &'v mut Level) -> LevelView<'v> {
        self.hurting_view(level.into(), false)
    }

    /// The view of an event whose handlers may hurt the players of `world` at once
    /// ([`soulshale_game::hooks::GameHooks::event_hurting`]).
    pub(super) fn hurting_view<'v>(&'v self, world: DamageWorld<'v>, wears: bool) -> LevelView<'v> {
        match world {
            DamageWorld::Read(world) => self.view(world),
            // The acting player is out of the level: its hit waits, as the site may go on with
            // the item it uses, which a death would drop too ([`DamageWorld::Play`] lends it).
            DamageWorld::Level(level) if !wears => {
                let mut view = self.view(HookWorld::default());
                view.level_mut = Some(level);
                view.writes = LentWrites::PluginData;
                view
            }
            world => {
                let mut view = self.view(HookWorld::default());
                view.damage = Some(world);
                view.hurts_only = true;
                view
            }
        }
    }

    /// Lends players without granting access to their menus or block writes.
    pub fn player_view<'v>(&'v self, level: &'v mut Level) -> LevelView<'v> {
        let mut view = self.view(HookWorld::default());
        view.peers = Some(level);
        view
    }

    pub(super) fn play_view<'v>(
        &'v self,
        play: &'v mut dyn soulshale_game::hooks::LentPlay,
    ) -> LevelView<'v> {
        let mut view = self.view(HookWorld::default());
        view.play = Some(play);
        view.packet_frame = self.packet_frame;
        soulshale_plugin_host::api::Owned::apply_waiting(&mut view);
        view
    }

    /// A view of this world for an event whose hook site lends its level writable.
    pub fn lent_view<'v>(
        &'v self,
        lent: &'v mut soulshale_game::hooks::LentLevel<'_>,
    ) -> LevelView<'v> {
        let world = HookWorld {
            level: None,
            entities: None,
            player: lent.player,
            attributes: lent.attributes,
        };
        let mut view = self.view(world);
        view.writes = lent.writes;
        if let LentWrites::WorldAndEntities | LentWrites::Released = lent.writes {
            view.damage = Some(DamageWorld::Level(lent.level));
        } else {
            view.level_mut = Some(&mut *lent.level);
        }
        view
    }
}

impl LevelView<'_> {
    /// Whether the event reaches the player `uuid`: it acts, or its entity is here.
    pub(super) fn has_player(&mut self, uuid: u128) -> bool {
        self.lent_play(uuid).is_some()
            || (self.event_entities()).is_ok_and(|e| e.player_by_uuid(uuid).is_some())
            || self.player_apart(uuid).is_ok()
            || (self.hit_level()).is_some_and(|l| l.entities.player_by_uuid(uuid).is_some())
    }

    /// The whole level of an event whose handlers hurt its players at once, also where the event
    /// lends only the blocks: such a site holds no player, except the acting one, whose data is
    /// out of the level.
    fn hit_level(&mut self) -> Option<&mut Level> {
        if self.command.is_some() {
            return None;
        }
        if self.hurts_only {
            return match &mut self.damage {
                Some(DamageWorld::Level(level)) => Some(level),
                Some(DamageWorld::Play(play)) => play.level_mut(),
                _ => None,
            };
        }
        if self.level_mut.is_some() {
            return self.level_mut.as_deref_mut();
        }
        self.event_level().ok()
    }

    /// Whether the event reaches the players of its world for a hit: at once, except the acting one
    /// where its site holds what the player uses.
    pub(super) fn lends_players(&mut self) -> bool {
        self.command.is_some() || self.apart().is_ok() || self.hit_level().is_some()
    }

    /// Runs `f` on the player `uuid` with its data, its level and the entities of that: those the
    /// event lends apart from it ([`Self::player_apart`]) or those of its whole level
    /// ([`Self::hit_level`]). `WRONG_OWNER` where the event has neither.
    pub(super) fn on_player_apart<R>(
        &mut self,
        uuid: u128,
        f: impl FnOnce(&Level, &mut Entities, EntityId) -> R,
    ) -> Result<R> {
        if let Ok((level, entities, id)) = self.player_apart(uuid) {
            return Ok(f(level, entities, id));
        }
        let level = self.hit_level().ok_or_else(Error::wrong_owner)?;
        let id = level.entities.player_by_uuid(uuid);
        let id = id.filter(|&id| level.entities.player(id).is_some());
        let id = id.ok_or_else(Error::wrong_owner)?;
        let mut entities = level.lend_entities();
        let done = f(level, &mut entities, id);
        level.return_entities(entities);
        Ok(done)
    }

    /// Hurts the player `uuid` at once in an event whose site is in the middle of its step, by what
    /// `hurt` makes, or kills it (`None`): what the plugin reads and writes after the call is the
    /// inventory after the death, as on Paper. The drops and packets reach the level at its next
    /// apply point, in the order of the plugin's writes. The writes that wait and change its
    /// inventory apply first ([`WriteBehind::apply_before_hurt`]), one to its cursor or its open
    /// menu before the menu closes. `WRONG_OWNER`, with no hurt, where the event does not lend the
    /// player's data or cannot make one of those writes. A plugin that answers damage with damage
    /// ends at [`soulshale_abi::limits::MAX_CALL_DEPTH`]: its handler is not asked about the hurts
    /// below, which happen at once all the same.
    pub(super) fn hurt_apart(
        &mut self,
        uuid: u128,
        hurt: impl FnOnce(&Entities, &dyn PluginFrame) -> Result<Option<(DamageSource, f32)>>,
    ) -> Result<bool> {
        let handle = Owned::handle(self);
        let behind = self.behind.filter(|_| self.command.is_none());
        let behind = behind.ok_or_else(Error::wrong_owner)?;
        let weak = self.stacks.frame.get().ok_or_else(Error::wrong_owner)?;
        let frame = weak.upgrade().ok_or_else(Error::wrong_owner)?;
        self.on_player_apart(uuid, |_, _, _| ())?;
        if !self.settle_items(behind, uuid) {
            return Err(Error::wrong_owner());
        }
        let world = u16::try_from(self.id).map_err(|_| Error::wrong_owner())?;
        let dimensions = &frame.parts().world.dimensions;
        let dimension = dimensions.name_or_overworld(WorldId(world)).to_owned();
        let (done, mut rest) = self.on_player_apart(uuid, |level, entities, id| {
            let hurt = hurt(entities, &*frame)?;
            Ok::<_, Error>(frame.hurt_apart(level, entities, &dimension, id, hurt))
        })??;
        let player = Uuid::from_u128(uuid);
        let mut menu = rest.menu.take();
        let shut = menu.is_some().then_some(player);
        if shut.is_some() {
            let weak = weak.clone();
            let put_back = move |world: &mut dyn World| {
                let level = level_with_data_of(world, uuid)?;
                if let (Some(frame), Some(menu)) = (weak.upgrade(), menu.take()) {
                    frame.give_menu_back(level, menu);
                }
                Ok(())
            };
            behind.push_first(player, Box::new(put_back));
        }
        if shut.is_some() || !rest.effects.is_empty() {
            let weak = weak.clone();
            behind.push_own(
                handle,
                shut,
                Box::new(move |world| {
                    let level = level_with_data_of(world, uuid)?;
                    if let Some(frame) = weak.upgrade() {
                        let effects = std::mem::take(&mut rest.effects);
                        frame.deliver_apart(level, &dimension, effects);
                    }
                    Ok(())
                }),
            );
        }
        Ok(done)
    }

    /// Applies the writes that wait in `behind` and change the inventory of the player `uuid`
    /// ([`WriteBehind::apply_before_hurt`]); whether none of them waits any more.
    pub(super) fn settle_items(&mut self, behind: &WriteBehind, uuid: u128) -> bool {
        // As at an apply point: what the view cannot make stays in the queue.
        let queue = self.behind.take();
        self.settles = Some(uuid);
        let settled = behind.apply_before_hurt(self, uuid);
        self.settles = None;
        self.behind = queue;
        settled
    }

    /// The entities the event lends apart from their level.
    fn apart(&mut self) -> Result<(&Level, &mut Entities)> {
        let (level, entities) = match (&mut self.damage, &mut self.lent_entities) {
            (Some(DamageWorld::Split(level, entities)), _) => (*level, &mut **entities),
            (None, Some(entities)) if self.peers.is_none() => (self.world.level, &mut **entities),
            _ => return Err(Error::wrong_owner()),
        };
        Ok((level.ok_or_else(Error::wrong_owner)?, entities))
    }

    /// The player `uuid` with its data among the entities the event lends apart from their level.
    pub(super) fn player_apart(&mut self, uuid: u128) -> Result<(&Level, &mut Entities, EntityId)> {
        let (level, entities) = self.apart()?;
        let id = entities.player_by_uuid(uuid);
        let id = id.filter(|&id| entities.player(id).is_some());
        Ok((level, entities, id.ok_or_else(Error::wrong_owner)?))
    }

    /// `Player.loadData` inside the event, so what the plugin does next finds the loaded player
    /// (a hit its armour, a death its items), as on Paper. `WRONG_OWNER`, with nothing done, while
    /// a write to the player waits or where the event does not let go of it.
    pub(super) fn load_player(&mut self, player: Uuid) -> Result<()> {
        let uuid = player.to_u128();
        if self.behind.is_some_and(|b| b.waits_for(uuid)) || self.command.is_some() {
            return Err(Error::wrong_owner());
        }
        match self.standing(|w| w.load_data(player)) {
            Err(e) if e.code == soulshale_abi::status::WRONG_OWNER => {}
            done => return done,
        }
        // The slot of an item that takes damage changes with its event.
        if self.behind.is_some_and(WriteBehind::wears) {
            return Err(Error::wrong_owner());
        }
        let frame = self.stacks.frame.get().and_then(std::sync::Weak::upgrade);
        let frame = frame.ok_or_else(Error::wrong_owner)?;
        let loaded = self.on_player_apart(uuid, |level, entities, id| {
            frame.reload_player(level, entities, id)
        })?;
        super::players::loaded(loaded)
    }

    /// The item entity `entity` a block drop event announces: nothing else holds it before it
    /// joins the world, so its handlers change all of it at once. Not in a spawn event, which
    /// has the entity's plugin data out.
    pub(super) fn waiting_item(&mut self, entity: Uuid) -> Option<(&mut Entities, EntityId)> {
        if self.entity_data.is_some() {
            return None;
        }
        let entities = if self.level_mut.is_some() {
            &mut *self.level_mut.as_deref_mut()?.entities
        } else {
            self.event_entities().ok()?
        };
        let id = entities.store.by_uuid(entity.to_u128())?;
        (entities.unadded.contains(&id) && entities.item(id).is_some()).then_some((entities, id))
    }

    /// Removes the item entity `entity` at once, where the event lets it: one a drop event
    /// announces, and a lying one in a damage event of a tick. Another entity may be in the
    /// middle of its step there.
    pub(super) fn remove_event_item(&mut self, entity: Uuid) -> Option<Result<()>> {
        if let Some((entities, id)) = self.waiting_item(entity) {
            entities.despawn_unspawned(id);
            return Some(Ok(()));
        }
        if self.hurts_only {
            return None;
        }
        let Some(DamageWorld::Split(level, entities)) = &mut self.damage else {
            return None;
        };
        let id = entities.store.by_uuid(entity.to_u128())?;
        entities.item(id)?;
        let done = entity_ops::remove_in_event(entities, *level, entity.to_u128());
        Some(done.map_err(Error::code))
    }

    pub(super) fn merge_event_nbt(&mut self, entity: Uuid, nbt: &Compound) -> Result<()> {
        let (seeds, data) = (crate::seeds_of(self), crate::game_data_of(self));
        if let Some((entities, id)) = self.waiting_item(entity) {
            // An item fires no events when it takes data.
            return entity_ops::merge_nbt_into(None, entities, id, &seeds, data.as_deref(), nbt)
                .map_err(Error::code);
        }
        if nbt.len() != 1 {
            return Err(Error::wrong_owner());
        }
        let uuid = entity.to_u128();
        // `Item.setItemStack` with no item, at once as a load of another item.
        if nbt.get("Item").is_some()
            && let Ok(entities) = self.event_entities()
            && let Some(id) = entities.store.by_uuid(uuid)
            && entity_ops::empties_item(entities, id, nbt)
        {
            return Ok(());
        }
        if let Some(tag) = nbt.get("respawn") {
            let respawn = entity_ops::respawn_config(tag).map_err(Error::code)?;
            let survival = if self.lent_play(uuid).is_some() {
                self.acting_player(uuid)?
                    .survival_mut()
                    .ok_or_else(Error::wrong_owner)?
            } else {
                let entities = self.event_entities()?;
                let id = player_props::any_entity(entities, uuid).map_err(Error::code)?;
                &mut entities
                    .player_mut(id)
                    .ok_or_else(Error::wrong_owner)?
                    .survival
            };
            survival.respawn = respawn;
            return Ok(());
        }
        // The pickup of an item goes on, or not, with the delay its handlers set.
        if let Some(delay) = soulshale_game::mob::nbt_get_int(nbt, "PickupDelay") {
            let entities = self.event_entities()?;
            let id = entities.store.by_uuid(uuid);
            let item = id.and_then(|id| entities.item_mut(id));
            // `getShortOr`: the low 16 bits.
            item.ok_or_else(Error::wrong_owner)?.pickup_delay = delay as i16;
            return Ok(());
        }
        let Some(Tag::List(tags)) = nbt.get("Tags") else {
            return Err(Error::wrong_owner());
        };
        let entities = self.event_entities()?;
        let id = player_props::any_entity(entities, uuid).map_err(Error::code)?;
        entity_ops::set_tags(entities, id, tags).map_err(Error::code)
    }

    /// The whole level the event lends for writes.
    pub(super) fn event_level(&mut self) -> Result<&mut soulshale_game::level::Level> {
        let level = match (&mut self.peers, &mut self.damage) {
            (Some(level), _) => Some(&mut **level),
            (None, Some(DamageWorld::Level(level))) if !self.hurts_only => Some(&mut **level),
            _ => match (&mut self.play, &mut self.lent) {
                (Some(play), _) => play.level_mut(),
                (None, Some((_, lent))) => lent.play_mut().and_then(|play| play.level_mut()),
                (None, None) => None,
            },
        };
        level.ok_or_else(Error::wrong_owner)
    }

    /// The level of an event between two steps of its entities ([`LentWrites::Released`]).
    pub(super) fn released_level(&mut self) -> Option<&mut Level> {
        match &mut self.damage {
            Some(DamageWorld::Level(level)) if self.writes == LentWrites::Released => Some(level),
            _ => None,
        }
    }

    pub(super) fn event_entities(&mut self) -> Result<&mut Entities> {
        if self.lends_entities() {
            return Ok(self.lent_split()?.1);
        }
        Ok(&mut *self.event_level()?.entities)
    }

    /// Whether the event lends its entities next to the level, not the whole level.
    fn lends_entities(&self) -> bool {
        self.peers.is_none()
            && !self.hurts_only
            && (self.lent_entities.is_some() || matches!(self.damage, Some(DamageWorld::Split(..))))
    }

    /// The entities the event lends and the level they are lent out of.
    fn lent_split(&mut self) -> Result<(Option<&Level>, &mut Entities)> {
        if let Some(entities) = self.lent_entities.as_deref_mut() {
            return Ok((self.world.level, entities));
        }
        match &mut self.damage {
            Some(DamageWorld::Split(level, entities)) => Ok((*level, entities)),
            _ => Err(Error::wrong_owner()),
        }
    }

    /// Runs `f` on the entities the event lends and the level they are lent out of.
    pub(super) fn with_event_entities<R>(
        &mut self,
        f: impl FnOnce(Option<&Level>, &mut Entities) -> R,
    ) -> Result<R> {
        if self.lends_entities() {
            let (level, entities) = self.lent_split()?;
            return Ok(f(level, entities));
        }
        let level = self.event_level()?;
        Ok(level.with_lent_entities(|level, entities| f(Some(level), entities)))
    }
}

/// The level of `world`; `WRONG_OWNER` where only a part of it is lent, or while the data of
/// `player` is out of it (its packets are handled).
fn level_with_data_of(world: &mut dyn World, player: u128) -> Result<&mut Level> {
    let level = world
        .level_mut()
        .and_then(|l| l.downcast_mut::<Level>())
        .ok_or_else(Error::wrong_owner)?;
    let id = level.entities.player_by_uuid(player);
    if id.is_some_and(|id| level.entities.player(id).is_none()) {
        return Err(Error::wrong_owner());
    }
    Ok(level)
}
