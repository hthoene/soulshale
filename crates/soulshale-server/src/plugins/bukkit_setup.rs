//! One-step setup of Paper and Spigot plugins (`plugins.bukkit.auto-setup`): when `plugins/`
//! holds Bukkit plugin jars, the Bukkit layer (soulshale-bukkit, a native plugin that hosts a
//! JVM) and a Java 25 runtime are installed into `plugins/bukkit/` before the plugins load.
//! The layer release is pinned with its SHA-256 per target (`bukkit-layer.txt`), and so is the
//! runtime, Eclipse Temurin from Adoptium (`java-runtime.txt`). An installed layer older than
//! the pinned release is replaced by it (`plugins.bukkit.auto-update`), as a whole: a start
//! after an interrupted update finds the old layer. Without Bukkit jars nothing happens; with
//! `plugins.bukkit.pins` set, the layer only starts when every jar is pinned.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};
use soulshale_config::BukkitRules;
use soulshale_plugin_host::loader;

/// The pinned layer release (see the file).
const PINS: &str = include_str!("../../bukkit-layer.txt");
/// The pinned Java runtime per target (see the file).
const RUNTIME_PINS: &str = include_str!("../../java-runtime.txt");
/// The plugin id of the layer.
pub(crate) const LAYER_ID: &str = "bukkit";
/// Where an update keeps the replaced layer until the new one is in place
/// (below `plugins/`).
const PREVIOUS_LAYER: &str = ".cache/bukkit-previous";
/// Where the layer releases are published.
const RELEASES: &str = "https://github.com/hthoene/soulshale-bukkit/releases";
/// Java release the layer needs.
const JAVA: u32 = 25;

type Result<T> = std::result::Result<T, String>;

/// The layer archive for this platform: file name, download URL and SHA-256.
struct Archive {
    version: String,
    file: String,
    url: String,
    sha256: String,
}

/// The pinned archive of this target, if the pinned release has one.
fn pinned(target: &str) -> Option<Archive> {
    let lines = PINS
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'));
    let mut version = None;
    for line in lines {
        if let Some(v) = line.strip_prefix("version ") {
            version = Some(v.trim().to_owned());
            continue;
        }
        let (Some(version), Some((sha256, file))) =
            (&version, line.split_once(char::is_whitespace))
        else {
            continue;
        };
        let file = file.trim().trim_start_matches('*');
        // Releases before the rename (#480) name their archives `vanillite-bukkit-...`.
        let name = |project: &str| format!("{project}-{version}-{target}.tar.gz");
        if file == name("soulshale-bukkit") || file == name("vanillite-bukkit") {
            return Some(Archive {
                url: format!("{RELEASES}/download/v{version}/{file}"),
                file: file.to_owned(),
                sha256: sha256.to_ascii_lowercase(),
                version: version.clone(),
            });
        }
    }
    None
}

/// Whether the Bukkit jars in `plugins` may run: always without `plugins.bukkit.pins`, else only
/// when every jar's SHA-256 is pinned. Logs the jars that are not.
pub(crate) fn jars_allowed(plugins: &Path, rules: &BukkitRules) -> bool {
    let pins: Vec<String> = rules
        .pins
        .split(',')
        .map(|pin| {
            pin.rsplit('=')
                .next()
                .unwrap_or(pin)
                .trim()
                .to_ascii_lowercase()
        })
        .filter(|pin| !pin.is_empty())
        .collect();
    if pins.is_empty() {
        return true;
    }
    let mut allowed = true;
    for jar in loader::bukkit_jars(plugins) {
        let sha256 = sha256_file(&jar).unwrap_or_default();
        if !pins.contains(&sha256) {
            log::error!(
                "{} (SHA-256 {sha256}) is not in plugins.bukkit.pins: the Bukkit layer does not \
                 start, no Paper/Spigot plugin is loaded",
                jar.display()
            );
            allowed = false;
        }
    }
    allowed
}

/// Puts the layer an interrupted update moved away back in place.
fn recover(plugins: &Path) {
    let previous = plugins.join(PREVIOUS_LAYER);
    let layer = plugins.join("bukkit");
    if previous.is_dir() && !layer.exists() {
        match fs::rename(&previous, &layer) {
            Ok(()) => log::warn!(
                "An update of the Bukkit layer was interrupted: {} is restored",
                layer.display()
            ),
            Err(e) => log::error!("Cannot restore {}: {e}", layer.display()),
        }
    }
}

