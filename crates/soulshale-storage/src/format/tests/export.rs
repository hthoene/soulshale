use super::*;

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// A failed export leaves nothing, what a killed one left is replaced, and a folder that was
/// there keeps its files; a world in it is never touched.
#[test]
fn an_aborted_export_leaves_no_world() {
    let server = temp("aborted-export");
    let level = server.join("world");
    let (info, chunks) = anvil_world(&level);
    let out = server.join("out");
    let (new, used) = (out.join("new"), out.join("used"));
    fs::create_dir_all(&used).unwrap();
    fs::write(used.join("notes.txt"), b"mine").unwrap();
    let export = |target: &Path| {
        export_world(
            &server,
            std::slice::from_ref(&level),
            std::slice::from_ref(&info),
            target,
            WorldFormat::Soulshale,
            &settings(None),
        )
    };

    let (pos, bytes, _) = &chunks[0];
    let write = |data: &[u8]| {
        RegionFile::open(&region_path(&level, "region", *pos, "mca"), true)
            .unwrap()
            .unwrap()
            .write(*pos, Compression::Deflate, data)
            .unwrap();
    };
    write(b"broken");
    for target in [&new, &used] {
        export(target).unwrap_err();
    }
    assert_eq!(names(&out), ["used"]);
    assert_eq!(names(&used), ["notes.txt"]);

    write(&Compression::Deflate.compress(bytes).unwrap());
    let left = [
        out.join(".soulshale-unfinished-export-new"),
        used.join(".soulshale-unfinished-export"),
    ];
    for left in &left {
        fs::create_dir_all(left.join("world")).unwrap();
        fs::write(left.join("world/half"), b"half").unwrap();
    }
    for target in [&new, &used] {
        export(target).unwrap();
        let world = target.join("world");
        assert!(world.join("level.dat").exists() && !world.join("half").exists());
        assert_eq!(
            detect(&world, std::slice::from_ref(&world)).unwrap(),
            Some(WorldFormat::Soulshale)
        );
    }
    assert_eq!(names(&out), ["new", "used"]);
    assert_eq!(names(&new), ["world"]);
    assert_eq!(names(&used), ["notes.txt", "world"]);

    fs::write(new.join("world/level.dat"), b"played").unwrap();
    assert_eq!(
        export(&new).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(new.join("world/level.dat")).unwrap(), b"played");
    assert_eq!(names(&out), ["new", "used"]);
    assert_same_as_vanilla(&level, &chunks, &info);
    fs::remove_dir_all(server).unwrap();
}
