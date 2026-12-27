//! What is wrong with the files of the selected data packs, as plugins get it
//! (`soulshale.data`'s `PackProblem`): with the pack and the file in it, never with a path of the
//! machine.

use std::path::Path;

use soulshale_abi::Str;
use soulshale_abi::data::{self, pack_effect};
use soulshale_datapack::{Error, LeftOut, OpenedPack, elements_dir, files};

/// Most problems of one reload or check.
const MAX: usize = 1000;
/// Longest message in bytes: a line of a function may have two million characters.
const MAX_MESSAGE: usize = 1024;

/// One problem.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackProblem {
    /// Bits of [`pack_effect`].
    pub effect: u32,
    /// The pack with the file; empty when no single file is to blame.
    pub pack: String,
    /// The file, relative to the pack; empty when it is not known.
    pub file: String,
    /// The registry; empty when it is not known.
    pub registry: String,
    /// The entry, `#name` for a tag; empty when it is not known.
    pub id: String,
    /// Why.
    pub message: String,
}

impl PackProblem {
    /// A problem with this effect that is only described.
    pub fn new(effect: u32, message: impl Into<String>) -> PackProblem {
        let mut message = message.into();
        message.truncate(message.floor_char_boundary(MAX_MESSAGE));
        PackProblem {
            effect,
            message,
            ..PackProblem::default()
        }
    }

    /// The pack `id` as a whole, which cannot be used.
    pub fn of_pack(effect: u32, id: &str, message: &str) -> PackProblem {
        PackProblem {
            pack: id.to_owned(),
            file: "pack.mcmeta".to_owned(),
            ..PackProblem::new(effect, message)
        }
    }

    /// Whether the two are about the same thing, whatever it leads to.
    fn is_like(&self, other: &PackProblem) -> bool {
        (&self.registry, &self.id, &self.message) == (&other.registry, &other.id, &other.message)
    }

    /// The record for a plugin; valid as long as `self`.
    pub fn record(&self) -> data::PackProblem {
        data::PackProblem {
            size: soulshale_abi::size_of::<data::PackProblem>(),
            effect: self.effect,
            pack: Str::new(&self.pack),
            file: Str::new(&self.file),
            registry: Str::new(&self.registry),
            id: Str::new(&self.id),
            message: Str::new(&self.message),
        }
    }
}

impl soulshale_plugin_host::Problem for PackProblem {
    fn record(&self) -> data::PackProblem {
        PackProblem::record(self)
    }
}

/// Adds `more` to `problems`; one that is there already gets the effects of both.
pub fn merge(problems: &mut Vec<PackProblem>, more: Vec<PackProblem>) {
    let mut known: std::collections::HashMap<_, usize> = problems
        .iter()
        .enumerate()
        .map(|(i, p)| ((p.registry.clone(), p.id.clone()), i))
        .collect();
    for problem in more {
        let key = (problem.registry.clone(), problem.id.clone());
        let same = known.get(&key).and_then(|i| problems.get_mut(*i));
        if let Some(same) = same.filter(|p| p.is_like(&problem)) {
            same.effect |= problem.effect;
        } else {
            known.insert(key, problems.len());
            problems.push(problem);
        }
    }
}

/// `problems` as plugins get them: those that make something fail first, at most [`MAX`], of
/// which the last then stands for the rest.
pub fn limited(mut problems: Vec<PackProblem>) -> Vec<PackProblem> {
    problems.sort_by_key(|p| p.effect == pack_effect::LEFT_OUT);
    if problems.len() > MAX {
        let rest = problems.split_off(MAX.saturating_sub(1));
        let effect = rest.iter().fold(0, |all, p| all | p.effect);
        let message = format!("{} more problems", rest.len());
        problems.push(PackProblem::new(effect, message));
    }
    problems
}

