//! The columns of a pattern, its settings and its file.

use soulshale_base::ChunkPos;
use soulshale_chunk::HeightmapKind;
use soulshale_world::area::ChunkArea;

use super::*;

const BIOMES: [&str; 4] = ["the_void", "plains", "desert", "jungle"];

fn biomes() -> Arc<[String]> {
    BIOMES.iter().map(|b| format!("minecraft:{b}")).collect()
}

/// Five blocks along X and three along Z, each its own column with its own biome beside the next.
const STRIPES: &str = r#"{
    "size": [5, 3],
    "offset": [2, -4],
    "columns": [
        {"biome": "plains", "layers": [{"block": "bedrock", "height": 1}, {"block": "dirt", "height": 14}, {"block": "stone", "height": 1}]},
        {"biome": "desert", "layers": [{"block": "oak_stairs[facing=east]", "height": 17}]},
        {"biome": "jungle", "layers": []},
        {"layers": [{"block": "sand", "height": 0}, {"block": "minecraft:water", "height": 40}]}
    ],
    "rows": [{"columns": [[1, 0], [1, 1], [1, 2], [2, 3]]}, {"repeat": 2, "columns": [[3, 3], [1, 1], [1, 0]]}]
}"#;

const DOCS: &str = include_str!("../../../../docs/plugins-worlds.md");

/// A seed, a position and the block of `[["stone",50],["andesite",30],["gravel",20]]` there.
const MIXED: [(i64, [i32; 3], &str); 6] = [
    (7, [0, 0, 0], "stone"),
    (7, [1, 0, 0], "stone"),
    (7, [0, 8, 0], "andesite"),
    (7, [-1, -53, -1], "gravel"),
    (7, [29_999_999, 200, -29_999_999], "stone"),
    (-3, [100, 64, -250], "gravel"),
];

/// [`STRIPES`] read by hand: the column at a block of the cell.
const CELL: [[usize; 5]; 3] = [[0, 1, 2, 3, 3], [3, 3, 3, 1, 0], [3, 3, 3, 1, 0]];

/// The block `y` rows above the bottom of the world in a column of [`STRIPES`].
fn block_of(column: usize, y: i32) -> &'static str {
    match (column, y) {
        (0, 0) => "bedrock",
        (0, 1..=14) => "dirt",
        (0, 15) => "stone",
        (1, 0..=16) => "oak_stairs[facing=east]",
        (3, 0..=39) => "water",
        _ => "air",
    }
}

fn world() -> WorldInfo {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    WorldInfo {
        dimension: "minecraft:plots".to_owned(),
        dir: std::path::PathBuf::new(),
        min_y: -64,
        height: 384,
        seed: 7,
        has_sky_light: true,
        biomes: biomes(),
        default_biome: 1,
        air: 0,
    }
}

fn generated(raw: &str, pos: ChunkPos) -> ProtoChunk {
    let pattern = Arc::new(Pattern::parse(raw, &biomes()).unwrap());
    let generator = Provider(pattern).create(&world()).unwrap();
    let apart = Apart {
        seed: Some(1),
        structures: true,
        plugin: "plots",
        populators: soulshale_chunk::slots::ApartPopulators::None,
        own: None,
    };
    let mut area = ChunkArea::new(generator.detached(&apart).unwrap(), pos, (1, 1));
    while !area.finished() {
        area.advance().unwrap();
    }
    area.chunk(pos).unwrap().clone()
}

/// The place of the block in a cell, without `rem_euclid`.
fn inner(block: i32, offset: i32, size: i32) -> usize {
    let from = i64::from(block) - i64::from(offset);
    let mut rest = from % i64::from(size);
    if rest < 0 {
        rest += i64::from(size);
    }
    usize::try_from(rest).unwrap()
}

