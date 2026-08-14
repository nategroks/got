//! Cross-platform filesystem-path safety helpers.
//!
//! These live in `got-core` so **every** crate that touches the filesystem
//! routes through the same logic (see `CLAUDE.md` "Windows"):
//!
//! * [`long_path`] applies the `\\?\` verbatim prefix on Windows so paths are
//!   not subject to the legacy `MAX_PATH` (260-char) limit.
//! * [`is_reserved_device_name`] / [`is_safe_component`] screen reserved device
//!   names (`NUL`, `CON`, `COM1`…) and otherwise-illegal filenames out of any
//!   *derived* path — asset identity is never encoded as a filesystem path, but
//!   labels and hashes still become filenames on `materialize`.
//! * [`is_network_path`] drives the SQLite journal-mode selection in
//!   `got-store` (UNC/network → conservative pragmas).

use std::path::{Path, PathBuf};

/// Apply the Windows `\\?\` verbatim long-path prefix to an absolute path.
///
/// On non-Windows targets this is the identity function. On Windows it is a
/// no-op for paths that are already verbatim (`\\?\`…) or device (`\\.\`…)
/// paths, and for relative paths (which cannot be made verbatim). Drive-
/// absolute paths gain `\\?\`; UNC paths (`\\server\share`) become
/// `\\?\UNC\server\share`. Forward slashes are normalized to backslashes, as
/// verbatim paths are not subject to separator translation.
///
/// Paths that are not valid Unicode are returned unchanged (the common OT case
/// is ASCII repository paths; a non-Unicode path is left for the OS to handle).
#[cfg(windows)]
#[must_use]
pub fn long_path(p: &Path) -> PathBuf {
    let Some(s) = p.to_str() else {
        return p.to_path_buf();
    };
    if s.starts_with("\\\\?\\") || s.starts_with("\\\\.\\") {
        return p.to_path_buf();
    }
    if let Some(rest) = s.strip_prefix("\\\\") {
        // UNC: \\server\share\... -> \\?\UNC\server\share\...
        return PathBuf::from(format!("\\\\?\\UNC\\{}", rest.replace('/', "\\")));
    }
    let bytes = s.as_bytes();
    let drive_absolute =
        bytes.len() >= 3 && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/');
    if drive_absolute {
        return PathBuf::from(format!("\\\\?\\{}", s.replace('/', "\\")));
    }
    // Relative or otherwise not prefixable.
    p.to_path_buf()
}

/// Identity on non-Windows targets.
#[cfg(not(windows))]
#[must_use]
pub fn long_path(p: &Path) -> PathBuf {
    p.to_path_buf()
}

/// Whether `path` looks like a UNC / network location, used to pick
/// conservative SQLite pragmas (see `CLAUDE.md`). On non-Windows this is a
/// documented conservative `false` — network-filesystem detection on Unix would
/// need `statfs`, which is out of scope for M1; the index is expected on local
/// disk.
#[cfg(windows)]
#[must_use]
pub fn is_network_path(path: &Path) -> bool {
    match path.to_str() {
        Some(s) => {
            s.starts_with("\\\\?\\UNC\\")
                || (s.starts_with("\\\\") && !s.starts_with("\\\\?\\") && !s.starts_with("\\\\.\\"))
        }
        None => false,
    }
}

/// Conservative `false` on non-Windows (see the Windows variant's docs).
#[cfg(not(windows))]
#[must_use]
pub fn is_network_path(_path: &Path) -> bool {
    false
}

/// Whether `name` is (or aliases) a reserved Windows device name.
///
/// Reserved: `CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`. The
/// check is case-insensitive and applies to the portion before the first `.`,
/// because `CON.txt` is *also* reserved on Windows. We reject these on every
/// platform so a repository created on Linux cannot mint a filename that would
/// be un-openable on a Windows OT workstation.
#[must_use]
pub fn is_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("");
    let stem = stem.trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let numbered = |prefix: &str| -> bool {
        upper
            .strip_prefix(prefix)
            .and_then(|d| d.parse::<u8>().ok())
            .is_some_and(|n| (1..=9).contains(&n))
    };
    numbered("COM") || numbered("LPT")
}

/// Whether `name` is safe to use as a single derived path component.
///
/// Rejects empty names, path separators, NUL, `.`/`..`, characters illegal on
/// Windows (`< > : " | ? *`), names ending in a space or dot, and reserved
/// device names. This is the gate a `materialize` output filename (derived from
/// a user label or a hash) must pass before it is joined to the staging dir.
#[must_use]
pub fn is_safe_component(name: &str) -> bool {
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return false;
    }
    if name.chars().any(|c| {
        matches!(
            c,
            '/' | '\\' | '\0' | '<' | '>' | ':' | '"' | '|' | '?' | '*'
        )
    }) {
        return false;
    }
    if name.chars().any(|c| (c as u32) < 0x20) {
        return false;
    }
    !is_reserved_device_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_names_detected() {
        for n in [
            "NUL", "con", "CON.txt", "aux", "Com1", "COM9", "lpt3", "PRN",
        ] {
            assert!(is_reserved_device_name(n), "{n} should be reserved");
        }
        for n in ["COM0", "COM10", "LPT0", "console", "com", "normal.txt"] {
            assert!(!is_reserved_device_name(n), "{n} should not be reserved");
        }
    }

    #[test]
    fn safe_component_gate() {
        for ok in ["blob.bin", "sha256-deadbeef", "v1", "a_b-c.dat"] {
            assert!(is_safe_component(ok), "{ok} should be safe");
        }
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "trailing ",
            "trailing.",
            "NUL",
            "con.txt",
            "a:b",
            "q?x",
            "star*",
            "pipe|d",
        ] {
            assert!(!is_safe_component(bad), "{bad} should be rejected");
        }
    }

    #[test]
    #[cfg(not(windows))]
    fn long_path_is_identity_off_windows() {
        let p = Path::new("/home/user/got/.got/packs");
        assert_eq!(long_path(p), p.to_path_buf());
        assert!(!is_network_path(p));
    }
}
