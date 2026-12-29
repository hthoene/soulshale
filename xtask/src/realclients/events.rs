//! The "events" step of the session: the common events of a normal game the other steps do not
//! cause (explosions, particles, mobs, effects, boss bar, scoreboard, containers, a trade,
//! maps, books, signs, vehicles, the world border, ...), one group after the other next to the
//! client. The commands are the server's own version's, so only Soulshale plays it. After every
//! group the client must still be online with no new error in its log. [`super::more`] adds
//! another player, what the client asks for and what only plugins send. Not covered: the values
//! of the debug renderers (`debug/*`), which only a developer's client subscribes to, and the
//! screens of game test blocks.

use std::fmt::Write as _;

use soulshale_data::registry::Registry;

use super::{PITCH_AHEAD, PLATFORM_Y, Session, sleep_ms};
use crate::Result;

/// Entity types `/summon` refuses.
const NOT_SUMMONED: &[&str] = &["minecraft:player", "minecraft:fishing_bobber"];

/// Mobs summoned at once.
const BATCH: usize = 24;

/// The packets the groups must bring to the client, where its version knows them. The client
/// parity run fails when one is missing: a group that has no effect would check nothing.
pub(crate) const PACKETS: &[&str] = &[
    "add_entity",
    "block_entity_data",
    "block_event",
    "boss_event",
    "clear_titles",
    "container_close",
    "container_set_data",
    "cooldown",
    "damage_event",
    "disguised_chat",
    "explode",
    "game_event",
    "horse_screen_open",
    "initialize_border",
    "level_event",
    "level_particles",
    "map_item_data",
    "merchant_offers",
    "open_book",
    "open_screen",
    "open_sign_editor",
    "player_look_at",
    "player_rotation",
    "recipe_book_add",
    "recipe_book_remove",
    "remove_mob_effect",
    "respawn",
    "set_action_bar_text",
    "set_border_center",
    "set_border_lerp_size",
    "set_border_size",
    "set_border_warning_delay",
    "set_border_warning_distance",
    "set_camera",
    "set_default_spawn_position",
    "set_display_objective",
    "set_entity_link",
    "set_equipment",
    "set_experience",
    "set_objective",
    "set_passengers",
    "set_player_team",
    "set_score",
    "set_subtitle_text",
    "set_time",
    "set_title_text",
    "set_titles_animation",
    "show_dialog",
    "sound",
    "sound_entity",
    "stop_sound",
    "system_chat",
    "take_item_entity",
    "ticking_state",
    "update_advancements",
    "update_attributes",
    "update_mob_effect",
    "update_recipes",
    "waypoint",
];

/// Blocks whose screen a right click opens; the block is removed again, which closes it.
const SCREENS: &[&str] = &[
    "crafting_table",
    "furnace[facing=north,lit=true]{lit_time_remaining:200s,lit_total_time:200s}",
    "blast_furnace[facing=north]",
    "smoker[facing=north]",
    "brewing_stand{Fuel:20b}",
    "enchanting_table",
    "anvil",
    "beacon",
    "stonecutter[facing=north]",
    "loom[facing=north]",
    "cartography_table",
    "grindstone[face=floor,facing=north]",
    "smithing_table",
    "hopper",
    "dispenser[facing=north]",
    "crafter[orientation=north_up]",
    "shulker_box[facing=up]",
    "barrel[facing=north]{Items:[{Slot:0b,id:\"stone\",count:3}]}",
    "lectern[facing=north,has_book=true]{Book:{id:\"written_book\",count:1,components:\
     {written_book_content:{title:\"a\",author:\"b\",pages:[\"one\",\"two\"]}}},Page:0}",
];

