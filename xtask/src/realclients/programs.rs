//! What a real client run starts: the server and its test plugin (`tools/client-tour`).

use std::path::{Path, PathBuf};

use crate::Result;

/// The Soulshale binary and the folder of the test plugin.
#[derive(Debug)]
pub(crate) struct Programs {
    pub(crate) server: PathBuf,
    pub(super) plugin: PathBuf,
}

/// The programs of a run, the plugin in `<work>/client-tour`: the server is `binary` if given,
/// else built from this checkout with `profile` like the plugin.
pub(crate) fn programs(
    root: &Path,
    binary: Option<&Path>,
    profile: &str,
    work: &Path,
) -> Result<Programs> {
    const LIBRARY: &str = "libsoulshale_client_tour.so";
    let mut args = vec!["-p", "soulshale-client-tour"];
    let mut files = vec![LIBRARY];
    if binary.is_none() {
        args.extend(["-p", "soulshale"]);
        files.push("soulshale");
    }
    let built = crate::devenv::build_programs(root, profile, &args, &files)?;
    let plugin = work.join("client-tour");
    std::fs::create_dir_all(&plugin).map_err(|e| format!("{}: {e}", plugin.display()))?;
    let manifest = root.join("tools").join("client-tour").join("plugin.toml");
    for from in [manifest, built.join(LIBRARY)] {
        let to = plugin.join(from.file_name().unwrap_or_default());
        std::fs::copy(&from, to).map_err(|e| format!("{}: {e}", from.display()))?;
    }
    let server = binary.map_or_else(|| built.join("soulshale"), Path::to_owned);
    let absolute =
        |p: PathBuf| std::fs::canonicalize(&p).map_err(|e| format!("{}: {e}", p.display()));
    Ok(Programs {
        server: absolute(server)?,
        plugin: absolute(plugin)?,
    })
}
