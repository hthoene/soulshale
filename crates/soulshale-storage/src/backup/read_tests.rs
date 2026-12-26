use std::io;
use std::path::{Path, PathBuf};

use soulshale_platform::fs;

use super::{BackupSettings, Format, create_backup, list, read};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = soulshale_platform::env::temp_dir().join(format!(
        "soulshale-backup-read-{tag}-{}",
        soulshale_platform::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn seed_world(base: &Path) -> Vec<PathBuf> {
    let world = base.join("world");
    let nested = base.join("extra/dimensions/custom/arena");
    fs::create_dir_all(world.join("region")).expect("region dir");
    fs::create_dir_all(nested.join("region")).expect("nested dir");
    fs::write(world.join("level.dat"), b"0123456789abcdef").expect("level.dat");
    fs::write(world.join("region/r.0.0.mca"), b"region-payload-alpha").expect("r.0.0");
    fs::write(nested.join("level.dat"), b"nested-level-data").expect("nested level.dat");
    // Also create a sibling folder sharing a string prefix to verify segment matching.
    fs::create_dir_all(world.join("region2")).expect("region2 dir");
    fs::write(world.join("region2/note.txt"), b"wrong-prefix").expect("region2");
    vec![world, nested]
}

#[test]
fn read_incremental_zstd_plain_and_zip_backups() {
    let base = temp_dir("formats");
    let backup_dir = base.join("backups");
    let sources = seed_world(&base);
    let cases = [
        ("zstd", Format::Incremental, 3u8),
        ("plain", Format::Incremental, 0u8),
        ("zip", Format::Zip, 5u8),
    ];

    for (label, format, compression_level) in cases {
        let settings = BackupSettings {
            directory: backup_dir.clone(),
            keep: 0,
            compression_level,
            format,
        };
        let path = create_backup("world", Some(label), &base, &sources, &settings).expect("backup");
        let name = path.file_name().expect("file name").to_string_lossy();
        let resolved = read::resolve_by_name(&backup_dir, "world", &name).expect("resolve");
        assert_eq!(resolved.format, format);
        assert_eq!(resolved.label.as_deref(), Some(label));

        let roots = read::list_roots(&resolved.path).expect("roots");
        assert_eq!(roots.len(), 2, "{label}: {roots:?}");
        assert_eq!(roots[0].top, "extra/dimensions/custom/arena");
        assert_eq!(roots[1].top, "world");

        let all = read::list_files(&resolved.path, "").expect("all files");
        assert_eq!(all.len(), 4, "{label}: {all:?}");
        assert!(all.windows(2).all(|w| w[0].path < w[1].path));

        let region_only = read::list_files(&resolved.path, "world/region/").expect("prefix");
        assert_eq!(
            region_only
                .iter()
                .map(|f| f.path.as_str())
                .collect::<Vec<_>>(),
            vec!["world/region/r.0.0.mca"],
            "{label}: segment prefix must exclude world/region2"
        );

        let full = read::read_file_range(&resolved.path, "world/level.dat", 0, 100).expect("full");
        assert_eq!(full, b"0123456789abcdef", "{label}");
        let slice =
            read::read_file_range(&resolved.path, "world/level.dat", 4, 6).expect("range slice");
        assert_eq!(slice, b"456789", "{label}");
        let past_eof =
            read::read_file_range(&resolved.path, "world/level.dat", 99, 10).expect("past eof");
        assert!(past_eof.is_empty(), "{label}");
        let zero = read::read_file_range(&resolved.path, "world/level.dat", 2, 0).expect("zero");
        assert!(zero.is_empty(), "{label}");

        let missing = read::read_file_range(&resolved.path, "world/nope.dat", 0, 16)
            .expect_err("missing file");
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    }

    assert_eq!(list(&backup_dir, "world").len(), 3);
    assert!(list(&base.join("absent"), "world").is_empty());
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn read_rejects_traversal_bad_names_and_oversized_reads() {
    let base = temp_dir("reject");
    let backup_dir = base.join("backups");
    let sources = seed_world(&base);
    let settings = BackupSettings {
        directory: backup_dir.clone(),
        keep: 0,
        compression_level: 1,
        format: Format::Zip,
    };
    let path = create_backup("world", Some("flat"), &base, &sources[..1], &settings).expect("zip");

    for bad_id in [
        "../world-2026-12-01_00-00-00.zip",
        "other-2026-12-01_00-00-00.zip",
        "world/sub.zip",
        "bad\\name.zip",
    ] {
        let err = read::resolve_by_name(&backup_dir, "world", bad_id).expect_err(bad_id);
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{bad_id}");
    }
    let missing_id = read::resolve_by_name(&backup_dir, "world", "world-2026-01-01_00-00-00.zip")
        .expect_err("missing");
    assert_eq!(missing_id.kind(), io::ErrorKind::NotFound);

    for bad_prefix in ["../world", "/world", "world/../x", "world//region", "a\\b"] {
        let err = read::list_files(&path, bad_prefix).expect_err(bad_prefix);
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{bad_prefix}");
    }
    for bad_path in [
        "../secret",
        "/world/level.dat",
        "world/a/../level.dat",
        "other/file",
    ] {
        let err = read::read_file_range(&path, bad_path, 0, 16).expect_err(bad_path);
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{bad_path}");
    }
    let too_big = read::read_file_range(&path, "world/level.dat", 0, read::MAX_READ_BYTES + 1)
        .expect_err("oversized");
    assert_eq!(too_big.kind(), io::ErrorKind::InvalidInput);

    // Flat zip without soulshale-roots comment still lists its top folder as a root.
    let roots = read::list_roots(&path).expect("flat roots");
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].top, "world");
    assert_eq!(roots[0].rel, "world");

    // Windows drive letters, colons, NULs, and control chars are rejected.
    for bad in ["C:/x", "world/a:b", "world/a\0b", "world/a\nb"] {
        let err = read::read_file_range(&path, bad, 0, 8).expect_err(bad);
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
    }
    let dir_err = read::resolve_by_name(&base, "world", "world").expect_err("dir rejected");
    assert_eq!(dir_err.kind(), io::ErrorKind::InvalidInput);

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn read_rejects_crafted_zip_roots_corrupt_objects_and_skip_limit() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let base = temp_dir("crafted");
    let backup_dir = base.join("backups");
    fs::create_dir_all(&backup_dir).expect("backup dir");

    // Crafted zip with conflicting duplicate `top` entries in soulshale-roots.
    let dup_zip = backup_dir.join("world-2026-12-01_00-00-01.zip");
    {
        let mut zip = zip::ZipWriter::new(fs::File::create(&dup_zip).expect("create"));
        zip.start_file("a/file.txt", SimpleFileOptions::default())
            .expect("start");
        zip.write_all(b"hi").expect("write");
        zip.set_comment("soulshale-roots\na\tfirst\na\tsecond")
            .expect("comment");
        zip.finish().expect("finish");
    }
    let dup_err = read::list_roots(&dup_zip).expect_err("conflicting top");
    assert_eq!(dup_err.kind(), io::ErrorKind::InvalidData);

    // Crafted zip with traversal root and malformed line.
    let trav_zip = backup_dir.join("world-2026-12-01_00-00-02.zip");
    {
        let mut zip = zip::ZipWriter::new(fs::File::create(&trav_zip).expect("create"));
        zip.start_file("a/file.txt", SimpleFileOptions::default())
            .expect("start");
        zip.write_all(b"hi").expect("write");
        zip.set_comment("soulshale-roots\n../evil\tevil")
            .expect("comment");
        zip.finish().expect("finish");
    }
    let trav_err = read::list_roots(&trav_zip).expect_err("traversal root");
    assert_eq!(trav_err.kind(), io::ErrorKind::InvalidInput);

    let bad_zip = backup_dir.join("world-2026-12-01_00-00-03.zip");
    {
        let mut zip = zip::ZipWriter::new(fs::File::create(&bad_zip).expect("create"));
        zip.start_file("a/file.txt", SimpleFileOptions::default())
            .expect("start");
        zip.write_all(b"hi").expect("write");
        zip.set_comment("soulshale-roots\nno-tab-here")
            .expect("comment");
        zip.finish().expect("finish");
    }
    let bad_err = read::list_roots(&bad_zip).expect_err("malformed comment");
    assert_eq!(bad_err.kind(), io::ErrorKind::InvalidData);

    // Incremental manifest pointing to a truncated/corrupt zstd object and oversized skip offset.
    let hash = "aa".repeat(32);
    let obj_dir = backup_dir.join("objects/aa");
    fs::create_dir_all(&obj_dir).expect("obj dir");
    fs::write(obj_dir.join(format!("{hash}.zst")), b"not-zstd").expect("bad zst");
    let manifest = backup_dir.join("world-2026-12-01_00-00-04.manifest");
    fs::write(
        &manifest,
        format!(
            "soulshale-backup 1\ncreated 1\nsize 999999999\nadded 1 8\nroot world\tworld\nfile {hash} 999999999 1\tworld/big.bin\n"
        ),
    )
    .expect("manifest");
    let skip_err =
        read::read_file_range(&manifest, "world/big.bin", read::MAX_DECOMPRESS_SKIP + 1, 8)
            .expect_err("skip limit");
    assert_eq!(skip_err.kind(), io::ErrorKind::InvalidInput);
    assert!(read::read_file_range(&manifest, "world/big.bin", 0, 8).is_err());

    // Plain object truncated below declared size returns InvalidData on offset skip.
    let phash = "bb".repeat(32);
    let pobj_dir = backup_dir.join("objects/bb");
    fs::create_dir_all(&pobj_dir).expect("pobj dir");
    fs::write(pobj_dir.join(&phash), b"tiny").expect("tiny plain");
    let pmanifest = backup_dir.join("world-2026-12-01_00-00-05.manifest");
    fs::write(
        &pmanifest,
        format!(
            "soulshale-backup 1\ncreated 1\nsize 100\nadded 1 4\nroot world\tworld\nfile {phash} 100 1\tworld/trunc.bin\n"
        ),
    )
    .expect("pmanifest");
    let trunc_err =
        read::read_file_range(&pmanifest, "world/trunc.bin", 50, 8).expect_err("truncated plain");
    assert_eq!(trunc_err.kind(), io::ErrorKind::InvalidData);

    // Missing object returns NotFound.
    let mhash = "cc".repeat(32);
    let mmanifest = backup_dir.join("world-2026-12-01_00-00-06.manifest");
    fs::write(
        &mmanifest,
        format!(
            "soulshale-backup 1\ncreated 1\nsize 10\nadded 0 0\nroot world\tworld\nfile {mhash} 10 1\tworld/missing.bin\n"
        ),
    )
    .expect("mmanifest");
    let miss_err =
        read::read_file_range(&mmanifest, "world/missing.bin", 0, 8).expect_err("missing obj");
    assert_eq!(miss_err.kind(), io::ErrorKind::NotFound);

    let _ = fs::remove_dir_all(&base);
}

#[cfg(unix)]
#[test]
fn list_and_read_reject_symlinks() {
    use std::os::unix::fs::symlink;

    let base = temp_dir("symlinks");
    let backup_dir = base.join("backups");
    let sources = seed_world(&base);
    let settings = BackupSettings {
        directory: backup_dir.clone(),
        keep: 0,
        compression_level: 0,
        format: Format::Incremental,
    };
    let secret = base.join("secret.txt");
    fs::write(&secret, b"top-secret-data").expect("secret");
    let link_name = "world-2026-12-01_00-00-09-sym.manifest";
    symlink(
        &secret,
        backup_dir.join(link_name).with_file_name(link_name),
    )
    .or_else(|_| {
        fs::create_dir_all(&backup_dir)?;
        symlink(&secret, backup_dir.join(link_name))
    })
    .expect("symlink manifest");

    assert!(list(&backup_dir, "world").is_empty());
    let err = read::resolve_by_name(&backup_dir, "world", link_name).expect_err("symlink id");
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);

    // Symlink object inside objects/<aa>/ is rejected by open_object_at.
    let created =
        create_backup("world", Some("real"), &base, &sources[..1], &settings).expect("real backup");
    let real_name = created.file_name().expect("name").to_string_lossy();
    let hash = "dd".repeat(32);
    let obj_dir = backup_dir.join("objects/dd");
    fs::create_dir_all(&obj_dir).expect("obj dir");
    symlink(&secret, obj_dir.join(&hash)).expect("symlink obj");
    let manifest = backup_dir.join("world-2026-12-01_00-00-10-objsym.manifest");
    fs::write(
        &manifest,
        format!(
            "soulshale-backup 1\ncreated 1\nsize 15\nadded 1 15\nroot world\tworld\nfile {hash} 15 1\tworld/leak.txt\n"
        ),
    )
    .expect("objsym manifest");
    let obj_err = read::read_file_range(&manifest, "world/leak.txt", 0, 15).expect_err("obj sym");
    assert_eq!(obj_err.kind(), io::ErrorKind::NotFound);
    assert_eq!(list(&backup_dir, "world").len(), 2);
    assert!(read::resolve_by_name(&backup_dir, "world", &real_name).is_ok());
    let _ = fs::remove_dir_all(&base);
}
