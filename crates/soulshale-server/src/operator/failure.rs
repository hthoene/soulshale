//! The error of a failed backup as every plugin may read it: paths below the server folder are
//! relative to it; other paths and the access data of `backup.remote` are left out.

use std::path::Path;

use soulshale_storage::backup::remote::Remote;

/// Stands for what is left out.
const LEFT_OUT: &str = "(left out)";

/// `error` without paths outside the server folder `dir` and without the access data of
/// `remote`. A path has no end mark in an error's text, so from a path outside on everything goes
/// up to the last `": "`, which stands before the cause: rather too much than a part of a path.
pub(super) fn for_plugins(error: &str, dir: &Path, remote: Option<&Remote>) -> String {
    let mut text = error.to_owned();
    if let Some(remote) = remote {
        // First: a secret key may look like a path.
        let endpoint = remote.endpoint.as_str();
        let host = endpoint.split_once("://").map_or("", |(_, host)| host);
        let name = host.split_once(':').map_or(host, |(name, _)| name);
        for secret in [&remote.secret_key, &remote.access_key, endpoint, host, name] {
            if !secret.is_empty() {
                text = text.replace(secret, LEFT_OUT);
            }
        }
    }
    // Below a relative server folder the paths are relative already.
    let shown = dir.display().to_string();
    let shown = shown.trim_end_matches(['/', '\\']);
    if dir.is_absolute() && !shown.is_empty() {
        for separator in ["/", "\\"] {
            text = text.replace(&format!("{shown}{separator}"), "");
        }
    }
    let Some(from) = outside(&text) else {
        return text;
    };
    let cause = text.rfind(": ").filter(|end| *end > from);
    let cause = cause.map_or("", |end| &text[end..]);
    // A path may have a `": "` itself, and the cause may name one.
    let cause = if cause.contains(['/', '\\']) {
        ""
    } else {
        cause
    };
    let before = text[..from].trim_end_matches(LEFT_OUT);
    format!("{before}{LEFT_OUT}{cause}")
}

/// Where the first path starts in `text` that may lead out of the server folder: an absolute
/// one, or for one with `..` the whole text before it, as its start cannot be told.
fn outside(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let separator = |i: usize| matches!(bytes.get(i), Some(b'/' | b'\\'));
    let inside_name = |i: usize| {
        i.checked_sub(1)
            .and_then(|i| bytes.get(i))
            .is_some_and(|b| b.is_ascii_alphanumeric() || !b.is_ascii() || b"._-+@".contains(b))
    };
    let absolute = (0..bytes.len()).find(|&i| {
        let drive = bytes[i].is_ascii_alphabetic() && bytes.get(i + 1) == Some(&b':');
        !inside_name(i) && (separator(i) || drive && separator(i + 2))
    });
    let upwards = (0..bytes.len())
        .any(|i| bytes[i..].starts_with(b"..") && separator(i + 2) && !inside_name(i));
    if upwards { Some(0) } else { absolute }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(error: &str) -> String {
        let remote = Remote {
            endpoint: "https://s3.example.com:9000".to_owned(),
            bucket: "worlds".to_owned(),
            prefix: String::new(),
            region: "auto".to_owned(),
            path_style: true,
            access_key: "AKIA123".to_owned(),
            secret_key: "ab/cd+ef".to_owned(),
        };
        for_plugins(error, Path::new("/srv/my server"), Some(&remote))
    }

    #[test]
    fn only_paths_of_the_server_folder_stay() {
        let full = "No space left on device (os error 28)";
        assert_eq!(told(full), full);
        assert_eq!(
            told("/srv/my server/world/region/r.0.0.swr: Permission denied (os error 13)"),
            "world/region/r.0.0.swr: Permission denied (os error 13)"
        );
        for path in [
            "/mnt/disk 2/backups/a.zst",
            "/srv/my server 2/a.zst",
            "/srv/my server/../backups/a.zst",
            "/srv/my server/backups/../../a.zst",
            "../backups/a.zst",
            "D:\\backups\\a.zst",
            "\\\\nas\\backups\\a: b\\a.zst",
        ] {
            assert_eq!(
                told(&format!("{path}: Permission denied (os error 13)")),
                "(left out): Permission denied (os error 13)",
                "{path}"
            );
            assert_eq!(told(&format!("{path}: gone: {path}")), "(left out)");
        }
        assert_eq!(
            told("/srv/my server/world and /mnt/fast/world would be the same folder in the backup"),
            "world and (left out)"
        );
        assert_eq!(
            told("cannot read \"/etc/x\": denied"),
            "cannot read \"(left out): denied"
        );
    }

    #[test]
    fn the_access_data_of_the_remote_goes() {
        let error = "PUT https://s3.example.com:9000/worlds/a as AKIA123 with ab/cd+ef: refused";
        let told_error = told(error);
        assert!(told_error.ends_with(": refused"), "{told_error}");
        for secret in ["example", "worlds", "AKIA123", "ab/cd", "ef:"] {
            assert!(!told_error.contains(secret), "{told_error}");
        }
        assert_eq!(
            told("no route to s3.example.com:9000"),
            "no route to (left out)"
        );
    }
}
