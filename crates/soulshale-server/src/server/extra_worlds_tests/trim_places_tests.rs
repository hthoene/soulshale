//! The places a trim leaves alone (`trim.places`, `begin_places`): the spawn of every world and the
//! places of players who are offline.

use std::sync::mpsc::channel;

use soulshale_abi::trim::{TrimArea, trim_keep};
use soulshale_base::ChunkPos;
use soulshale_nbt::{Compound, List, Tag};
use soulshale_plugin_bridge::{PlacesRect, TrimPorts, TrimTo};
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_plugin_host::TrimPlaces;
use soulshale_plugin_host::api::{ChunksWrite, WorldsRead, WorldsWrite};

use super::chosen_chunks::{EDITOR, HOME, aside, let_go};
use super::*;

/// Where each world gets its spawn; the chunk `FREE` of the same region is no place of anybody.
const SPAWN: ChunkPos = ChunkPos::new(40, 40);
const FREE: ChunkPos = ChunkPos::new(60, 60);
const BED: [i32; 3] = [-800, 64, 1600];
const LAST: [f64; 3] = [900.5, 70.0, -300.5];

type Area = (i32, i32, i32, u32);

fn sorted(areas: &[TrimArea]) -> Vec<Area> {
    let mut out: Vec<Area> = areas.iter().map(|a| (a.x, a.z, a.radius, a.keep)).collect();
    out.sort_unstable();
    out
}

/// A player who is offline: the bed in `dimension`, the last position there too.
fn offline_player(dir: &Path, uuid: &str, dimension: &str) {
    let mut bed = Compound::new();
    bed.insert("dimension", Tag::String(dimension.into()));
    bed.insert("pos", Tag::IntArray(BED.to_vec()));
    let mut player = Compound::new();
    player.insert("Dimension", Tag::String(dimension.into()));
    player.insert(
        "Pos",
        Tag::List(List(LAST.iter().map(|&v| Tag::Double(v)).collect())),
    );
    player.insert("respawn", Tag::Compound(bed));
    let folder = dir.join("world/players/data");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join(format!("{uuid}.dat"));
    soulshale_storage::files::write_gzip_nbt(&file, &player, false).unwrap();
}

/// What `begin_places` answers.
fn begun(server: &mut Server, world: WorldId, rect: PlacesRect) -> Vec<TrimArea> {
    answered(server, world, rect).areas
}

fn answered(server: &mut Server, world: WorldId, rect: PlacesRect) -> TrimPlaces {
    let (tx, rx) = channel();
    let reply = Box::new(move |places| tx.send(places).unwrap_or_default());
    let frame = Arc::clone(server.frame());
    (frame.begin_places(EDITOR, world, rect, 2, 3, reply)).expect("the job waits");
    let deadline = Instant::now() + WAIT;
    loop {
        if let Ok(places) = rx.try_recv() {
            return places.expect("the places");
        }
        assert!(Instant::now() < deadline, "the places come");
        server.step_once();
    }
}

/// Sets the spawn of a world (`worlds.set_spawn`) and saves its chunk and a free one.
fn prepare(server: &mut Server, world: WorldId) {
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    let mut handle = None;
    worlds.with_world(u32::from(world.0), &mut |w| {
        let of = w.handle();
        let mut to = WorldsRead::spawn(w, of).unwrap();
        (to.pos.x, to.pos.y, to.pos.z) = (648.0, 100.0, 648.0);
        WorldsWrite::set_spawn(w, of, &to).unwrap();
        for pos in [SPAWN, FREE] {
            ChunksWrite::load(w, of, pos.x, pos.z).unwrap();
        }
        handle = Some(of);
        status::OK
    });
    worlds.save_now(handle.unwrap(), true).unwrap();
    drop(worlds);
    let_go(server, world, &[SPAWN, FREE]);
}

/// The stored chunks of the region of [`SPAWN`].
fn stored(server: &mut Server, world: WorldId) -> Vec<ChunkPos> {
    aside(server, move |trim| {
        let chunks = trim.scan_region(world, (1, 1), i64::MAX).unwrap();
        chunks.iter().map(|c| ChunkPos::new(c.x, c.z)).collect()
    })
}

