//! Stable identifiers. Asset identity is a GUID, never a filesystem path.

use std::fmt;

use serde::{Deserialize, Serialize};

use got_core::AuthorClass;

/// 128-bit asset identifier. Rename-safe; never derived from a path.
///
/// Displayed as `8-4-4-4-12` lowercase hex (UUID layout without a UUID crate).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AssetId(pub [u8; 16]);

impl AssetId {
    /// All-zero id. Reserved as invalid for stored assets.
    pub const NIL: AssetId = AssetId([0u8; 16]);

    /// Construct from raw bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        AssetId(bytes)
    }

    /// Raw 16-byte identity.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// Deterministic id from a small set of hierarchy indices. Used by the
    /// synthetic plant generator so tests are reproducible.
    #[must_use]
    pub fn from_parts(level: u8, a: u16, b: u16, c: u16, d: u16, e: u16) -> Self {
        let mut bytes = [0u8; 16];
        bytes[0] = level;
        bytes[1] = (a >> 8) as u8;
        bytes[2] = a as u8;
        bytes[3] = (b >> 8) as u8;
        bytes[4] = b as u8;
        bytes[5] = (c >> 8) as u8;
        bytes[6] = c as u8;
        bytes[7] = (d >> 8) as u8;
        bytes[8] = d as u8;
        bytes[9] = (e >> 8) as u8;
        bytes[10] = e as u8;
        // remaining bytes stay zero — SHA-256 of the key still looks random
        // for CDC split purposes because we hash the whole 16-byte id.
        AssetId(bytes)
    }

    /// Parse the `8-4-4-4-12` hex form (hyphens optional).
    pub fn parse(s: &str) -> Result<Self, crate::error::ModelError> {
        let hex: String = s.chars().filter(|c| *c != '-').collect();
        if hex.len() != 32 {
            return Err(crate::error::ModelError::UnknownAsset(s.to_string()));
        }
        let hex_bytes = hex.as_bytes();
        let mut bytes = [0u8; 16];
        for (i, slot) in bytes.iter_mut().enumerate() {
            let nibble = |c: u8| -> Result<u8, crate::error::ModelError> {
                match c {
                    b'0'..=b'9' => Ok(c - b'0'),
                    b'a'..=b'f' => Ok(c - b'a' + 10),
                    b'A'..=b'F' => Ok(c - b'A' + 10),
                    _ => Err(crate::error::ModelError::UnknownAsset(s.to_string())),
                }
            };
            let hi = nibble(hex_bytes[i * 2])?;
            let lo = nibble(hex_bytes[i * 2 + 1])?;
            *slot = (hi << 4) | lo;
        }
        Ok(AssetId(bytes))
    }
}

impl fmt::Display for AssetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = &self.0;
        write!(
            f,
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13],
            b[14], b[15]
        )
    }
}

impl fmt::Debug for AssetId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AssetId({self})")
    }
}

/// Physical instance of a logical asset (I5), e.g. `"primary"` / `"secondary"`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct InstanceId(pub String);

impl InstanceId {
    /// Borrowed constructor.
    #[must_use]
    pub fn new(s: impl Into<String>) -> Self {
        InstanceId(s.into())
    }

    /// The instance label.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for InstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// An actor on a ledger event: a name plus an author class.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    /// Free-form name (`"cee-harvest"`, `"jsmith"`, a node hostname).
    pub name: String,
    /// I6 class. Harvest actors must not be [`AuthorClass::Human`].
    pub class: AuthorClass,
}

impl Actor {
    /// Named actor.
    #[must_use]
    pub fn new(name: impl Into<String>, class: AuthorClass) -> Self {
        Actor {
            name: name.into(),
            class,
        }
    }
}

impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.name, self.class)
    }
}