/// Items with the components players see most, for the inventory of the client.
const ITEMS: &[&str] = &[
    "diamond_sword[enchantments={sharpness:5,looting:3},damage=100,custom_name={text:\"Sword\",\
     color:\"gold\"},lore=[\"one\",{text:\"two\",italic:false}]]",
    "enchanted_book[stored_enchantments={mending:1}]",
    "potion[potion_contents={potion:\"swiftness\"}]",
    "splash_potion[potion_contents={custom_color:255,custom_effects:[{id:\"speed\",duration:200}]}]",
    "tipped_arrow[potion_contents={potion:\"poison\"}] 8",
    "firework_rocket[fireworks={flight_duration:2,explosions:[{shape:\"star\",colors:[I;255],\
     fade_colors:[I;65280],has_trail:true}]}] 3",
    "firework_star[firework_explosion={shape:\"creeper\",colors:[I;255]}]",
    "white_banner[banner_patterns=[{pattern:\"creeper\",color:\"red\"}]]",
    "shield[base_color=\"blue\",banner_patterns=[{pattern:\"cross\",color:\"red\"}]]",
    "leather_boots[dyed_color=255]",
    "iron_chestplate[trim={pattern:\"sentry\",material:\"gold\"}]",
    "player_head[profile={name:\"Player\",id:[I;1,2,3,4]}]",
    "bundle[bundle_contents=[{id:\"stone\",count:5},{id:\"apple\"}]]",
    "shulker_box[container=[{slot:0,item:{id:\"diamond\",count:2}}]]",
    "suspicious_stew[suspicious_stew_effects=[{id:\"blindness\",duration:100}]]",
    "crossbow[charged_projectiles=[{id:\"arrow\"}]]",
    "goat_horn[instrument=\"ponder_goat_horn\"]",
    "music_disc_cat",
    "writable_book[writable_book_content={pages:[\"draft\"]}]",
    "compass[lodestone_tracker={target:{dimension:\"overworld\",pos:[I;0,64,0]},tracked:false}]",
    "axolotl_bucket[bucket_entity_data={Variant:1}]",
    "decorated_pot[pot_decorations={front:{id:\"arms_up_pottery_sherd\"},back:{id:\"brick\"}}]",
    "golden_apple[food={nutrition:4,saturation:9.6,can_always_eat:true},consumable={}]",
    "diamond_pickaxe[unbreakable={},attribute_modifiers=[{type:\"attack_speed\",slot:\"mainhand\",\
     id:\"tour:speed\",amount:1,operation:\"add_value\"}]]",
    "stick[item_model=\"diamond\",max_stack_size=16,rarity=\"epic\",enchantment_glint_override=true,\
     tooltip_display={hidden_components:[\"lore\"]},custom_model_data={floats:[1.0f]}]",
];

/// The name a failure is reported with, what it plays and the packets it must bring to the
/// client (those of the groups here are in [`PACKETS`]).
pub(super) type Group = (
    &'static str,
    fn(&mut Session) -> Result<()>,
    &'static [&'static str],
);

const GROUPS: &[Group] = &[
    ("explosions", explosions, &[]),
    ("particles", particles, &[]),
    ("sounds and block events", sounds, &[]),
    ("mobs", mobs, &[]),
    ("equipment and vehicles", vehicles, &[]),
    ("effects and damage", effects, &[]),
    ("boss bar, scoreboard, teams", scoreboard, &[]),
    ("titles and chat", texts, &[]),
    ("items", items, &[]),
    ("containers", containers, &[]),
    ("villager and horse", trade, &[]),
    ("map, book, sign, pearl", hand, &[]),
    ("world border, time, weather", world, &[]),
    ("advancements, recipes, reload", progress, &[]),
    ("camera, rotation, dialog, waypoint", view, &[]),
    ("the End", the_end, &[]),
];

/// Which groups of the "events" step a client plays.
#[derive(Debug, Clone, Default)]
pub(crate) struct Selection {
    /// Only these, and no other step of the session (empty: everything).
    pub(crate) only: Vec<String>,
    /// Not these.
    pub(crate) skipped: Vec<&'static str>,
}

/// Nights in which every version plays every group once.
const NIGHTS: u64 = 3;

