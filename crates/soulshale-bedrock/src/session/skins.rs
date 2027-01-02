//! The player list and the skins of Java players, mannequins and the own player.
//!
//! A player shows the skin of its profile's `textures` property (its own or one a plugin set);
//! without one a Bedrock player shows the skin its client sent and a Java player the default
//! skin the Java client picks for its UUID. The plain built-in skin stands in while nothing
//! else is loaded.
//!
//! The cape of the property follows once the player is in view and shows it (the cape setting
//! of the Java client) and its image is loaded.

use std::sync::Arc;

use soulshale_protocol::packets::play::clientbound::{self as pcb, info_action};

use super::{Kind, Session, uid};
use crate::packets::{self as bp, id};
use crate::skin::{Cape, CapeTexture, Skin, Texture};
use crate::skin_cache::Lookup;

/// The cape of a player's profile.
#[derive(Debug)]
pub(super) struct WornCape {
    texture: CapeTexture,
    /// The client has the player's skin with this cape.
    shown: bool,
}

impl Session {
    pub(super) fn player_info(&mut self, u: &pcb::PlayerInfoUpdate) {
        if u.actions & info_action::ADD_PLAYER == 0 {
            return;
        }
        let mut added: Vec<(u128, &str, Arc<Skin>)> = Vec::new();
        let mut caped = Vec::new();
        for e in &u.entries {
            let (Some(profile), Some(w)) = (&e.profile, &mut self.world) else {
                continue;
            };
            let uuid = e.id.0;
            w.names.insert(uuid, profile.name.clone());
            let (texture, cape) = crate::skin::java_textures(&profile.properties);
            if uuid == self.uuid {
                self.own_texture(texture);
            } else if w.listed.insert(uuid) {
                if let Some(texture) = cape {
                    let shown = false;
                    w.capes.insert(uuid, WornCape { texture, shown });
                    caped.push(uuid);
                } else {
                    w.capes.remove(&uuid);
                }
                let skin = self.skin_of(uuid, texture);
                added.push((uuid, &profile.name, skin));
            }
        }
        if added.is_empty() {
            return;
        }
        let entries: Vec<bp::ListEntry<'_>> = added
            .iter()
            .map(|(uuid, name, skin)| bp::ListEntry {
                uuid: *uuid,
                entity_id: 0,
                name,
                xuid: "",
                skin,
            })
            .collect();
        let body = bp::player_list_add(&entries, self.version);
        self.send(id::PLAYER_LIST, &body);
        // Players in view whose profile changed.
        for uuid in caped {
            if self.shows_cape(uuid) {
                self.cape_visible(uuid, true);
            }
        }
    }

    /// `player_info_remove`. The own entry stays: a profile change removes and adds it, and
    /// without it the client has no skin for its player.
    pub(super) fn player_info_remove(&mut self, ids: &[u128]) {
        let Some(w) = &mut self.world else {
            return;
        };
        let ids: Vec<u128> = ids.iter().copied().filter(|&u| u != self.uuid).collect();
        for id in &ids {
            w.names.remove(id);
            w.listed.remove(id);
        }
        for &id in &ids {
            self.forget_skin(id);
        }
        if !ids.is_empty() {
            self.send(id::PLAYER_LIST, &bp::player_list_remove(&ids));
        }
    }

    /// Forgets the wanted skin of a player that is neither listed nor in the world (plugin NPCs
    /// leave the list right after they spawn).
    pub(super) fn forget_skin(&mut self, uuid: u128) {
        if let Some(w) = &mut self.world
            && !w.listed.contains(&uuid)
            && !w
                .entities
                .values()
                .any(|e| e.kind == Kind::Player && e.uuid == uuid)
        {
            w.skins.remove(&uuid);
            w.capes.remove(&uuid);
        }
    }

    /// Whether a player in view shows its cape.
    fn shows_cape(&self, uuid: u128) -> bool {
        self.world.as_ref().is_some_and(|w| {
            w.entities
                .values()
                .any(|e| e.kind == Kind::Player && e.uuid == uuid && e.cape)
        })
    }