/// Opened packs with their ids.
#[derive(Debug, Default)]
pub struct Opened {
    /// The packs in load order.
    pub packs: Vec<OpenedPack>,
    /// Their ids.
    pub(crate) ids: Vec<String>,
    /// The packs that could not be opened.
    pub unopened: Vec<PackProblem>,
}

impl Opened {
    /// The pack and the path in it of a file of these packs.
    fn place(&self, file: &Path) -> Option<(String, String)> {
        self.packs.iter().zip(&self.ids).find_map(|(pack, id)| {
            let inside = file.strip_prefix(pack.layers.first()?).ok()?;
            let parts: Vec<_> = inside.iter().map(|p| p.to_string_lossy()).collect();
            Some((id.clone(), parts.join("/")))
        })
    }

    /// The file of the entry `id` of `registry` that is in use: the one of the last pack.
    fn find(&self, registry: &str, id: &str) -> Option<(String, String)> {
        let (tag, name) = match id.strip_prefix('#') {
            Some(name) => (true, name),
            None => (false, id),
        };
        let (namespace, path) = name.split_once(':')?;
        let dir = elements_dir(registry);
        let file = if tag {
            format!("data/{namespace}/tags/{dir}/{path}.json")
        } else if dir == "function" {
            format!("data/{namespace}/{dir}/{path}.mcfunction")
        } else {
            format!("data/{namespace}/{dir}/{path}.json")
        };
        self.packs
            .iter()
            .rev()
            .flat_map(|pack| pack.layers.iter().rev())
            .map(|layer| layer.join(&file))
            .find(|file| files::is_file(file))
            .and_then(|file| self.place(&file))
    }

    /// The problem of the entry `id` of `registry`. `file` is its file where that is known.
    pub fn problem(
        &self,
        effect: u32,
        (registry, id): (&str, &str),
        file: Option<&Path>,
        message: &str,
    ) -> PackProblem {
        let place = match file {
            Some(file) => self.place(file),
            None => self.find(registry, id),
        };
        let (pack, file) = place.unwrap_or_default();
        // Some errors begin with the place of their file on this machine.
        let mut message = message.to_owned();
        for layer in self.packs.iter().filter_map(|pack| pack.layers.first()) {
            message = message.replace(&format!("{}/", layer.display()), "");
        }
        let start = format!("{file}: ");
        let message = message.strip_prefix(&start).unwrap_or(&message);
        PackProblem {
            pack,
            file,
            registry: registry.to_owned(),
            id: id.to_owned(),
            ..PackProblem::new(effect, message)
        }
    }

    /// The problem of something that is left out.
    pub fn left_out(&self, left_out: &LeftOut) -> PackProblem {
        self.problem(
            pack_effect::LEFT_OUT,
            (&left_out.registry, &left_out.id),
            left_out.file.as_deref(),
            &left_out.message,
        )
    }

    /// The problem of an error that is not about one entry.
    pub fn failure(&self, effect: u32, error: &Error) -> PackProblem {
        let (pack, file) = error.path().and_then(|p| self.place(p)).unwrap_or_default();
        PackProblem {
            pack,
            file,
            ..PackProblem::new(effect, error.reason())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problems_are_merged_and_limited() {
        let named = |effect, id: usize| PackProblem {
            id: format!("a:{id}"),
            ..PackProblem::new(effect, "ä".repeat(MAX_MESSAGE))
        };
        let mut problems: Vec<_> = (0..MAX).map(|i| named(pack_effect::LEFT_OUT, i)).collect();
        assert_eq!(problems[0].message.len(), MAX_MESSAGE);
        merge(&mut problems, vec![named(pack_effect::FAILS_START, 7)]);
        assert_eq!(limited(problems.clone()).len(), MAX);
        merge(&mut problems, vec![named(pack_effect::FAILS_START, MAX)]);
        let limited = limited(problems);
        assert_eq!(limited.len(), MAX);
        assert_eq!((&*limited[0].id, &*limited[1].id), ("a:7", "a:1000"));
        assert_eq!(limited[MAX - 1].message, "2 more problems");
    }
}