impl Selection {
    /// Everything but the rare groups, which the version at `index` of the run plays only every
    /// [`NIGHTS`]th day: the nightly run has an hour for all versions.
    pub(crate) fn of_today(index: usize) -> Self {
        let day = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |t| t.as_secs() / 86400);
        let turn = day.wrapping_add(u64::try_from(index).unwrap_or(0)) % NIGHTS == 0;
        Self {
            only: Vec::new(),
            skipped: if turn {
                Vec::new()
            } else {
                super::more::RARE.to_vec()
            },
        }
    }

    fn groups(&self) -> impl Iterator<Item = &'static Group> {
        GROUPS.iter().chain(super::more::GROUPS).filter(|g| {
            (self.only.is_empty() || self.only.iter().any(|o| o == g.0))
                && !self.skipped.contains(&g.0)
        })
    }

    /// The packets the groups must bring to the client.
    pub(crate) fn packets(&self) -> Vec<&'static str> {
        let all: &[&str] = if self.only.is_empty() { PACKETS } else { &[] };
        self.groups()
            .flat_map(|g| g.2)
            .chain(all)
            .copied()
            .collect()
    }
}

/// Only the groups `names` (separated by `;`), refused when one does not exist.
pub(crate) fn named(names: &str) -> Result<Vec<String>> {
    let only: Vec<String> = names.split(';').map(|n| n.trim().to_owned()).collect();
    let all: Vec<&str> = Selection::default().groups().map(|g| g.0).collect();
    match only.iter().find(|o| !all.contains(&o.as_str())) {
        None => Ok(only),
        Some(o) => Err(format!(
            "no group `{o}` in the \"events\" step, only: {}",
            all.join("; ")
        )),
    }
}

impl Session {
    /// Plays every group; the error names the group the client did not survive.
    pub(super) fn events(&mut self) -> Result<String> {
        if !self.events {
            return Ok("not played: commands of the current version".to_owned());
        }
        let start = std::time::Instant::now();
        let mut times = String::new();
        let (x, n) = (self.x, self.name.clone());
        let mut failed = String::new();
        self.run(&[
            // Mobs stay (peaceful removes the hostile ones) and none spawn on their own.
            "difficulty easy".to_owned(),
            "gamerule spawn_mobs false".to_owned(),
            "gamerule mob_griefing false".to_owned(),
            format!("effect clear {n}"),
        ])?;
        for (group, play, _) in self.groups.clone().groups() {
            let before = self.client_log_lines().0.len();
            let began = start.elapsed().as_secs();
            self.run(&[
                format!("gamemode creative {n}"),
                format!("clear {n}"),
                format!(
                    "fill {} {} -10 {} {} 4 stone",
                    x - 3,
                    PLATFORM_Y - 1,
                    x + 3,
                    PLATFORM_Y - 1
                ),
                format!("tp {n} {x}.5 {PLATFORM_Y} -5.5 0 0"),
            ])?;
            let played = play(self);
            sleep_ms(500);
            self.screenshot(&format!("events-{}", group.replace([' ', ','], "-")));
            let _ = self.rcon(&format!("kill @e[tag=tour{x}]"));
            let _ = self.rcon(&format!(
                "fill {} {PLATFORM_Y} -10 {} {} 4 air",
                x - 3,
                x + 3,
                PLATFORM_Y + 4
            ));
            let _ = write!(
                times,
                ", {group} {}",
                start.elapsed().as_secs().saturating_sub(began)
            );
            if !self.online() {
                return Err(format!(
                    "{failed}{group}: the client lost the connection: {}",
                    self.disconnect_reason()
                ));
            }
            let errors = self.client_log_lines().0;
            if let Some(new) = errors.get(before..).filter(|e| !e.is_empty()) {
                let _ = writeln!(failed, "{group}: {}", new.join("\n"));
            }
            if let Err(e) = played {
                let _ = writeln!(failed, "{group}: {e}");
            }
        }
        if failed.is_empty() {
            Ok(format!("{} s{times}", start.elapsed().as_secs()))
        } else {
            Err(failed)
        }
    }

    /// Runs commands that must work; names every one the server refused.
    pub(super) fn run(&mut self, commands: &[String]) -> Result<()> {
        let mut refused = Vec::new();
        for c in commands {
            let out = self.rcon(c)?;
            let lower = out.to_lowercase();
            if [
                "<--[here]",
                "unable",
                "unknown",
                "invalid",
                "no entity",
                "no player",
                "not loaded",
            ]
            .iter()
            .any(|e| lower.contains(e))
            {
                refused.push(format!("`{c}`: {}", out.trim()));
            }
        }
        if refused.is_empty() {
            Ok(())
        } else {
            Err(refused.join("\n"))
        }
    }