/// Installs what the Paper and Spigot plugins in `plugins` need, as far as `rules` allow.
/// Failures are logged; the server starts anyway (the layer then reports what is missing).
pub(crate) fn prepare(plugins: &Path, rules: &BukkitRules) {
    let jars = loader::bukkit_jars(plugins);
    if jars.is_empty() {
        return;
    }
    recover(plugins);
    let layer = plugins.join("bukkit");
    let installed = layer.join("plugin.toml").is_file();
    let outdated = if installed { outdated(&layer) } else { None };
    let java = installed && java_found(&layer);
    if installed && java && outdated.is_none() {
        return;
    }
    let names = jars
        .iter()
        .filter_map(|p| p.file_name()?.to_str())
        .collect::<Vec<_>>()
        .join(", ");
    log::info!(
        "Found {} Paper/Spigot plugin(s) ({names}). They run on the Bukkit layer (soulshale-bukkit).",
        jars.len()
    );
    if let Some((old, archive)) = outdated {
        update(plugins, rules, &old, &archive);
        if java {
            return;
        }
    }
    if !installed {
        let Some(archive) = pinned(loader::TARGET) else {
            log::warn!(
                "There is no released Bukkit layer for this Soulshale version on {} yet. Build it \
                 (https://github.com/hthoene/soulshale-bukkit, scripts/build.sh) and copy \
                 build/dist/plugins/bukkit/ to {}.",
                loader::TARGET,
                layer.display()
            );
            return;
        };
        if !rules.auto_setup {
            log::warn!(
                "The Bukkit layer is not installed and plugins.bukkit.auto-setup is off. Download \
                 {} (SHA-256 {}) and put it into {}; the next start unpacks it.",
                archive.url,
                archive.sha256,
                plugins.display()
            );
            return;
        }
        log::info!("Installing the Bukkit layer {} ...", archive.version);
        match install_layer(plugins, &archive) {
            Ok(()) => log::info!(
                "Bukkit layer {} installed in {}.",
                archive.version,
                layer.display()
            ),
            Err(e) => {
                log::error!(
                    "Cannot install the Bukkit layer: {e}. Download {} (SHA-256 {}) and put it \
                     into {}; the next start unpacks it.",
                    archive.url,
                    archive.sha256,
                    plugins.display()
                );
                return;
            }
        }
        if java_found(&layer) {
            return;
        }
    }
    let runtime = layer.join("runtime");
    if !rules.auto_setup {
        log::warn!(
            "No Java {JAVA} runtime for the Bukkit layer and plugins.bukkit.auto-setup is off. \
             Unpack a Java {JAVA} runtime (e.g. Eclipse Temurin from https://adoptium.net) into \
             {}, or set JAVA_HOME or jvm.java-home in {}.",
            runtime.display(),
            layer.join("config.toml").display()
        );
        return;
    }
    log::info!(
        "No Java {JAVA} runtime found: downloading Eclipse Temurin {JAVA} into {} (once) ...",
        runtime.display()
    );
    match install_java(&runtime) {
        Ok(name) => log::info!("Java runtime {name} installed in {}.", runtime.display()),
        Err(e) => log::error!(
            "Cannot download a Java {JAVA} runtime: {e}. Unpack a Java {JAVA} runtime into {}, \
             or set JAVA_HOME.",
            runtime.display()
        ),
    }
}

/// The installed layer's version and the pinned archive, when the installed one is older. A
/// version that is not `<number>.<number>...` (a build of its own) is never replaced.
fn outdated(layer: &Path) -> Option<(String, Archive)> {
    let archive = pinned(loader::TARGET)?;
    let installed = fs::read_to_string(layer.join("plugin.toml"))
        .ok()?
        .parse::<soulshale_config::toml::Table>()
        .ok()?
        .get("version")?
        .as_str()?
        .to_owned();
    let key = |v: &str| {
        v.split('.')
            .map(|part| part.parse::<u64>().ok())
            .collect::<Option<Vec<_>>>()
    };
    (key(&installed)? < key(&archive.version)?).then_some((installed, archive))
}

