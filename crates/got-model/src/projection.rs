//! SQLite projection of the ledger. Recomputable: deleting the DB and
//! replaying events must restore the same rows (same doctrine as the M1 index).

use rusqlite::Connection;

use crate::commit::Commit;
use crate::error::ModelError;
use crate::fault::FaultEvent;
use crate::ledger::{EventKind, LedgerEvent};

/// In-memory (or file) SQLite cache of commits / events / faults.
pub struct SqliteProjection {
    conn: Connection,
}

impl SqliteProjection {
    /// Open an in-memory projection.
    pub fn memory() -> Result<Self, ModelError> {
        let conn = Connection::open_in_memory()?;
        let p = SqliteProjection { conn };
        p.init()?;
        Ok(p)
    }

    /// Open a file-backed projection.
    pub fn open(path: &std::path::Path) -> Result<Self, ModelError> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        let p = SqliteProjection { conn };
        p.init()?;
        Ok(p)
    }

    fn init(&self) -> Result<(), ModelError> {
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS commits (
                id TEXT PRIMARY KEY,
                transaction_time INTEGER NOT NULL,
                effective_time INTEGER,
                author_class TEXT NOT NULL,
                root TEXT NOT NULL,
                message TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS ledger_events (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                transaction_time INTEGER NOT NULL,
                effective_time INTEGER,
                actor TEXT NOT NULL,
                author_class TEXT NOT NULL,
                asset_id TEXT,
                commit_id TEXT,
                detail TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS faults (
                id TEXT PRIMARY KEY,
                asset_id TEXT NOT NULL,
                transaction_time INTEGER NOT NULL,
                actor TEXT NOT NULL
            );
            "#,
        )?;
        Ok(())
    }

    /// Drop all rows and replay `events` plus the referenced commits/faults.
    pub fn recompute(
        &mut self,
        events: &[LedgerEvent],
        commits: &[Commit],
        faults: &[FaultEvent],
    ) -> Result<(), ModelError> {
        self.conn
            .execute_batch("DELETE FROM commits; DELETE FROM ledger_events; DELETE FROM faults;")?;
        {
            let mut stmt = self.conn.prepare(
                "INSERT INTO commits (id, transaction_time, effective_time, author_class, root, message)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for c in commits {
                stmt.execute(rusqlite::params![
                    c.id.to_prefixed_hex(),
                    c.transaction_time.as_millis(),
                    c.effective_time.map(|t| t.as_millis()),
                    c.author_class.as_str(),
                    c.root.to_prefixed_hex(),
                    c.message,
                ])?;
            }
        }
        {
            let mut stmt = self.conn.prepare(
                "INSERT INTO ledger_events
                    (id, kind, transaction_time, effective_time, actor, author_class, asset_id, commit_id, detail)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for e in events {
                if e.kind == EventKind::Tombstone {
                    continue;
                }
                stmt.execute(rusqlite::params![
                    e.id.to_prefixed_hex(),
                    e.kind.as_str(),
                    e.transaction_time.as_millis(),
                    e.effective_time.map(|t| t.as_millis()),
                    e.actor.name,
                    e.actor.class.as_str(),
                    e.asset_id.map(|a| a.to_string()),
                    e.commit_id.map(|d| d.to_prefixed_hex()),
                    e.detail,
                ])?;
            }
        }
        {
            let mut stmt = self.conn.prepare(
                "INSERT INTO faults (id, asset_id, transaction_time, actor)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for f in faults {
                stmt.execute(rusqlite::params![
                    f.id.to_prefixed_hex(),
                    f.asset_id.to_string(),
                    f.transaction_time.as_millis(),
                    f.actor.name,
                ])?;
            }
        }
        Ok(())
    }

    /// Count rows in `ledger_events`.
    pub fn event_count(&self) -> Result<usize, ModelError> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM ledger_events", [], |r| r.get(0))?;
        Ok(n as usize)
    }

    /// Count rows in `commits`.
    pub fn commit_count(&self) -> Result<usize, ModelError> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM commits", [], |r| r.get(0))?;
        Ok(n as usize)
    }

    /// Count rows in `faults`.
    pub fn fault_count(&self) -> Result<usize, ModelError> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM faults", [], |r| r.get(0))?;
        Ok(n as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::Actor;
    use crate::ledger::EventKind;
    use got_core::{AuthorClass, Timestamp};

    #[test]
    fn recompute_is_idempotent() {
        let mut p = SqliteProjection::memory().unwrap();
        let ev = LedgerEvent::new(
            EventKind::Harvest,
            Timestamp::from_millis(1),
            None,
            Actor::new("p", AuthorClass::Process),
            None,
            None,
            None,
            "x".into(),
        )
        .unwrap();
        p.recompute(std::slice::from_ref(&ev), &[], &[]).unwrap();
        assert_eq!(p.event_count().unwrap(), 1);
        p.recompute(&[ev], &[], &[]).unwrap();
        assert_eq!(p.event_count().unwrap(), 1);
    }
}