    /// A right click on what stands two blocks ahead.
    fn use_ahead(&mut self) -> Result<()> {
        self.xdo(&["click", "3"])?;
        sleep_ms(700);
        Ok(())
    }
}

/// The names of a registry of the server's version.
fn names(registry: &str) -> Result<impl Iterator<Item = &'static str>> {
    let r = Registry::by_name(registry).ok_or(format!("no registry {registry}"))?;
    Ok((0..u16::try_from(r.len()).unwrap_or(u16::MAX)).filter_map(|i| r.name(i)))
}

fn explosions(s: &mut Session) -> Result<()> {
    let (x, y, n) = (s.x, PLATFORM_Y, s.name.clone());
    s.run(&[
        // Blocks around it, so that the packet carries block particles; survival, so that it
        // carries the knockback.
        format!("fill {} {y} 1 {} {} 2 oak_planks", x - 1, x + 1, y + 1),
        format!("effect give {n} resistance 10 4 true"),
        format!("gamemode survival {n}"),
        format!("summon tnt {x}.5 {y} 0.5 {{fuse:1}}"),
    ])?;
    sleep_ms(1000);
    s.run(&[
        format!("tp {n} {x}.5 {y} -5.5 0 0"),
        format!("summon creeper {x}.5 {y} 0.5 {{Fuse:1s,ignited:1b}}"),
        format!(
            "summon wind_charge {x}.5 {} 0.5 {{Motion:[0.0,-1.0,0.0]}}",
            y + 2
        ),
    ])?;
    sleep_ms(1000);
    s.run(&[format!("effect clear {n}")])
}

fn particles(s: &mut Session) -> Result<()> {
    let (x, y) = (s.x, PLATFORM_Y);
    let mut commands = Vec::new();
    for particle in names("minecraft:particle_type")? {
        let options = match particle.trim_start_matches("minecraft:") {
            "block" | "block_marker" | "falling_dust" | "dust_pillar" | "block_crumble" => {
                "{block_state:{Name:\"oak_log\",Properties:{axis:\"x\"}}}".to_owned()
            }
            "dust" => "{color:[1.0,0.5,0.0],scale:1.0}".to_owned(),
            "dust_color_transition" => {
                "{from_color:[1.0,0.0,0.0],to_color:[0.0,0.0,1.0],scale:1.0}".to_owned()
            }
            "entity_effect" | "tinted_leaves" | "flash" => "{color:[1.0,0.5,0.0,1.0]}".to_owned(),
            "effect" | "instant_effect" => "{color:[1.0,0.5,0.0],power:0.5}".to_owned(),
            "sculk_charge" => "{roll:0.5}".to_owned(),
            "shriek" => "{delay:2}".to_owned(),
            "item" => "{item:{id:\"diamond_sword\"}}".to_owned(),
            "vibration" => {
                format!("{{destination:{{type:\"block\",pos:[I;{x},{y},2]}},arrival_in_ticks:10}}")
            }
            "trail" => format!("{{target:[{x}.0,{y}.0,2.0],color:[1.0,0.0,0.0],duration:10}}"),
            "geyser" | "geyser_plume" => "{water_blocks:2}".to_owned(),
            "geyser_base" | "geyser_poof" => "{water_blocks:2,burst_impulse_base:0.5}".to_owned(),
            "current_down" => "{radius:0.5}".to_owned(),
            _ => String::new(),
        };
        commands.push(format!("particle {particle}{options} {x}.5 {} 0.5", y + 1));
    }
    s.run(&commands)
}

fn sounds(s: &mut Session) -> Result<()> {
    let (x, y, n) = (s.x, PLATFORM_Y, s.name.clone());
    s.run(&[
        format!("playsound entity.pig.ambient neutral {n} {x} {y} 0"),
        format!("playsound tour:own.sound master {n} {x} {y} 0 1 0.5"),
        format!("stopsound {n}"),
        format!("stopsound {n} master entity.pig.ambient"),
        // It sends the vibrations of what follows as particles.
        format!("setblock {} {y} 2 sculk_sensor", x + 1),
        format!("setblock {x} {y} 0 note_block"),
        format!("setblock {} {y} 0 redstone_block", x + 1),
        format!("setblock {} {y} 2 piston[facing=up]", x - 2),
        format!("setblock {} {y} 1 redstone_block", x - 2),
        format!("setblock {x} {y} 2 jukebox"),
        format!("setblock {x} {y} 1 hopper[facing=south]{{Items:[{{Slot:0b,id:\"music_disc_cat\",count:1}}]}}"),
        format!("setblock {} {y} 2 glass", x + 2),
        format!("setblock {} {y} 2 air destroy", x + 2),
    ])?;
    sleep_ms(1000);
    Ok(())
}

