//! `soulshale.advancements` for plugins: the advancements of the data packs and the
//! progress of players.

use soulshale_abi::advancements::{
    AdvancementDisplay, AdvancementInfo, AdvancementRequirement, CriterionProgress,
    advancement_frame,
};
use soulshale_abi::{Items, Str, Uuid as AbiUuid, item_stack};
use soulshale_game::advancements::Frame;
use soulshale_game::item::ItemStack;
use soulshale_plugin_host::api::{AdvancementsGlobal, AdvancementsRead, Caller, Error, Result};

use super::player_props::qualified;
use super::{LevelView, PluginWorld, ReadWorld, Services};

impl AdvancementsGlobal for Services {
    fn list(&self, _caller: &Caller<'_>, out: &mut dyn FnMut(&Str)) -> Result<()> {
        let set = self.live()?.systems.advancements();
        for (_, a) in set.iter() {
            out(&Str::new(&a.id));
        }
        Ok(())
    }

    fn info(
        &self,
        _caller: &Caller<'_>,
        key: &str,
        out: &mut dyn FnMut(&AdvancementInfo),
    ) -> Result<()> {
        let set = self.live()?.systems.advancements();
        let index = set
            .index(&qualified(key))
            .ok_or_else(|| Error::not_found("no such advancement"))?;
        let a = set
            .get(index)
            .ok_or_else(|| Error::not_found("no such advancement"))?;
        let id_of = |i: u32| set.get(i).map_or(String::new(), |p| p.id.clone());
        let parent = a.parent.map_or(String::new(), id_of);
        let root = id_of(set.root(index));
        let children: Vec<String> = a.children.iter().map(|&c| id_of(c)).collect();
        let children: Vec<Str> = children.iter().map(|c| Str::new(c)).collect();
        let criteria: Vec<Str> = a.criteria.iter().map(|c| Str::new(&c.name)).collect();
        let lists: Vec<Vec<Str>> = a
            .requirements
            .iter()
            .map(|list| {
                list.iter()
                    .filter_map(|&c| a.criteria.get(usize::from(c)))
                    .map(|c| Str::new(&c.name))
                    .collect()
            })
            .collect();
        let requirements: Vec<AdvancementRequirement> = lists
            .iter()
            .map(|l| AdvancementRequirement {
                criteria: Items::new(l),
            })
            .collect();
        let name = a.name().to_json_string();
        let entry = a.entry();
        let (title, description) = a
            .display
            .as_ref()
            .map_or((String::new(), String::new()), |d| {
                (d.title.to_json_string(), d.description.to_json_string())
            });
        let background = a
            .display
            .as_ref()
            .and_then(|d| d.background.clone())
            .unwrap_or_default();
        let display = match &a.display {
            Some(d) => AdvancementDisplay {
                title: Str::new(&title),
                description: Str::new(&description),
                icon: self.stacks.insert(ItemStack::new(d.icon.0, d.icon.1))?,
                background: Str::new(&background),
                frame: match d.frame {
                    Frame::Task => advancement_frame::TASK,
                    Frame::Challenge => advancement_frame::CHALLENGE,
                    Frame::Goal => advancement_frame::GOAL,
                },
                show_toast: u32::from(d.show_toast),
                announce_to_chat: u32::from(d.announce_to_chat),
                hidden: u32::from(d.hidden),
                x: entry.x,
                y: entry.y,
            },
            None => AdvancementDisplay {
                title: Str::new(""),
                description: Str::new(""),
                icon: item_stack::EMPTY,
                background: Str::new(""),
                frame: advancement_frame::TASK,
                show_toast: 0,
                announce_to_chat: 0,
                hidden: 0,
                x: 0.0,
                y: 0.0,
            },
        };
        out(&AdvancementInfo {
            size: soulshale_abi::size_of::<AdvancementInfo>(),
            key: Str::new(&a.id),
            parent: Str::new(&parent),
            root: Str::new(&root),
            children: Items::new(&children),
            criteria: Items::new(&criteria),
            requirements: Items::new(&requirements),
            name: Str::new(&name),
            has_display: u32::from(a.display.is_some()),
            display,
            reward_experience: a.rewards.experience,
        });
        Ok(())
    }

    fn load(&self, _caller: &Caller<'_>, key: &str, json: &str) -> Result<bool> {
        let global = self.live()?;
        let id = qualified(key);
        let added = global
            .systems
            .add_plugin_advancement(&id, json)
            .map_err(|e| Error::invalid(format!("the advancement is invalid: {e}")))?;
        if added {
            crate::progress::reload_advancements(&global);
        }
        Ok(added)
    }

    fn remove(&self, _caller: &Caller<'_>, key: &str) -> Result<bool> {
        let global = self.live()?;
        let removed = global.systems.remove_plugin_advancement(&qualified(key));
        if removed {
            crate::progress::reload_advancements(&global);
        }
        Ok(removed)
    }
}

/// A player's progress of an advancement: every criterion with when it was obtained.
fn progress(
    w: &impl ReadWorld,
    player: u128,
    key: &str,
    out: &mut dyn FnMut(&CriterionProgress),
) -> Result<()> {
    let entities = w.entities()?;
    let p = entities
        .player_by_uuid(player)
        .and_then(|id| entities.player(id))
        .ok_or_else(|| Error::not_found("no such player in this world"))?;
    let set = p.advancements.advancements();
    let index = set
        .index(&qualified(key))
        .ok_or_else(|| Error::not_found("no such advancement"))?;
    let a = set
        .get(index)
        .ok_or_else(|| Error::not_found("no such advancement"))?;
    for (i, c) in a.criteria.iter().enumerate() {
        let time = u16::try_from(i)
            .ok()
            .and_then(|i| p.advancements.criterion_time(index, i));
        out(&CriterionProgress {
            criterion: Str::new(&c.name),
            done: u32::from(time.is_some()),
            obtained: time.unwrap_or(0),
        });
    }
    Ok(())
}

impl AdvancementsRead for PluginWorld<'_> {
    fn progress(
        &self,
        player: AbiUuid,
        key: &str,
        out: &mut dyn FnMut(&CriterionProgress),
    ) -> Result<()> {
        progress(self, player.to_u128(), key, out)
    }
}

impl AdvancementsRead for LevelView<'_> {
    fn progress(
        &self,
        player: AbiUuid,
        key: &str,
        out: &mut dyn FnMut(&CriterionProgress),
    ) -> Result<()> {
        progress(self, player.to_u128(), key, out)
    }
}