/// Replaces the installed layer `old` with the pinned `archive`, as far as `rules` allow.
fn update(plugins: &Path, rules: &BukkitRules, old: &str, archive: &Archive) {
    let layer = plugins.join("bukkit");
    if !rules.auto_update {
        log::info!(
            "The Bukkit layer in {} is {old}; this Soulshale version is made for {}. It stays \
             on {old} (plugins.bukkit.auto-update is off).",
            layer.display(),
            archive.version
        );
        return;
    }
    if !rules.auto_setup && !plugins.join(&archive.file).is_file() {
        log::warn!(
            "The Bukkit layer in {} is {old}; this Soulshale version is made for {}. \
             plugins.bukkit.auto-setup is off: download {} (SHA-256 {}) into {}; the next start \
             updates the layer.",
            layer.display(),
            archive.version,
            archive.url,
            archive.sha256,
            plugins.display()
        );
        return;
    }
    log::info!(
        "Updating the Bukkit layer in {} from {old} to {}, the release made for this Soulshale \
         version (its Java runtime and config.toml stay) ...",
        layer.display(),
        archive.version
    );
    match install_layer(plugins, archive) {
        Ok(()) => log::info!("Bukkit layer updated from {old} to {}.", archive.version),
        Err(e) => log::error!(
            "Cannot update the Bukkit layer to {}: {e}. It stays on {old}. Download {} (SHA-256 \
             {}) into {}; the next start updates it.",
            archive.version,
            archive.url,
            archive.sha256,
            plugins.display()
        ),
    }
}

/// Unpacks the layer archive (`plugins/<file>` if it is there, else downloaded into
/// `plugins/.cache/`) into `plugins/`: it holds `bukkit/`.
fn install_layer(plugins: &Path, archive: &Archive) -> Result<()> {
    let local = plugins.join(&archive.file);
    let path = if local.is_file() {
        local
    } else {
        let cache = plugins.join(".cache");
        fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
        let path = cache.join(&archive.file);
        if sha256_file(&path).ok().as_deref() != Some(archive.sha256.as_str()) {
            log::info!("Downloading {}", archive.url);
            download(&archive.url, &path)?;
        }
        path
    };
    let actual = sha256_file(&path)?;
    if actual != archive.sha256 {
        return Err(format!(
            "{}: SHA-256 is {actual}, expected {}",
            path.display(),
            archive.sha256
        ));
    }
    let staging = plugins.join(".cache").join("bukkit-layer");
    unpack(&path, &staging)?;
    let unpacked = staging.join("bukkit");
    if !unpacked.join("plugin.toml").is_file() {
        return Err(format!("{} has no bukkit/plugin.toml", archive.file));
    }
    swap_in(plugins, &unpacked)?;
    remove_dir(&staging)?;
    Ok(())
}

/// Makes the unpacked layer `unpacked` the layer in `plugins/bukkit/`. Files of an earlier
/// install (config, libraries, runtime) are carried over, the layer's own files are replaced;
/// its adapters (`compat/`) are all its own, so older ones are not carried over. The old layer
/// stays whole in [`PREVIOUS_LAYER`] until the new one is in place.
fn swap_in(plugins: &Path, unpacked: &Path) -> Result<()> {
    let layer = plugins.join("bukkit");
    let previous = plugins.join(PREVIOUS_LAYER);
    remove_dir(&previous)?;
    if layer.exists() {
        fs::rename(&layer, &previous).map_err(|e| format!("{}: {e}", layer.display()))?;
    }
    let compat = previous.join("compat");
    let swapped = if previous.is_dir() {
        carry_over(&previous, unpacked, &|path| path == compat)
    } else {
        Ok(())
    }
    .and_then(|()| fs::rename(unpacked, &layer).map_err(|e| format!("{}: {e}", layer.display())));
    if swapped.is_err() {
        recover(plugins);
        return swapped;
    }
    remove_dir(&previous)
}