fn mobs(s: &mut Session) -> Result<()> {
    let (x, y) = (s.x, PLATFORM_Y);
    let all: Vec<&str> = names("minecraft:entity_type")?
        .filter(|e| !NOT_SUMMONED.contains(e))
        .collect();
    let mut refused = String::new();
    for batch in all.chunks(BATCH) {
        let summons: Vec<String> = batch
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let item = if *e == "minecraft:item" {
                    "Item:{id:\"stone\",count:1},"
                } else {
                    ""
                };
                format!(
                    "summon {e} {}.5 {y} {}.5 {{{item}NoAI:1b,NoGravity:1b,Tags:[\"tour{x}\"]}}",
                    x - 2 + i32::try_from(i % 5).unwrap_or(0),
                    i32::try_from(i / 5).unwrap_or(0) - 1
                )
            })
            .collect();
        if let Err(e) = s.run(&summons) {
            let _ = writeln!(refused, "{e}");
        }
        sleep_ms(500);
        let _ = s.rcon(&format!("kill @e[tag=tour{x}]"));
    }
    if refused.is_empty() {
        Ok(())
    } else {
        Err(refused)
    }
}

fn vehicles(s: &mut Session) -> Result<()> {
    let (x, y, n) = (s.x, PLATFORM_Y, s.name.clone());
    let tag = format!("NoAI:1b,Tags:[\"tour{x}\"]");
    s.run(&[
        format!(
            "summon zombie {x}.5 {y} 0.5 {{{tag},equipment:{{head:{{id:\"diamond_helmet\",\
             components:{{trim:{{pattern:\"sentry\",material:\"gold\"}}}}}},mainhand:{{id:\"bow\",\
             components:{{enchantments:{{power:5}}}}}},feet:{{id:\"leather_boots\"}}}}}}"
        ),
        format!(
            "summon armor_stand {}.5 {y} 0.5 {{{tag},ShowArms:1b,Pose:{{Head:[10f,20f,30f]}},\
             equipment:{{offhand:{{id:\"shield\"}}}}}}",
            x + 1
        ),
        format!(
            "summon item_frame {}.5 {y} 1.5 {{{tag},Facing:1b,Item:{{id:\"map\"}}}}",
            x + 2
        ),
        format!(
            "summon text_display {x}.5 {} 1.5 {{{tag},text:\"hello\"}}",
            y + 2
        ),
        format!("summon block_display {x}.5 {y} 2.5 {{{tag},block_state:{{Name:\"stone\"}}}}"),
        format!("summon item_display {x}.5 {y} 3.5 {{{tag},item:{{id:\"stone\",count:1}}}}"),
        format!(
            "summon chicken {}.5 {y} 0.5 {{{tag},Passengers:[{{id:\"zombie\",{tag}}}]}}",
            x - 1
        ),
        format!("setblock {} {y} 1 oak_fence", x - 2),
        format!(
            "summon pig {}.5 {y} 0.5 {{{tag},leash:[I;{},{y},1]}}",
            x - 2,
            x - 2
        ),
        format!("summon oak_boat {x}.5 {y} -3.5 {{Tags:[\"tour{x}\",\"boat{x}\"]}}"),
        format!("summon minecart {x}.5 {y} -2.5 {{Tags:[\"tour{x}\",\"cart{x}\"]}}"),
        format!("ride {n} mount @e[tag=boat{x},limit=1]"),
    ])?;
    sleep_ms(500);
    s.xdo(&["keydown", "w", "sleep", "0.3", "keyup", "w"])?;
    s.run(&[
        format!("ride {n} dismount"),
        format!("ride {n} mount @e[tag=cart{x},limit=1]"),
    ])?;
    sleep_ms(500);
    s.run(&[format!("ride {n} dismount")])
}