/// Removes every stored chunk of the region that is in no area, as a trim does.
fn trim(server: &mut Server, world: WorldId, areas: &[TrimArea]) {
    let kept = |c: &ChunkPos| {
        let near = |a: &TrimArea| (a.x - c.x).abs().max((a.z - c.z).abs()) <= a.radius;
        areas.iter().any(near)
    };
    let chunks: Vec<ChunkPos> = (stored(server, world).into_iter())
        .filter(|c| !kept(c))
        .collect();
    let (tx, rx) = channel();
    let reply = Box::new(move |end| tx.send(end).unwrap_or_default());
    let to = TrimTo::New(serde_json::json!({}));
    (server
        .frame()
        .begin_remove_chosen(EDITOR, world, to, chunks, reply))
    .unwrap();
    let deadline = Instant::now() + WAIT;
    while rx.try_recv().is_err() {
        assert!(Instant::now() < deadline, "the trim ends");
        server.step_once();
    }
}

/// The spawn of the main world after a move, that a plugin gave the Nether and that of an extra world
/// are named beside the places of offline players, the same without a wait, and a trim that keeps to
/// them leaves the chunks there.
#[test]
fn a_trim_leaves_the_spawn_of_every_world() {
    let (dir, mut server) = start("trim-places", "");
    crate::operator::trim::start(&server);
    server.set_pause_when_empty(0);
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    let arena = worlds.open_world(&arena_void_creator(), true).unwrap();
    drop(worlds);
    let arena = WorldId(u16::try_from(arena).unwrap());
    for (number, world) in [HOME, WorldId(1), arena].into_iter().enumerate() {
        let name = server.frame().dimension_of(world).unwrap();
        offline_player(
            &dir,
            &format!("00000000-0000-0000-0000-00000000000{number}"),
            &name,
        );
        prepare(&mut server, world);

        let places = aside(&mut server, move |trim| trim.places(world, 2, 3)).unwrap();
        let mut expected = vec![
            (40, 40, 3, trim_keep::SPAWN),
            (-50, 100, 2, trim_keep::PROTECTED),
            (56, -19, 2, trim_keep::PROTECTED),
        ];
        expected.sort_unstable();
        assert_eq!(sorted(&places), expected, "{name}");
        let whole = begun(&mut server, world, PlacesRect::WORLD);
        assert_eq!(sorted(&whole), expected, "{name}");
        // The bed is outside, the last chunk around it is the corner.
        let mut rect = PlacesRect {
            min: ChunkPos::new(-48, 102),
            max: ChunkPos::new(36, 120),
        };
        let bed = [(-50, 100, 2, trim_keep::PROTECTED)];
        assert_eq!(sorted(&begun(&mut server, world, rect)), bed, "{name}");
        rect.min.x += 1;
        assert_eq!(sorted(&begun(&mut server, world, rect)), [], "{name}");

        let before = stored(&mut server, world);
        assert!(before.contains(&SPAWN) && before.contains(&FREE), "{name}");
        trim(&mut server, world, &places);
        let after = stored(&mut server, world);
        assert!(after.contains(&SPAWN), "{name}: the spawn stays");
        assert!(!after.contains(&FREE), "{name}: the rest goes");
    }
    // Two files that cannot be read are counted, wherever one asks, and hide nobody else's places. Of
    // a player whose file was being replaced in a crash the older one counts.
    let folder = dir.join("world/players/data");
    let file = |number: u8, end: &str| {
        folder.join(format!("00000000-0000-0000-0000-00000000000{number}.{end}"))
    };
    fs::write(file(7, "dat"), b"no player").unwrap();
    fs::write(file(8, "dat"), b"").unwrap();
    fs::rename(file(0, "dat"), file(0, "dat_old")).unwrap();
    let whole = answered(&mut server, HOME, PlacesRect::WORLD);
    assert_eq!((whole.unread_players, whole.areas.len()), (2, 3));
    let far = PlacesRect {
        min: ChunkPos::new(500, 500),
        max: ChunkPos::new(500, 500),
    };
    let far = answered(&mut server, HOME, far);
    assert_eq!((far.unread_players, far.areas.len()), (2, 0));

    // The server's spawn in another world is a place beside that world's own one.
    server.run_console_command("execute in minecraft:the_nether run setworldspawn 16 70 -16");
    server.step_once();
    let spawns = |server: &mut Server| {
        let mut places = sorted(&begun(server, WorldId(1), PlacesRect::WORLD));
        places.retain(|a| a.3 == trim_keep::SPAWN);
        places
    };
    let expected = [(1, -1, 3, trim_keep::SPAWN), (40, 40, 3, trim_keep::SPAWN)];
    assert_eq!(spawns(&mut server), expected);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
