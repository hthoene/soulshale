//! A Bedrock client downloads the server's resource packs while it joins.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "tests may unwrap the values they build"
)]

use std::io::Write;
use std::sync::Arc;

use soulshale_bedrock::client::Client;
use soulshale_bedrock::{BedrockConfig, Frontend, Status};

fn pack(id: &str, data: &[u8]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let stored =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("manifest.json", stored).unwrap();
    write!(
        zip,
        r#"{{"header":{{"uuid":"{id}","version":[1,0,0]}},"modules":[{{"type":"resources"}}]}}"#
    )
    .unwrap();
    zip.start_file("data", stored).unwrap();
    zip.write_all(data).unwrap();
    zip.finish().unwrap().into_inner()
}

#[test]
fn a_joining_client_gets_the_packs() {
    let dir = std::env::temp_dir().join(format!("soulshale-bedrock-packs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let data: Vec<u8> = (0..=250).cycle().take(3_000_000).collect();
    let packs = [
        pack("11111111-2222-3333-4444-555555555555", &data),
        pack("22222222-2222-3333-4444-555555555555", b"small"),
    ];
    std::fs::write(dir.join("a.mcpack"), &packs[0]).unwrap();
    std::fs::write(dir.join("b.zip"), &packs[1]).unwrap();
    let config = BedrockConfig {
        bind: ([127, 0, 0, 1], 0).into(),
        online_mode: false,
        resource_packs: dir.to_str().unwrap().into(),
        require_resource_packs: true,
        ..BedrockConfig::default()
    };
    let (joined, joins) = std::sync::mpsc::channel();
    let joined = std::sync::Mutex::new(joined);
    let connector: soulshale_bedrock::Connector = Arc::new(move |profile, _| {
        let _ = joined.lock().unwrap().send(profile.name);
        soulshale_net::VirtualConnection {
            to_server: tokio::sync::mpsc::channel(8).0,
            from_server: soulshale_net::body_channel(8, 4096).1,
        }
    });
    let frontend = Frontend::start(config, connector, Arc::new(Status::new("", 1)), 2).unwrap();
    let client = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(Client::connect(
            frontend.local_addr(),
            "2535400000000004",
            "Packs",
        ))
        .expect("login with a download");
    assert_eq!(client.packs.len(), packs.len());
    assert!(
        client.packs.iter().eq(&packs),
        "the packs arrive as they are"
    );
    let name = joins.recv_timeout(std::time::Duration::from_secs(10));
    assert_eq!(name.expect("the client joins"), ".Packs");
    frontend.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