    /// The image of a player's cape. If it is still loading, [`Self::cape_loaded`] shows it
    /// later.
    fn cape_of(&self, uuid: u128) -> Option<Arc<Cape>> {
        let worn = self.world.as_ref()?.capes.get(&uuid)?;
        match self.shared.java_capes.get(&worn.texture, &self.events_tx) {
            Lookup::Loaded(cape) => Some(cape),
            Lookup::Loading | Lookup::Failed => None,
        }
    }

    /// A player in view shows or hides its cape.
    pub(super) fn cape_visible(&mut self, uuid: u128, visible: bool) {
        let Some(w) = &self.world else {
            return;
        };
        if w.capes.get(&uuid).is_none_or(|c| c.shown == visible) {
            return;
        }
        let cape = if visible { self.cape_of(uuid) } else { None };
        if visible && cape.is_none() {
            return;
        }
        let texture = w.skins.get(&uuid).cloned();
        let skin = self.skin_of(uuid, texture);
        self.send_skin(uuid, &skin, cape.as_deref());
    }

    /// A cape this session waited for is loaded.
    pub(super) fn cape_loaded(&mut self, texture: &CapeTexture) {
        let Some(w) = &self.world else {
            return;
        };
        let players: Vec<u128> = w
            .entities
            .values()
            .filter(|e| e.kind == Kind::Player && e.cape)
            .filter(|e| w.capes.get(&e.uuid).is_some_and(|c| c.texture == *texture))
            .map(|e| e.uuid)
            .collect();
        for uuid in players {
            self.cape_visible(uuid, true);
        }
    }

    /// The skin to show now for a player with this `textures` property. If a better one is still
    /// loading, [`Self::skin_loaded`] shows it later.
    pub(super) fn skin_of(&mut self, uuid: u128, texture: Option<Texture>) -> Arc<Skin> {
        let shared = Arc::clone(&self.shared);
        let client = shared.skins.lock().ok().and_then(|s| s.get(&uuid).cloned());
        let default = Texture::default_of(uuid);
        if let Some(texture) = texture {
            let now = match shared.java_skins.get(&texture, &self.events_tx) {
                Lookup::Loaded(skin) => Some(skin),
                Lookup::Loading => Some(
                    client
                        .clone()
                        .or_else(|| shared.java_skins.loaded(&default))
                        .unwrap_or_else(|| Arc::clone(&shared.plain)),
                ),
                Lookup::Failed => None,
            };
            if let Some(skin) = now {
                self.want_skin(uuid, Some(texture));
                return skin;
            }
        }
        if let Some(skin) = client {
            self.want_skin(uuid, None);
            return skin;
        }
        let skin = match shared.java_skins.get(&default, &self.events_tx) {
            Lookup::Loaded(skin) => skin,
            Lookup::Loading | Lookup::Failed => Arc::clone(&shared.plain),
        };
        self.want_skin(uuid, Some(default));
        skin
    }

    fn want_skin(&mut self, uuid: u128, texture: Option<Texture>) {
        if let Some(w) = &mut self.world {
            match texture {
                Some(t) => w.skins.insert(uuid, t),
                None => w.skins.remove(&uuid),
            };
        }
    }

    /// The own player's profile has this skin (only plugins give Bedrock players one).
    fn own_texture(&mut self, texture: Option<Texture>) {
        let Some(w) = &self.world else {
            return;
        };
        let before = w.skins.get(&self.uuid);
        if before == texture.as_ref() {
            return;
        }
        let changed = before.is_some();
        let skin = if texture.is_some() {
            self.skin_of(self.uuid, texture)
        } else {
            self.want_skin(self.uuid, None);
            Arc::clone(&self.skin)
        };
        if changed || !Arc::ptr_eq(&skin, &self.skin) {
            self.list_own(&skin);
        }
    }

    /// The player's own list entry, so its skin shows in third person and the player list.
    /// Sent again, it changes the skin.
    pub(super) fn list_own(&mut self, skin: &Skin) {
        let Some(w) = &self.world else {
            return;
        };
        let entry = bp::ListEntry {
            uuid: self.uuid,
            entity_id: uid(w.entity_id),
            name: &self.name,
            xuid: &self.xuid,
            skin,
        };
        let body = bp::player_list_add(&[entry], self.version);
        self.send(id::PLAYER_LIST, &body);
    }