fn effects(s: &mut Session) -> Result<()> {
    let (x, y, n) = (s.x, PLATFORM_Y, s.name.clone());
    s.run(&[
        format!("gamemode survival {n}"),
        format!("effect give {n} instant_health 1 4"),
    ])?;
    let mut commands: Vec<String> = names("minecraft:mob_effect")?
        .filter(|e| {
            !["instant_damage", "wither", "poison", "levitation"]
                .iter()
                .any(|h| e.ends_with(h))
        })
        .map(|e| format!("effect give {n} {e} 5 1"))
        .collect();
    commands.extend([
        format!("effect clear {n} speed"),
        format!("effect clear {n}"),
        format!("summon zombie {x}.5 {y} 0.5 {{NoAI:1b,Tags:[\"tour{x}\"]}}"),
        format!("damage {n} 1 mob_attack by @e[tag=tour{x},limit=1]"),
        format!("attribute {n} max_health base set 30"),
        format!("attribute {n} scale base set 1.5"),
        format!("attribute {n} max_health base reset"),
        format!("attribute {n} scale base reset"),
        format!("experience add {n} 100 points"),
        format!("experience set {n} 0 levels"),
        format!("summon item {x}.5 {y} -5.5 {{Item:{{id:\"stone\",count:3}},PickupDelay:0s}}"),
        format!("summon experience_orb {x}.5 {y} -5.5 {{Value:5s}}"),
    ]);
    s.run(&commands)?;
    sleep_ms(1000);
    s.run(&[format!("effect give {n} instant_health 1 4")])
}

fn scoreboard(s: &mut Session) -> Result<()> {
    let (n, o) = (s.name.clone(), format!("tour{}", s.x));
    let mut commands = vec![
        format!("bossbar add tour:{o} {{text:\"Bar\",color:\"red\"}}"),
        format!("bossbar set tour:{o} players {n}"),
        format!("bossbar set tour:{o} value 50"),
        format!("bossbar set tour:{o} color blue"),
        format!("bossbar set tour:{o} style notched_10"),
        format!("bossbar set tour:{o} name \"Other\""),
        format!("bossbar remove tour:{o}"),
        format!("scoreboard objectives add {o} dummy {{text:\"Points\",color:\"gold\"}}"),
        format!("scoreboard objectives add {o}h health"),
        format!("scoreboard objectives setdisplay sidebar {o}"),
        format!("scoreboard objectives setdisplay list {o}h"),
        format!("scoreboard objectives setdisplay below_name {o}"),
        format!("scoreboard players set {n} {o} 5"),
        format!("scoreboard players set Someone {o} 7"),
        format!("scoreboard players display name Someone {o} \"Shown\""),
        format!("scoreboard players display numberformat Someone {o} fixed \"many\""),
        format!("scoreboard objectives modify {o} numberformat styled {{color:\"red\"}}"),
        format!("scoreboard objectives modify {o} rendertype hearts"),
        format!("scoreboard players reset Someone {o}"),
        format!("team add {o} \"Team\""),
        format!("team join {o} {n}"),
        format!("team modify {o} color aqua"),
        format!("team modify {o} prefix \"[T] \""),
        format!("team modify {o} suffix {{text:\"!\"}}"),
        format!("team modify {o} collisionRule never"),
        format!("team modify {o} nametagVisibility hideForOtherTeams"),
    ];
    commands.extend([
        format!("team leave {n}"),
        format!("team remove {o}"),
        "scoreboard objectives setdisplay sidebar".to_owned(),
        format!("scoreboard objectives remove {o}"),
        format!("scoreboard objectives remove {o}h"),
    ]);
    s.run(&commands)
}

