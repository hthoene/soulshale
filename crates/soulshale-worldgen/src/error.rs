//! The error of invalid world generation data. The build script includes this file too.

use std::fmt;

/// An invalid or missing piece of world generation data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    message: String,
    entry: Option<Box<EntryError>>,
}

/// The registry entry an [`Error`] is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryError {
    pub registry: &'static str,
    pub id: String,
    /// What is wrong in the entry, without what refers to it.
    pub message: String,
}

impl Error {
    /// An error with a message.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            entry: None,
        }
    }

    /// The registry entry with the mistake; `None` when it is in none, but in the dimension.
    pub fn entry(&self) -> Option<&EntryError> {
        self.entry.as_deref()
    }

    /// The error with `place` before the message.
    #[must_use]
    pub fn within(mut self, place: impl fmt::Display) -> Self {
        self.message = format!("{place}: {}", self.message);
        self
    }

    /// The error of the entry `id` of `registry`, unless it is one of an entry this one refers to.
    #[must_use]
    pub(crate) fn of_entry(mut self, registry: &'static str, id: &str) -> Self {
        if self.entry.is_none() {
            self.entry = Some(Box::new(EntryError {
                registry,
                id: id.to_owned(),
                message: self.message.clone(),
            }));
        }
        self
    }
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::new(error.to_string())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
