//! What a load of data packs leaves out: the log line of it, and its parts for plugins, which
//! must not see where on the machine the files are.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::Error;

/// A file or an entry that is left out while the rest of the packs is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftOut {
    /// The registry, e.g. `minecraft:block`.
    pub registry: String,
    /// The entry; `#name` for a tag.
    pub id: String,
    /// The file, when it is known which one is to blame.
    pub file: Option<PathBuf>,
    /// Why, without the paths of the machine.
    pub message: String,
    /// The line for the log.
    pub line: String,
}

impl LeftOut {
    /// The tag `tag` of `registry` whose required `missing` references are not there.
    pub(crate) fn missing_references(registry: &str, tag: &str, missing: &[String]) -> LeftOut {
        LeftOut {
            registry: registry.to_owned(),
            id: format!("#{tag}"),
            file: None,
            message: format!("missing references: {}", missing.join(", ")),
            line: format!("couldn't load tag {tag} of {registry}: missing references {missing:?}"),
        }
    }

    /// The file `path` of the tag `tag` of `registry` that cannot be read.
    pub(crate) fn unreadable_tag(registry: &str, tag: &str, path: &Path, error: &str) -> LeftOut {
        LeftOut {
            registry: registry.to_owned(),
            id: format!("#{tag}"),
            file: Some(path.to_owned()),
            message: error.to_owned(),
            line: format!(
                "couldn't read tag list {tag} from {}: {error}",
                path.display()
            ),
        }
    }
}

impl fmt::Display for LeftOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.line)
    }
}

impl Error {
    /// The file or folder the error is about.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Io(path, _)
            | Self::Json(path, _)
            | Self::Jar(path, _)
            | Self::Checksum { path, .. } => Some(path),
            Self::Download(_) | Self::Unknown(_) => None,
        }
    }

    /// The error without the path of its file.
    pub fn reason(&self) -> String {
        match self {
            Self::Io(_, e) => e.to_string(),
            Self::Json(_, e) => e.to_string(),
            Self::Jar(_, e) | Self::Download(e) | Self::Unknown(e) => e.clone(),
            Self::Checksum {
                expected, actual, ..
            } => format!("SHA-1 is {actual}, expected {expected}"),
        }
    }
}