fn texts(s: &mut Session) -> Result<()> {
    let n = s.name.clone();
    s.run(&[
        format!("title {n} times 5 20 5"),
        format!("title {n} subtitle {{text:\"below\",color:\"#ff8800\"}}"),
        format!("title {n} title \"Title\""),
        format!("title {n} actionbar [\"a\",{{keybind:\"key.jump\"}}]"),
        format!("title {n} clear"),
        format!("title {n} reset"),
        format!(
            "tellraw {n} [\"\",{{text:\"click\",click_event:{{action:\"run_command\",\
             command:\"/help\"}},hover_event:{{action:\"show_text\",value:\"hover\"}}}},\
             {{text:\"item\",hover_event:{{action:\"show_item\",id:\"diamond_sword\",count:1,\
             components:{{damage:5}}}}}},{{text:\"mob\",hover_event:{{action:\"show_entity\",\
             id:\"pig\",name:\"Pig\",uuid:[I;1,2,3,4]}}}},{{translate:\"block.minecraft.stone\"}},\
             {{selector:\"@a\"}},{{text:\"shadow\",shadow_color:[0.0,0.0,0.0,1.0]}},\
             {{text:\"url\",click_event:{{action:\"open_url\",url:\"https://example.com\"}}}}]"
        ),
        "say hello".to_owned(),
        "me waves".to_owned(),
        format!("msg {n} hello"),
    ])
}

fn items(s: &mut Session) -> Result<()> {
    let n = s.name.clone();
    let commands: Vec<String> = ITEMS
        .iter()
        .enumerate()
        .map(|(i, item)| format!("item replace entity {n} container.{i} with {item}"))
        .chain([
            format!("item replace entity {n} armor.chest with elytra"),
            format!("item replace entity {n} weapon.offhand with shield"),
        ])
        .collect();
    s.run(&commands)?;
    s.key("e")?;
    sleep_ms(700);
    s.key("Escape")
}

fn containers(s: &mut Session) -> Result<()> {
    let at = format!("{} {PLATFORM_Y} 2", s.x);
    s.look_ahead()?;
    for block in SCREENS {
        s.run(&[format!("setblock {at} {block}")])?;
        sleep_ms(100);
        s.xdo(&["click", "3"])?;
        sleep_ms(400);
        s.run(&[format!("setblock {at} air")])?;
        sleep_ms(100);
    }
    Ok(())
}

fn trade(s: &mut Session) -> Result<()> {
    let (x, y, n) = (s.x, PLATFORM_Y, s.name.clone());
    s.look_ahead()?;
    s.run(&[format!(
        "summon villager {x}.5 {y} 2.5 {{NoAI:1b,Tags:[\"tour{x}\"],VillagerData:{{type:\"plains\",\
         profession:\"librarian\",level:2}},Offers:{{Recipes:[{{buy:{{id:\"emerald\",count:5}},\
         buyB:{{id:\"book\",count:1}},sell:{{id:\"enchanted_book\",count:1,components:\
         {{stored_enchantments:{{mending:1}}}}}},maxUses:12}},{{buy:{{id:\"paper\",count:24}},\
         sell:{{id:\"emerald\",count:1}},maxUses:16}}]}}}}"
    )])?;
    sleep_ms(500);
    s.use_ahead()?;
    s.screenshot("events-trade");
    s.run(&[
        format!("kill @e[tag=tour{x}]"),
        format!(
            "summon horse {x}.5 {y} -3.5 {{NoAI:1b,Tame:1b,Tags:[\"tour{x}\"],equipment:\
             {{saddle:{{id:\"saddle\",count:1}},body:{{id:\"iron_horse_armor\",count:1}}}}}}"
        ),
        format!("ride {n} mount @e[tag=tour{x},limit=1,type=horse]"),
    ])?;
    sleep_ms(500);
    s.key("e")?;
    sleep_ms(700);
    s.screenshot("events-horse");
    s.run(&[
        format!("ride {n} dismount"),
        format!("kill @e[tag=tour{x},type=horse]"),
    ])
}

