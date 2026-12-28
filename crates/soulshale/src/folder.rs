//! `run --dir`: the server folder becomes the working directory, so plugins and libraries that
//! use paths relative to it (the Java layer, the JVM's options) find the server's files as if
//! the server had been started there.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The server folder, entered by [`enter`].
pub struct Folder {
    /// The folder for the server: `--dir` if it is absolute, else `.`.
    pub dir: PathBuf,
    /// The arguments for this program when it replaces this process: they name the same folder
    /// from the working directory of now.
    pub args: Vec<OsString>,
    /// Another working directory before, with files Java plugins used there.
    leftovers: Option<(PathBuf, Vec<&'static str>)>,
}

/// Makes `dir` (created if missing) the working directory. Call it while the process has one
/// thread, and after the starts of other builds with this process's own arguments.
pub fn enter(dir: PathBuf) -> std::io::Result<Folder> {
    let args = std::env::args_os().skip(1);
    if dir == Path::new(".") {
        return Ok(Folder {
            dir,
            args: args.collect(),
            leftovers: None,
        });
    }
    std::fs::create_dir_all(&dir)?;
    let before = std::env::current_dir().ok();
    std::env::set_current_dir(&dir)?;
    let leftovers = before
        .filter(|before| std::env::current_dir().is_ok_and(|now| now != *before))
        .map(|before| (leftovers(&before), before))
        .filter(|(files, _)| !files.is_empty())
        .map(|(files, before)| (before, files));
    Ok(Folder {
        args: arguments(args),
        dir: if dir.is_absolute() { dir } else { ".".into() },
        leftovers,
    })
}

impl Folder {
    /// Says which files of the former working directory Java plugins no longer use.
    pub fn log(&self) {
        if let Some((before, files)) = &self.leftovers {
            log::warn!(
                "Java plugins now use the files of the server folder. {} still has files from \
                 earlier starts: {}. Move what you need into the server folder and delete the \
                 rest",
                before.display(),
                files.join(", ")
            );
        }
    }
}

/// `args` with `.` for a relative `--dir`.
fn arguments(args: impl Iterator<Item = OsString>) -> Vec<OsString> {
    let mut value = false;
    args.map(|arg| {
        let relative = value && !Path::new(&arg).is_absolute();
        value = !value && arg == "--dir";
        if relative { ".".into() } else { arg }
    })
    .collect()
}

/// What the Java layer and its plugins wrote into `dir` while it was the working directory of a
/// server in another folder; nothing if `dir` is a server folder itself.
fn leftovers(dir: &Path) -> Vec<&'static str> {
    if dir.join(soulshale_config::SOULSHALE_FILE).is_file()
        || !soulshale_config::migrate::has_own_bukkit_yml(dir)
    {
        return Vec::new();
    }
    [
        "bukkit.yml",
        "commands.yml",
        "spigot.yml",
        "permissions.yml",
        "config",
        "plugins",
        "world",
    ]
    .into_iter()
    .filter(|name| dir.join(name).exists())
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restart_finds_the_same_folder() {
        let args = |list: &[&str]| arguments(list.iter().map(OsString::from));
        assert_eq!(
            args(&["run", "--dir", "a/b", "--safeMode"]),
            ["run", "--dir", ".", "--safeMode"]
        );
        let absolute = std::env::temp_dir().into_os_string();
        let given = ["run".into(), "--dir".into(), absolute];
        assert_eq!(arguments(given.iter().cloned()), given);
        assert_eq!(args(&["run", "--dir", "--dir"]), ["run", "--dir", "."]);
    }
}