/// Links (or copies) the entries of `from` that `to` lacks into `to`, through directories both
/// have; `from` stays as it is. Entries `skip` names are left out.
fn carry_over(from: &Path, to: &Path, skip: &dyn Fn(&Path) -> bool) -> Result<()> {
    fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for entry in fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if skip(&source) || (target.exists() && !(kind.is_dir() && target.is_dir())) {
            continue;
        }
        if kind.is_dir() {
            carry_over(&source, &target, skip)?;
        } else if kind.is_symlink() {
            copy_link(&source, &target)?;
        } else if fs::hard_link(&source, &target).is_err() {
            fs::copy(&source, &target).map_err(|e| format!("{}: {e}", target.display()))?;
        }
    }
    Ok(())
}

/// Recreates the symbolic link `source` (runtimes have some) as `target`.
fn copy_link(source: &Path, target: &Path) -> Result<()> {
    let link = fs::read_link(source).map_err(|e| format!("{}: {e}", source.display()))?;
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&link, target);
    #[cfg(windows)]
    let made = if source.is_dir() {
        std::os::windows::fs::symlink_dir(&link, target)
    } else {
        std::os::windows::fs::symlink_file(&link, target)
    };
    #[cfg(not(any(unix, windows)))]
    let made: std::io::Result<()> = Err(std::io::ErrorKind::Unsupported.into());
    made.map_err(|e| format!("{}: {e}", target.display()))
}

/// The pinned Java runtime of `target`: `(version, file name, URL, SHA-256)`.
fn pinned_runtime(pins: &str, target: &str) -> Result<(String, String, String, String)> {
    let mut version = None;
    for line in pins.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("version ") {
            version = Some(v.trim().to_owned());
            continue;
        }
        let mut fields = line.split_whitespace();
        let (Some(t), Some(sha256), Some(url)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if t != target || line.starts_with('#') {
            continue;
        }
        let version = version.ok_or("java-runtime.txt: no version line")?;
        let name = url.rsplit('/').next().unwrap_or_default();
        let plain = !name.starts_with('.')
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'));
        if !url.starts_with("https://") || !plain || sha256.len() != 64 {
            return Err(format!("java-runtime.txt: invalid line for {target}"));
        }
        return Ok((
            version,
            name.to_owned(),
            url.to_owned(),
            sha256.to_ascii_lowercase(),
        ));
    }
    Err(format!("no pinned Java {JAVA} runtime for {target}"))
}

/// Downloads the pinned Eclipse Temurin (JRE) for this machine into `runtime/<name>/`; returns
/// the name.
fn install_java(runtime: &Path) -> Result<String> {
    let (version, name, link, sha256) = pinned_runtime(RUNTIME_PINS, loader::TARGET)?;
    // Windows runtimes come as .zip, the others as .tar.gz.
    let Some(base) = name
        .strip_suffix(".tar.gz")
        .or_else(|| name.strip_suffix(".zip"))
        .map(str::to_owned)
    else {
        return Err(format!(
            "{name}: only .tar.gz and .zip runtimes are unpacked"
        ));
    };
    log::info!("Java runtime: Eclipse Temurin {version}");
    let staging = runtime.with_extension("part");
    let archive = runtime.with_file_name(&name);
    log::info!("Downloading {link}");
    download(&link, &archive)?;
    let actual = sha256_file(&archive)?;
    if actual != sha256 {
        let _ = fs::remove_file(&archive);
        return Err(format!("{name}: SHA-256 is {actual}, expected {sha256}"));
    }
    let unpacked = unpack(&archive, &staging);
    fs::remove_file(&archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    unpacked?;
    remove_dir(runtime)?;
    fs::rename(&staging, runtime).map_err(|e| format!("{}: {e}", runtime.display()))?;
    Ok(base)
}

/// Whether the layer in `layer` finds a Java runtime the way it searches: `jvm.java-home` of
/// its `config.toml` (trusted as set), `runtime/`, `$JAVA_HOME`, then `java` on the `PATH`.
fn java_found(layer: &Path) -> bool {
    let configured = fs::read_to_string(layer.join("config.toml"))
        .ok()
        .and_then(|text| text.parse::<soulshale_config::toml::Table>().ok())
        .and_then(|table| {
            table
                .get("jvm")?
                .get("java-home")?
                .as_str()
                .map(str::to_owned)
        })
        .is_some_and(|home| !home.is_empty());
    if configured || runtime_home(&layer.join("runtime")).is_some() {
        return true;
    }
    if std::env::var_os("JAVA_HOME").is_some_and(|home| usable_java(Path::new(&home))) {
        return true;
    }
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join(format!("java{}", std::env::consts::EXE_SUFFIX)))
            .filter(|java| java.is_file())
            .filter_map(|java| fs::canonicalize(java).ok())
            .any(|java| {
                java.parent()
                    .and_then(Path::parent)
                    .is_some_and(usable_java)
            })
    })
}