fn hand(s: &mut Session) -> Result<()> {
    let (x, y, n) = (s.x, PLATFORM_Y, s.name.clone());
    let sign = format!("{x} {y} 2");
    s.key("1")?;
    s.look_ahead()?;
    s.run(&[
        format!("setblock {sign} oak_sign[rotation=8]{{front_text:{{messages:[\"a\",\"b\",\"\",\"\"]}}}}"),
        format!(
            "data merge block {sign} {{front_text:{{color:\"red\",has_glowing_text:1b,messages:\
             [\"one\",{{text:\"two\",bold:true}},\"\",\"\"]}}}}"
        ),
    ])?;
    sleep_ms(300);
    s.use_ahead()?;
    s.screenshot("events-sign");
    s.run(&[
        format!("setblock {sign} air"),
        format!("item replace entity {n} hotbar.0 with map"),
    ])?;
    sleep_ms(500);
    s.use_ahead()?;
    s.run(&[format!(
        "item replace entity {n} hotbar.0 with written_book[written_book_content={{title:\"Title\",\
         author:\"Author\",pages:[\"one\",{{text:\"two\",color:\"red\"}}]}}]"
    )])?;
    sleep_ms(300);
    s.use_ahead()?;
    s.screenshot("events-book");
    s.key("Escape")?;
    s.run(&[format!("item replace entity {n} hotbar.0 with ender_pearl")])?;
    sleep_ms(300);
    s.use_ahead()
}

fn world(s: &mut Session) -> Result<()> {
    let (x, y) = (s.x, PLATFORM_Y);
    s.run(&[
        "worldborder center 10 10".to_owned(),
        "worldborder set 10000".to_owned(),
        "worldborder set 9000 10".to_owned(),
        "worldborder warning distance 6".to_owned(),
        "worldborder warning time 16".to_owned(),
        "time set noon".to_owned(),
        "weather thunder".to_owned(),
        format!("summon lightning_bolt {x}.5 {y} 2.5"),
        format!("setworldspawn {x} {y} 0"),
        "tick rate 20".to_owned(),
    ])?;
    sleep_ms(1000);
    s.run(&[
        "weather clear".to_owned(),
        "worldborder center 0 0".to_owned(),
        "worldborder set 59999968".to_owned(),
        "worldborder warning distance 5".to_owned(),
        "worldborder warning time 15".to_owned(),
    ])
}

fn progress(s: &mut Session) -> Result<()> {
    let n = s.name.clone();
    s.run(&[
        format!("advancement grant {n} everything"),
        format!("advancement revoke {n} everything"),
        format!("recipe give {n} *"),
        format!("recipe take {n} *"),
        "reload".to_owned(),
    ])?;
    sleep_ms(2000);
    Ok(())
}

fn view(s: &mut Session) -> Result<()> {
    let (x, y, n) = (s.x, PLATFORM_Y, s.name.clone());
    s.run(&[
        format!("rotate {n} 90 0"),
        format!("rotate {n} facing {x} {y} 2"),
        format!("tp {n} {x}.5 {y} -5.5 facing {x} {y} 2"),
        format!("summon armor_stand {x}.5 {y} 0.5 {{Tags:[\"tour{x}\"]}}"),
        format!("attribute @e[tag=tour{x},limit=1] waypoint_transmit_range base set 100"),
        format!("waypoint modify @e[tag=tour{x},limit=1] color red"),
        format!("gamemode spectator {n}"),
        format!("spectate @e[tag=tour{x},limit=1] {n}"),
    ])?;
    sleep_ms(500);
    s.run(&[
        format!("execute as {n} run spectate"),
        format!("gamemode creative {n}"),
        format!(
            "dialog show {n} {{type:\"notice\",title:\"Title\",body:[{{type:\"plain_message\",\
             contents:\"text\"}},{{type:\"item\",item:{{id:\"diamond\"}}}}],inputs:[{{type:\"text\",\
             key:\"a\",label:\"Name\"}},{{type:\"boolean\",key:\"b\",label:\"Yes\"}}]}}"
        ),
    ])?;
    sleep_ms(700);
    s.screenshot("events-dialog");
    s.run(&[format!("dialog clear {n}")])
}

fn the_end(s: &mut Session) -> Result<()> {
    let (x, n) = (s.x, s.name.clone());
    s.run(&[format!("execute in the_end run tp {n} {x}.5 200 0.5")])?;
    sleep_ms(3000);
    s.screenshot("events-end");
    s.run(&[format!(
        "execute in overworld run tp {n} {x}.5 {PLATFORM_Y} 0.5 0 {PITCH_AHEAD}"
    )])?;
    sleep_ms(2000);
    Ok(())
}