    /// A skin this session waited for is loaded (`None`: it cannot be loaded).
    pub(super) fn skin_loaded(&mut self, texture: &Texture, skin: Option<&Arc<Skin>>) {
        if let Some(skin) = skin {
            self.head_skins(texture, skin);
        }
        let Some(w) = &self.world else {
            return;
        };
        let players: Vec<u128> = w
            .skins
            .iter()
            .filter(|(_, t)| *t == texture)
            .map(|(&uuid, _)| uuid)
            .collect();
        for uuid in players {
            if let Some(skin) = skin {
                self.show_skin(uuid, skin);
            } else if *texture != Texture::default_of(uuid) {
                let skin = self.skin_of(uuid, None);
                self.show_skin(uuid, &skin);
            }
        }
    }

    /// Changes the skin of a player the client knows.
    fn show_skin(&mut self, uuid: u128, skin: &Skin) {
        if uuid == self.uuid {
            self.list_own(skin);
            return;
        }
        let cape = if self.shows_cape(uuid) {
            self.cape_of(uuid)
        } else {
            None
        };
        self.send_skin(uuid, skin, cape.as_deref());
    }

    fn send_skin(&mut self, uuid: u128, skin: &Skin, cape: Option<&Cape>) {
        let Some(w) = &mut self.world else {
            return;
        };
        if let Some(worn) = w.capes.get_mut(&uuid) {
            worn.shown = cape.is_some();
        }
        let body = bp::player_skin(uuid, skin, cape, self.version);
        if w.listed.contains(&uuid) {
            self.send(id::PLAYER_SKIN, &body);
            return;
        }
        // Mannequins and NPCs are in the list only while their skin is set.
        let Some(entity_id) = w
            .entities
            .iter()
            .find(|(_, e)| e.kind == Kind::Player && e.uuid == uuid)
            .map(|(&java, _)| uid(java))
        else {
            return;
        };
        let entry = bp::ListEntry {
            uuid,
            entity_id,
            name: "",
            xuid: "",
            skin,
        };
        let add = bp::player_list_add(&[entry], self.version);
        self.send(id::PLAYER_LIST, &add);
        self.send(id::PLAYER_SKIN, &body);
        self.send(id::PLAYER_LIST, &bp::player_list_remove(&[uuid]));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::{Entity, Event, JavaState, Link, Phase, Shared};
    use super::*;
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use soulshale_protocol::types::{GameProfile, Identifier, Property, Uuid};

    const OWN: u128 = 1;
    const OTHER: u128 = 2;

    /// The state of a frontend without a Java server.
    pub(crate) fn shared() -> Arc<Shared> {
        let config = crate::BedrockConfig::default();
        Arc::new(Shared {
            cache: crate::chunk::ChunkCache::new(1),
            batches: Arc::default(),
            config,
            connector: Arc::new(|_, _| unreachable!("no Java connection")),
            keys: Arc::default(),
            skins: std::sync::Mutex::default(),
            plain: Arc::new(Skin::plain()),
            status: Arc::new(crate::Status::new("", 1)),
            guid: 0,
            entity_types: rustc_hash::FxHashSet::default(),
            java_skins: Arc::default(),
            java_capes: Arc::default(),
            forms: Arc::default(),
            tags: std::sync::Mutex::default(),
            names: crate::names::Names::default(),
            pending: crate::places(64, 8),
            offered: crate::places(16, 4),
            joins: std::sync::Mutex::default(),
            skin_bytes: std::sync::Mutex::new(crate::session::skin_budget()),
            restarting: std::sync::atomic::AtomicBool::new(false),
            packs: crate::packs::Packs::load("", crate::places(64, 8)),
        })
    }

    /// A session that joined the Java server.
    pub(crate) fn session() -> Session {
        let shared = shared();
        let now = soulshale_platform::time::now();
        let peer = shared.config.bind;
        let link = Link::Rak(Box::new(crate::raknet::RakConn::new(
            peer,
            1400,
            shared.config.raknet,
            now,
        )));
        let mut s = Session::new(shared, peer, link, now);
        s.uuid = OWN;
        s.phase = Phase::Joining;
        s.java = JavaState::Play;
        s.java_join(&pcb::Login {
            entity_id: 1,
            hardcore: false,
            levels: Vec::new(),
            max_players: 1,
            chunk_radius: 2,
            simulation_distance: 2,
            reduced_debug_info: false,
            show_death_screen: true,
            do_limited_crafting: false,
            spawn: pcb::SpawnInfo {
                dimension_type: 0,
                dimension: Identifier::new("minecraft:overworld").unwrap(),
                game_mode: pcb::GameMode::Survival,
                previous_game_mode: None,
                is_flat: true,
                last_death_location: None,
                portal_cooldown: 0,
                sea_level: 63,
            },
            online_mode: false,
            enforces_secure_chat: false,
        });
        s.held.clear();
        s
    }

    pub(crate) fn texture_value(hash: &str) -> String {
        let json = format!(
            r#"{{"textures":{{"SKIN":{{"url":"http://textures.minecraft.net/texture/{hash}"}}}}}}"#
        );
        STANDARD.encode(json)
    }

    /// The server lists `uuid` with the skin `hash` (as after a profile change: removed first).
    fn relist(s: &mut Session, uuid: u128, hash: Option<&str>) {
        relist_with(s, uuid, hash.map(texture_value));
    }

    fn relist_with(s: &mut Session, uuid: u128, textures: Option<String>) {
        s.player_info_remove(&[uuid]);
        let properties = textures.map(|value| Property {
            name: "textures".into(),
            value,
            signature: None,
        });
        s.player_info(&pcb::PlayerInfoUpdate {
            actions: info_action::ADD_PLAYER,
            entries: vec![pcb::PlayerInfoEntry {
                id: Uuid(uuid),
                profile: Some(GameProfile {
                    id: Uuid(uuid),
                    name: "Someone".into(),
                    properties: properties.into_iter().collect(),
                }),
                ..Default::default()
            }],
        });
    }

    /// The packets sent since the last call: id, and which of `skins` it carries.
    fn sent<'a>(s: &mut Session, skins: &[&'a str]) -> Vec<(u32, Option<&'a str>)> {
        let has = |body: &[u8], id: &str| body.windows(id.len()).any(|w| w == id.as_bytes());
        std::mem::take(&mut s.held)
            .iter()
            .map(|(id, body)| (*id, skins.iter().copied().find(|k| has(body, k))))
            .collect()
    }

    pub(crate) fn load(s: &Session, texture: &Texture, id: &str) {
        let skin = Skin {
            id: id.into(),
            ..Skin::plain()
        };
        s.shared.java_skins.finish(texture, Some(&Arc::new(skin)));
    }

    #[test]
    fn profile_skins_and_default_skins_reach_the_client() {
        const LIST: u32 = id::PLAYER_LIST;
        let ids = ["skin.default", "skin.plugin", "soulshale.plain"];
        let mut s = session();
        load(&s, &Texture::default_of(OTHER), "skin.default");
        let plugin = crate::skin::texture_of(&texture_value("ab")).unwrap();
        load(&s, &plugin, "skin.plugin");

        // Another player: the default skin, a plugin's skin, the default skin again.
        for (hash, skin) in [
            (None, "skin.default"),
            (Some("ab"), "skin.plugin"),
            (None, "skin.default"),
        ] {
            relist(&mut s, OTHER, hash);
            assert_eq!(sent(&mut s, &ids), [(LIST, None), (LIST, Some(skin))]);
        }

        // The own player keeps its entry; only a changed skin is sent.
        relist(&mut s, OWN, None);
        assert_eq!(sent(&mut s, &ids), []);
        relist(&mut s, OWN, Some("ab"));
        assert_eq!(sent(&mut s, &ids), [(LIST, Some("skin.plugin"))]);
        relist(&mut s, OWN, None);
        assert_eq!(sent(&mut s, &ids), [(LIST, Some("soulshale.plain"))]);
    }

    #[test]
    fn an_npc_gets_its_skin_after_it_left_the_list() {
        let ids = ["skin.plugin", "soulshale.plain"];
        let mut s = session();
        let slow = crate::skin::texture_of(&texture_value("cd")).unwrap();
        // The load runs already (asked for by another session).
        let (other, _rx) = tokio::sync::mpsc::channel(1);
        let now = soulshale_platform::time::now();
        assert!(s.shared.java_skins.request(&slow, &other, now).is_none());
        relist(&mut s, OTHER, Some("cd"));
        let npc = Entity {
            kind: Kind::Player,
            uuid: OTHER,
            ..Entity::default()
        };
        s.world.as_mut().unwrap().entities.insert(7, npc);
        s.player_info_remove(&[OTHER]);
        assert_eq!(
            sent(&mut s, &ids),
            [
                (id::PLAYER_LIST, None),
                (id::PLAYER_LIST, Some("soulshale.plain")),
                (id::PLAYER_LIST, None)
            ]
        );

        load(&s, &slow, "skin.plugin");
        let event: Event = s.events_rx.as_mut().unwrap().try_recv().unwrap();
        s.event(event);
        assert_eq!(
            sent(&mut s, &ids),
            [
                (id::PLAYER_LIST, Some("skin.plugin")),
                (id::PLAYER_SKIN, Some("skin.plugin")),
                (id::PLAYER_LIST, None)
            ]
        );
        s.remove_entities(&[7]);
        assert!(s.world.as_ref().unwrap().skins.is_empty());
    }

    /// The cape comes after the skin, only while its player shows it, and again with a new
    /// profile; a cape that cannot be loaded changes nothing.
    #[test]
    fn a_cape_follows_the_skin_while_its_player_shows_it() {
        let ids = ["soulshale.cape.ef", "skin.default"];
        let caped = [(id::PLAYER_SKIN, Some(ids[0]))];
        let plain = [(id::PLAYER_SKIN, Some(ids[1]))];
        let relist = |s: &mut Session, hash: &str| {
            let url = format!("http://textures.minecraft.net/texture/{hash}");
            let json = serde_json::json!({"textures": {"CAPE": {"url": url}}}).to_string();
            relist_with(s, OTHER, Some(STANDARD.encode(json)));
        };
        let parts = |s: &mut Session, parts: u8| {
            s.java_entity_data(&pcb::SetEntityData {
                entity_id: 7,
                items: soulshale_protocol::types::RawBytes(vec![16, 0, parts, 0xff]),
            });
        };
        let mut s = session();
        load(&s, &Texture::default_of(OTHER), "skin.default");
        // Both loads run already (asked for by another session).
        let (other, _rx) = tokio::sync::mpsc::channel(1);
        let now = soulshale_platform::time::now();
        let [cape, broken] = ["ef", "ff"].map(CapeTexture::named);
        for texture in [&cape, &broken] {
            assert!(s.shared.java_capes.request(texture, &other, now).is_none());
        }
        relist(&mut s, "ef");
        let player = Entity {
            kind: Kind::Player,
            uuid: OTHER,
            ..Entity::default()
        };
        s.world.as_mut().unwrap().entities.insert(7, player);
        sent(&mut s, &ids);

        let skins = |s: &mut Session| {
            let mut all = sent(s, &ids);
            all.retain(|(id, _)| *id == id::PLAYER_SKIN);
            all
        };
        parts(&mut s, 0x7f);
        assert_eq!(skins(&mut s), [], "still loading");
        s.shared
            .java_capes
            .finish(&cape, Some(&Arc::new(Cape::blank("ef"))));
        let event: Event = s.events_rx.as_mut().unwrap().try_recv().unwrap();
        s.event(event);
        assert_eq!(skins(&mut s), caped);
        parts(&mut s, 0x7f);
        assert_eq!(skins(&mut s), [], "shown already");
        parts(&mut s, 0x7e);
        assert_eq!(skins(&mut s), plain, "hidden by its player");
        parts(&mut s, 0x7f);
        assert_eq!(skins(&mut s), caped);

        relist(&mut s, "ff");
        s.shared.java_capes.finish(&broken, None);
        assert_eq!(skins(&mut s), []);
        relist(&mut s, "ef");
        assert_eq!(skins(&mut s), caped, "a new profile of a player in view");
        s.player_info_remove(&[OTHER]);
        s.remove_entities(&[7]);
        assert!(s.world.as_ref().unwrap().capes.is_empty());
    }
}