/// The Java home in `runtime` (itself or one directory below, as an archive unpacks; macOS
/// runtimes below that in `Contents/Home`).
fn runtime_home(runtime: &Path) -> Option<PathBuf> {
    if usable_java(runtime) {
        return Some(runtime.to_owned());
    }
    fs::read_dir(runtime)
        .ok()?
        .flatten()
        .flat_map(|e| [e.path().join("Contents/Home"), e.path()])
        .find(|home| usable_java(home))
}

/// Whether `home` is a Java home with `libjvm` (`bin/server/jvm.dll` on Windows) of at least
/// Java [`JAVA`] (by its `release` file; a home without one is taken as it is).
fn usable_java(home: &Path) -> bool {
    let libjvm = home
        .join(if cfg!(windows) { "bin" } else { "lib" })
        .join("server")
        .join(loader::library_file("jvm"));
    if !libjvm.is_file() {
        return false;
    }
    let Ok(release) = fs::read_to_string(home.join("release")) else {
        return true;
    };
    release
        .lines()
        .find_map(|line| line.strip_prefix("JAVA_VERSION="))
        .map(|v| v.trim_matches('"'))
        .and_then(|v| {
            let mut parts = v.split(['.', '_', '-', '+']);
            let first: u32 = parts.next()?.parse().ok()?;
            if first == 1 {
                parts.next()?.parse().ok()
            } else {
                Some(first)
            }
        })
        .is_none_or(|major| major >= JAVA)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(std::time::Duration::from_secs(30)))
        .timeout_send_request(Some(std::time::Duration::from_secs(30)))
        .timeout_recv_response(Some(std::time::Duration::from_secs(60)))
        .timeout_per_read(Some(std::time::Duration::from_secs(60)))
        .https_only(true)
        .build()
        .into()
}

