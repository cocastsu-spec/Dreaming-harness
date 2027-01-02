//! One local owner's optional, bounded note. Never part of a workspace/chat
//! snapshot, command receipt, grant, tool schema, or automatic prompt.
use super::{Error, Result, Store};
use rusqlite::{params, OptionalExtension, TransactionBehavior};

pub const MAX_BYTES: usize = 2048;

#[derive(Default)]
pub struct Record {
    pub version: i64,
    pub text: Option<String>,
    pub enabled: bool,
}

pub enum Change<'a> {
    Save(&'a str),
    Enable(bool),
    Forget,
}

fn body_ok(s: &str) -> bool {
    s.len() <= MAX_BYTES
        && !s.trim().is_empty()
        && !s
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
}

fn load(db: &rusqlite::Connection, scope: &str) -> Result<Record> {
    if !scope.strip_prefix("sha256:").is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }) {
        return Err(Error::Invalid);
    }
    let row = db
        .query_row(
            "SELECT scope=?1,version,CASE WHEN scope=?1 THEN body END,enabled FROM owner_rule_v1 WHERE singleton=1",
            [scope],
            |r| {
                Ok((
                    r.get::<_, bool>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, bool>(3)?,
                ))
            },
        )
        .optional()?;
    match row {
        None => Ok(Record::default()),
        Some((true, version, text, enabled)) => {
            if version < 1
                || (enabled && text.is_none())
                || text.as_deref().is_some_and(|s| !body_ok(s))
            {
                return Err(Error::Invalid);
            }
            Ok(Record {
                version,
                text,
                enabled,
            })
        }
        // Same saved path, different physical directory: don't reveal, adopt
        // or overwrite the older owner's record.
        Some(_) => Err(Error::Conflict),
    }
}

impl Store {
    /// Low-level storage only. The in-process native owner derives the scope
    /// from its own held directory, never from transport parameters.
    pub fn owner_rule_read(&self, scope: &str) -> Result<Record> {
        load(&self.db, scope)
    }

    pub fn owner_rule_change(
        &mut self,
        scope: &str,
        version: i64,
        change: Change<'_>,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old = load(&tx, scope)?;
        if version != old.version {
            return Err(Error::Conflict);
        }
        let (body, enabled) = match change {
            // Saving an edit must not silently re-enable a disabled rule.
            Change::Save(s) if body_ok(s) => (Some(s), old.text.is_none() || old.enabled),
            Change::Enable(b) if old.text.is_some() => (old.text.as_deref(), b),
            Change::Forget if old.text.is_some() => (None, false),
            _ => return Err(Error::Invalid),
        };
        let next = version.checked_add(1).ok_or(Error::Conflict)?;
        // A content-free tombstone invalidates pre-forget snapshots even if
        // the same text is later entered again; no history table is retained.
        tx.execute("INSERT INTO owner_rule_v1(singleton,scope,version,body,enabled) VALUES(1,?1,?2,?3,?4)
            ON CONFLICT(singleton) DO UPDATE SET version=excluded.version,body=excluded.body,enabled=excluded.enabled",
            params![scope, next, body, enabled])?;
        tx.commit()?;
        Ok(())
    }
}