/// Blocks, biome and height of every column, also where 16 does not divide the cell, at negative
/// positions and at both ends of the world.
#[test]
fn every_column_is_the_one_of_the_description() {
    for (x, z) in [
        (0, 0),
        (-1, -1),
        (-1, 0),
        (3, -7),
        (1_874_999, -1_875_000),
        (-1_875_000, 1_874_999),
    ] {
        let proto = generated(STRIPES, ChunkPos::new(x, z));
        for (inner_z, inner_x) in (0..16).flat_map(|z| (0..16).map(move |x| (z, x))) {
            let (block_x, block_z) = (x * 16 + inner_x, z * 16 + inner_z);
            let column = CELL[inner(block_z, -4, 3)][inner(block_x, 2, 5)];
            let (at_x, at_z) = (inner_x.cast_unsigned(), inner_z.cast_unsigned());
            for y in 0..384 {
                let expected = parse_state(block_of(column, y)).unwrap().0;
                let found = proto.chunk.block(at_x, y - 64, at_z);
                assert_eq!(found, Some(expected), "{block_x} {y} {block_z}");
            }
            let biome = [1, 2, 3, 1][column];
            for section in [0, 1, 23] {
                let biomes = proto.chunk.sections()[section].biomes();
                for y in [0, 7, 15] {
                    let found = biomes.get_at(at_x, y, at_z);
                    assert_eq!(found, biome, "biome at {block_x} {block_z}");
                }
            }
            let heights = proto.chunk.heightmaps();
            let top = heights.get(HeightmapKind::WorldSurface).unwrap();
            let height = [16, 17, 0, 40][column];
            assert_eq!(top.get(at_x, at_z), height, "{block_x} {block_z}");
        }
        assert!(proto.noise_biomes.is_none(), "nothing blurs the biomes");
    }
}

/// The example of the documentation: plots of 32 by 32 blocks beside roads of 7.
#[test]
fn plots_lie_between_roads() {
    let (_, example) = DOCS.split_once("```json\n{\n  \"size\": [39, 39]").unwrap();
    let (example, _) = example.split_once("```").unwrap();
    let example = format!("{{\"size\": [39, 39]{example}");
    let top = |x: i32, z: i32| {
        let proto = generated(&example, ChunkPos::new(x >> 4, z >> 4));
        let (x, z) = ((x & 15).cast_unsigned(), (z & 15).cast_unsigned());
        let state = proto.chunk.block(x, -1, z).unwrap();
        soulshale_data::block::BlockState(state).block().name()
    };
    for (x, z, block) in [
        (0, 0, "minecraft:stone_bricks"),
        (6, 38, "minecraft:stone_bricks"),
        (7, 7, "minecraft:grass_block"),
        (38, 38, "minecraft:grass_block"),
        (39, 38, "minecraft:stone_bricks"),
        (-1, -1, "minecraft:grass_block"),
        (-33, -1, "minecraft:stone_bricks"),
    ] {
        assert_eq!(top(x, z), block, "{x} {z}");
    }
}