/// Downloads `url` to `to` (through `<to>.part`).
fn download(url: &str, to: &Path) -> Result<()> {
    let part = to.with_extension("part");
    let result = (|| {
        let mut file = fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?;
        let mut reader = agent()
            .get(url)
            .call()
            .map_err(|e| format!("{url}: {e}"))?
            .into_body()
            .into_with_config()
            .limit(1 << 30)
            .reader();
        std::io::copy(&mut reader, &mut file).map_err(|e| format!("{url}: {e}"))?;
        file.flush()
            .map_err(|e| format!("{}: {e}", part.display()))?;
        fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

/// Unpacks a `.tar.gz` or `.zip` into `dir` (emptied first); entries cannot leave `dir`.
fn unpack(archive: &Path, dir: &Path) -> Result<()> {
    remove_dir(dir)?;
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let file = fs::File::open(archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    if archive.extension().is_some_and(|e| e == "zip") {
        return zip::ZipArchive::new(std::io::BufReader::new(file))
            .and_then(|mut zip| zip.extract(dir))
            .map_err(|e| format!("{}: {e}", archive.display()));
    }
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(std::io::BufReader::new(file)));
    tar.set_preserve_permissions(true);
    tar.unpack(dir)
        .map_err(|e| format!("{}: {e}", archive.display()))
}

fn remove_dir(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("{}: {e}", dir.display()))
        }
        _ => Ok(()),
    }
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_parse() {
        assert!(super::pinned("no-such-target").is_none());
        let target = soulshale_plugin_host::loader::TARGET;
        if let Some(archive) = super::pinned(target) {
            assert_eq!(archive.sha256.len(), 64);
            assert!(archive.url.ends_with(&archive.file));
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("soulshale-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(fs::create_dir_all(&dir).is_ok());
        dir
    }

    fn write(path: &Path, text: &str) {
        assert!(fs::create_dir_all(path.parent().unwrap_or(path)).is_ok());
        assert!(fs::write(path, text).is_ok());
    }

    #[test]
    fn every_runtime_pin_is_https_with_a_plain_file_name() {
        for target in [
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
            "x86_64-apple-darwin",
            "aarch64-apple-darwin",
            "x86_64-pc-windows-msvc",
        ] {
            let pin = pinned_runtime(RUNTIME_PINS, target);
            assert!(
                pin.as_ref()
                    .is_ok_and(|(_, name, url, _)| url.ends_with(name.as_str())),
                "{pin:?}"
            );
        }
        let line = |url: &str| format!("version 1\nt {} {url}\n", "0".repeat(64));
        assert!(pinned_runtime(&line("https://example.invalid/a/jre.tar.gz"), "t").is_ok());
        assert!(pinned_runtime(&line("http://example.invalid/jre.tar.gz"), "t").is_err());
        assert!(pinned_runtime(&line("https://example.invalid/a/.."), "t").is_err());
        assert!(pinned_runtime(&line("https://example.invalid/a%2F..%2Fx.zip"), "t").is_err());
        assert!(pinned_runtime(&line("https://example.invalid/jre.zip"), "other").is_err());
    }

    #[test]
    fn an_update_replaces_the_layer_whole_and_keeps_its_data() {
        let plugins = temp_dir("layer-swap");
        let layer = plugins.join("bukkit");
        write(&layer.join("plugin.toml"), "old");
        write(&layer.join("config.toml"), "mine");
        write(&layer.join("runtime/jre/release"), "JAVA_VERSION=25");
        write(&layer.join("compat/old.jar"), "old adapter");
        let unpacked = plugins.join(".cache/bukkit-layer/bukkit");
        write(&unpacked.join("plugin.toml"), "new");
        write(&unpacked.join("compat/new.jar"), "new adapter");
        assert_eq!(swap_in(&plugins, &unpacked), Ok(()));
        let read = |path: &str| fs::read_to_string(layer.join(path)).ok();
        assert_eq!(read("plugin.toml").as_deref(), Some("new"));
        assert_eq!(read("config.toml").as_deref(), Some("mine"));
        assert_eq!(
            read("runtime/jre/release").as_deref(),
            Some("JAVA_VERSION=25")
        );
        assert_eq!(read("compat/new.jar").as_deref(), Some("new adapter"));
        assert_eq!(read("compat/old.jar"), None);
        assert!(!plugins.join(PREVIOUS_LAYER).exists());
        // An update interrupted after the old layer moved away: the next start restores it.
        assert!(fs::rename(&layer, plugins.join(PREVIOUS_LAYER)).is_ok());
        recover(&plugins);
        assert_eq!(read("plugin.toml").as_deref(), Some("new"));
        let _ = fs::remove_dir_all(&plugins);
    }

    #[test]
    fn pinned_jars_alone_start_the_layer() {
        use std::io::Write as _;
        let plugins = temp_dir("jar-pins");
        let jar = |name: &str, body: &str| {
            let file = fs::File::create(plugins.join(name)).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            assert!(
                zip.start_file("plugin.yml", zip::write::SimpleFileOptions::default())
                    .is_ok()
            );
            assert!(zip.write_all(body.as_bytes()).is_ok());
            assert!(zip.finish().is_ok());
            sha256_file(&plugins.join(name)).unwrap_or_default()
        };
        let a = jar("A.jar", "name: A");
        let b = jar("B.jar", "name: B");
        let rules = |pins: String| {
            use soulshale_config::RuleSet as _;
            let mut rules =
                soulshale_config::ServerRules::for_profile(soulshale_config::Profile::Vanilla)
                    .bukkit;
            rules.pins = pins;
            rules
        };
        assert!(jars_allowed(&plugins, &rules(String::new())));
        assert!(!jars_allowed(&plugins, &rules(format!("A.jar={a}"))));
        assert!(jars_allowed(
            &plugins,
            &rules(format!("A.jar={a}, {}", b.to_uppercase()))
        ));
        let _ = fs::remove_dir_all(&plugins);
    }
}
