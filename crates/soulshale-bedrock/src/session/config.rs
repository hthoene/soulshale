//! The Java configuration phase behind a Bedrock player (`ClientboundConfiguration`): known
//! packs, registries, tags and the switch to play. Bedrock has no configuration phase, so the
//! frontend answers for the client.

use std::sync::Arc;

use soulshale_protocol::packets::configuration::serverbound as csb;
use soulshale_protocol::packets::play::clientbound as pcb;
use soulshale_protocol::sets::ClientboundConfiguration;

use super::{JavaState, Session, reason_text};

impl Session {
    pub(super) fn java_configuration(&mut self, body: &[u8]) {
        match ClientboundConfiguration::decode(body) {
            Ok(ClientboundConfiguration::SelectKnownPacks(p)) => {
                self.java_send(&csb::SelectKnownPacks { packs: p.packs });
            }
            Ok(ClientboundConfiguration::KeepAlive(k)) => {
                self.java_send(&csb::KeepAlive { id: k.id });
            }
            Ok(ClientboundConfiguration::Ping(p)) => self.java_send(&csb::Pong { id: p.id }),
            Ok(ClientboundConfiguration::ResourcePackPush(p)) => {
                // Bedrock cannot use Java packs: report it loaded, so a required pack does not
                // kick the player.
                use soulshale_protocol::packets::common::ResourcePackAction as A;
                for action in [A::Accepted, A::SuccessfullyLoaded] {
                    self.java_send(&csb::ResourcePack { id: p.id, action });
                }
            }
            Ok(ClientboundConfiguration::CodeOfConduct(_)) => {
                self.java_send(&csb::AcceptCodeOfConduct);
            }
            Ok(ClientboundConfiguration::CookieRequest(c)) => {
                self.java_send(&csb::CookieResponse {
                    key: c.key,
                    payload: None,
                });
            }
            Ok(ClientboundConfiguration::RegistryData(r)) => {
                let names = r.entries.iter().map(|e| e.id.as_str().to_owned()).collect();
                match r.registry.as_str() {
                    "minecraft:worldgen/biome" => self.biome_names = names,
                    "minecraft:dimension_type" => self.dimension_types = names,
                    "minecraft:enchantment" => {
                        self.enchantments = self.enchantments.with_names(&names);
                    }
                    "minecraft:world_clock" => self.world_clocks = names,
                    "minecraft:banner_pattern" => self.banner_patterns = names,
                    "minecraft:chat_type" => {
                        use soulshale_protocol::chat::{FRAMED_CHAT_TYPE, RAW_CHAT_TYPE};
                        self.added_chat_types = [RAW_CHAT_TYPE, FRAMED_CHAT_TYPE].map(|name| {
                            let at = names.iter().position(|n| n == name)?;
                            i32::try_from(at).ok()
                        });
                    }
                    "minecraft:dialog" => {
                        self.dialogs = r
                            .entries
                            .iter()
                            .take(1024)
                            .map(|e| {
                                let tag = e.data.as_ref().and_then(|d| {
                                    let mut input = d.0.as_slice();
                                    let mut budget = soulshale_nbt::Budget::network();
                                    soulshale_nbt::read::read_network(&mut input, &mut budget)
                                        .ok()
                                        .flatten()
                                });
                                (e.id.as_str().to_owned(), tag)
                            })
                            .collect();
                    }
                    _ => {}
                }
            }
            Ok(ClientboundConfiguration::UpdateTags(t)) => self.java_tags_of(&t.registries),
            Ok(ClientboundConfiguration::ServerLinks(l)) => self.java_server_links(&l.links),
            Ok(ClientboundConfiguration::FinishConfiguration(_)) => {
                self.java_send(&csb::FinishConfiguration);
                self.java = JavaState::Play;
            }
            Ok(ClientboundConfiguration::Disconnect(d)) => {
                self.kick(&reason_text(&d.reason, &self.shared.config.language));
            }
            Ok(_) => {}
            Err(e) => self.kick(&format!("Bad server packet: {e}")),
        }
    }

    /// The loom's pattern lists (`LoomMenu.getSelectablePatterns`) from `update_tags`.
    fn banner_tags_from(
        &mut self,
        registries: &[soulshale_protocol::packets::common::RegistryTags],
    ) {
        if let Some(reg) = registries
            .iter()
            .find(|r| r.registry.as_str() == "minecraft:banner_pattern")
        {
            self.banner_tags = reg
                .tags
                .iter()
                .take(256)
                .map(|tag| (tag.name.as_str().to_owned(), tag.entries.0.clone()))
                .collect();
        }
    }

    /// `update_tags` in play (`/reload`).
    pub(super) fn java_tags(&mut self, t: &pcb::UpdateTags) {
        self.java_tags_of(&t.registries);
    }

    /// `update_tags`: the loom's lists and the tags of the item translation (one copy for all
    /// sessions with the same tags).
    fn java_tags_of(&mut self, registries: &[soulshale_protocol::packets::common::RegistryTags]) {
        self.banner_tags_from(registries);
        let Some(tags) = crate::items::Tags::from_update(registries) else {
            return;
        };
        let tags = {
            let mut cached = self
                .shared
                .tags
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match cached.upgrade() {
                Some(c) if *c == tags => c,
                _ => {
                    let t = Arc::new(tags);
                    *cached = Arc::downgrade(&t);
                    t
                }
            }
        };
        self.enchantments = self.enchantments.with_tags(tags);
    }

    /// `player_chat`: the unsigned content if there is one, else the signed text.
    pub(super) fn java_player_chat(&mut self, c: &pcb::PlayerChat) {
        let content = c
            .unsigned_content
            .as_ref()
            .map_or_else(|| c.content.clone(), |u| self.text(u));
        self.java_chat_line(&c.chat_type, &content);
    }

    /// A chat message: `<sender> content`, the content alone with the raw chat type, or with what
    /// plugins added around it with the framed one.
    pub(super) fn java_chat_line(
        &mut self,
        bound: &soulshale_protocol::chat::ChatTypeBound,
        content: &str,
    ) {
        let [raw, framed] = self.added_chat_types;
        let line = if Some(bound.chat_type) == raw {
            content.to_owned()
        } else if Some(bound.chat_type) == framed {
            let after = bound.target_name.as_ref().map(|t| self.text(t));
            let before = self.text(&bound.name);
            format!("{before}§r{content}§r{}", after.unwrap_or_default())
        } else {
            format!("<{}§r> {content}", self.text(&bound.name))
        };
        self.send(crate::packets::id::TEXT, &crate::packets::text_raw(&line));
    }
}
