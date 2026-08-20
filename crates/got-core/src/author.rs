//! Author class — prime directive **I6 (AUTHOR HONESTY)**.
//!
//! Drift harvested from the plant is committed with [`AuthorClass::Process`] or
//! [`AuthorClass::Node`], never silently attributed to a person.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Who (or what) authored a commit or ledger event.
///
/// Wire form is kebab-case (`"auto-tuner"`) so logs and the CLI stay readable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthorClass {
    /// A named engineer performing a change-order.
    Human,
    /// A harvest / reconcile process (controller, importer job, script).
    Process,
    /// A plant node reporting its own configuration.
    Node,
    /// An auto-tuner or similar plant-side optimizer.
    AutoTuner,
    /// An offline export importer (not a live harvest).
    Importer,
}

impl AuthorClass {
    /// Stable kebab-case label used in the CLI and in CBOR/JSON.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            AuthorClass::Human => "human",
            AuthorClass::Process => "process",
            AuthorClass::Node => "node",
            AuthorClass::AutoTuner => "auto-tuner",
            AuthorClass::Importer => "importer",
        }
    }

    /// Whether this class is a person. Harvested drift must never use this
    /// (I6).
    #[must_use]
    pub const fn is_human(self) -> bool {
        matches!(self, AuthorClass::Human)
    }

    /// Whether this class may author a harvest / plant-sourced record (I6).
    #[must_use]
    pub const fn allowed_for_harvest(self) -> bool {
        !self.is_human()
    }
}

impl fmt::Display for AuthorClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harvest_must_not_be_human() {
        assert!(AuthorClass::Human.is_human());
        assert!(!AuthorClass::Human.allowed_for_harvest());
        for c in [
            AuthorClass::Process,
            AuthorClass::Node,
            AuthorClass::AutoTuner,
            AuthorClass::Importer,
        ] {
            assert!(c.allowed_for_harvest(), "{c}");
        }
    }
}