#[test]
fn every_mistake_is_told() {
    let columns = r#"[{"layers":[{"block":"stone","height":1}]}]"#;
    let with = |size: &str, columns: &str, rows: &str| {
        format!(r#"{{"size":{size},"columns":{columns},"rows":{rows}}}"#)
    };
    let layer = |layer: &str| {
        let columns = format!(r#"[{{"layers":[{layer}]}}]"#);
        with("[1,1]", &columns, r#"[{"columns":[[1,0]]}]"#)
    };
    let rows = |size: &str, rows: &str| with(size, columns, rows);
    let many = vec![r#"{"layers":[]}"#; 65_537].join(",");
    for (raw, why) in [
        (String::new(), "needs a description"),
        ("[]".into(), "invalid"),
        ("{}".into(), "missing field `size`"),
        ("{".into(), "EOF"),
        (" ".repeat(MAX_OWN) + "{}", "longer than"),
        (
            rows("[1,1]", r#"[{"columns":[[1,0]]}],"seed":1"#),
            "unknown field `seed`",
        ),
        (rows("[0,1]", "[]"), "1 to 1024"),
        (rows("[1,1025]", "[]"), "1 to 1024"),
        (rows("[1.5,1]", "[]"), "invalid type"),
        (rows("[-1,1]", "[]"), "invalid value"),
        (rows("[1]", "[]"), "invalid length"),
        (rows("[1,1]", "[]"), "the rows make 0 blocks, the size is 1"),
        (
            rows("[1,1]", r#"[{"repeat":2,"columns":[[1,0]]}]"#),
            "more than 1 blocks",
        ),
        (
            rows("[1,1]", r#"[{"repeat":0,"columns":[[1,0]]}]"#),
            "repeat is 0",
        ),
        (
            rows("[2,1]", r#"[{"columns":[[1,0]]}]"#),
            "make 1 blocks, the size is 2",
        ),
        (
            rows("[2,1]", r#"[{"columns":[[3,0]]}]"#),
            "make 3 blocks, the size is 2",
        ),
        (
            rows("[2,1]", r#"[{"columns":[[4294967295,0]]}]"#),
            "more than 1024 blocks",
        ),
        (
            rows("[1,1]", r#"[{"columns":[[1,0],[0,0]]}]"#),
            "0 blocks of column 0",
        ),
        (
            rows("[1,1]", r#"[{"columns":[[1,1]]}]"#),
            "there is no column 1",
        ),
        (rows("[1,1]", r#"[{"columns":[[1,-1]]}]"#), "invalid value"),
        (
            with("[1,1]", &format!("[{many}]"), "[]"),
            "more than 65536 columns",
        ),
        (
            with("[1,1]", r#"[{"biome":"nowhere","layers":[]}]"#, "[]"),
            "column 0: unknown biome",
        ),
        (
            layer(r#"{"block":"nothing","height":1}"#),
            "unknown block state",
        ),
        (
            layer(r#"{"block":"stone[axis=y]","height":1}"#),
            "unknown block state",
        ),
        (
            layer(r#"{"block":"oak_log[axis=w]","height":1}"#),
            "unknown block state",
        ),
        (layer(r#"{"block":"chest","height":1}"#), "a block entity"),
        (
            layer(r#"{"block":"command_block","height":1}"#),
            "a block entity",
        ),
        (layer(r#"{"block":"stone","height":-1}"#), "invalid value"),
        (layer(r#"{"block":"stone"}"#), "missing field `height`"),
        (layer(r#"{"height":1}"#), "either a block or a mix"),
        (
            layer(r#"{"block":"stone","mix":[["stone",1]],"height":1}"#),
            "either a block or a mix",
        ),
        (
            layer(r#"{"block":"stone","seed":1,"height":1}"#),
            "a seed without a mix",
        ),
        (
            layer(r#"{"mix":[],"height":1}"#),
            "have to make 1 to 1000000",
        ),
        (
            layer(r#"{"mix":[["stone",4294967295],["dirt",2]],"height":1}"#),
            "have to make 1 to 1000000",
        ),
        (
            layer(r#"{"mix":[["stone",1],["dirt",0]],"height":1}"#),
            "the weight of \"dirt\" is 0",
        ),
        (
            layer(r#"{"mix":[["stone",1],["nothing",1]],"height":1}"#),
            "unknown block state",
        ),
        (
            layer(r#"{"mix":[["stone",1],["chest",1]],"height":1}"#),
            "a block entity",
        ),
        (
            layer(r#"{"block":"stone","height":4000},{"block":"dirt","height":65}"#),
            "more than 4064 blocks high",
        ),
    ] {
        let start: String = raw.chars().take(200).collect();
        let error = Pattern::parse(&raw, &biomes()).expect_err(&start);
        assert!(error.starts_with("generator-settings: "), "{error}");
        assert!(error.contains(why), "{start}: {error}");
        assert!(error.chars().count() <= 301, "{error}");
    }
    let highest = layer(r#"{"block":"stone","height":4064}"#);
    assert!(Pattern::parse(&highest, &biomes()).is_ok());
}

/// The values of the documentation, made with another implementation of the hash. They must never
/// change: worlds would get a border.
#[test]
fn a_mixture_is_the_documented_one() {
    let blocks = r#"[["stone",50],["andesite",30],["gravel",20]]"#;
    for (seed, [x, y, z], block) in MIXED {
        let raw = format!(
            r#"{{"size":[1,1],"columns":[{{"layers":[{{"block":"dirt","height":1}},{{"mix":{blocks},"seed":{seed},"height":90}},{{"mix":{blocks},"seed":{seed},"height":293}}]}}],"rows":[{{"columns":[[1,0]]}}]}}"#
        );
        let proto = generated(&raw, ChunkPos::new(x >> 4, z >> 4));
        let (at_x, at_z) = ((x & 15).cast_unsigned(), (z & 15).cast_unsigned());
        let state = proto.chunk.block(at_x, y, at_z).unwrap();
        let found = soulshale_data::block::BlockState(state).block().name();
        assert_eq!(found, format!("minecraft:{block}"), "{seed} {x} {y} {z}");
        let docs = format!("| {seed} | {x}, {y}, {z} | `{block}` |");
        assert!(DOCS.contains(&docs), "not in the documentation: {docs}");
    }
}

/// The weights hold over many blocks, and blocks below and beside a mixture stay as they are.
#[test]
fn a_mixture_follows_its_weights() {
    let raw = r#"{"size":[2,1],"columns":[
        {"layers":[{"block":"dirt","height":3},{"mix":[["stone",3],["oak_log[axis=x]",1]],"height":70}]},
        {"layers":[{"block":"sand","height":20}]}],"rows":[{"columns":[[1,0],[1,1]]}]}"#;
    let mut logs = 0;
    let log = parse_state("oak_log[axis=x]").unwrap().0;
    let of = |name: &str| parse_state(name).unwrap().0;
    for chunk in -4..4 {
        let proto = generated(raw, ChunkPos::new(chunk, -chunk));
        for (x, z) in (0..16).flat_map(|x| (0..16).map(move |z| (x, z))) {
            for y in 0..80 {
                let found = proto.chunk.block(x, y - 64, z).unwrap();
                match (x % 2, y) {
                    (0, 0..=2) => assert_eq!(found, of("dirt")),
                    (0, 3..=72) if found == log => logs += 1,
                    (0, 3..=72) => assert_eq!(found, of("stone")),
                    (1, 0..=19) => assert_eq!(found, of("sand")),
                    _ => assert_eq!(found, 0),
                }
            }
        }
    }
    let all = 8 * 128 * 70;
    assert!(
        (all * 24 / 100..all * 26 / 100).contains(&logs),
        "{logs} of {all}"
    );
}

/// A file that changed in any way is refused, and nothing is written.
#[test]
fn a_damaged_file_is_never_a_pattern() {
    let dir = std::env::temp_dir().join(format!("soulshale-pattern-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    save(&dir, STRIPES).unwrap();
    let kept = load(&dir, &biomes()).unwrap();
    assert_eq!(*kept, Pattern::parse(STRIPES, &biomes()).unwrap());
    let path = dir.join(FILE);
    let whole = std::fs::read(&path).unwrap();
    // The ten bytes of the header have a time and a system nobody reads.
    for at in (10..whole.len()).step_by(7).chain([whole.len() - 1]) {
        let mut bytes = whole.clone();
        bytes[at] ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        let error = load(&dir, &biomes()).unwrap_err();
        assert!(error.contains(FILE), "byte {at}: {error}");
    }
    for len in [0, 9, whole.len() / 2, whole.len() - 1] {
        std::fs::write(&path, &whole[..len]).unwrap();
        assert!(load(&dir, &biomes()).is_err(), "{len} bytes");
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    std::fs::remove_file(&path).unwrap();
    let error = load(&dir, &biomes()).unwrap_err();
    assert!(error.contains("missing"), "{error}");
    std::fs::remove_dir_all(&dir).unwrap();
}
