//! Single-owner SQLite authority. No dispatch, Git or checkout capture in a mutation.
//! A bounded, already-held local custody marker can be checked under the fence.
//! A claim is durable *before* launch and is never automatically retried after
//! a crash. All process handoffs must run through the same serialized owner.
pub mod archive;
pub mod owner_rule;
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{de::DeserializeOwned, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    path::Path,
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid data root, authority or schema")]
    Invalid,
    #[error("conflicting request or stale version")]
    Conflict,
    #[error("rejected operation: {0}")]
    Rejected(&'static str),
    #[error("storage failure")]
    Database(#[from] rusqlite::Error),
    #[error("filesystem failure")]
    File(#[from] std::io::Error),
    #[error("invalid document")]
    Json(#[from] serde_json::Error),
}
type Result<T> = std::result::Result<T, Error>;
const APP: u32 = 0x44524d47;
const SCHEMA: &str = include_str!("schema.sql");
const DB: &str = "dreaming.sqlite3";

/// Persisted for local planning and cancellation only, never a launch grant.
/// Keep the historical spelling: existing projects already contain these rows.
pub const PLANNING_PENDING: &str = "planning.pending";
const NATIVE_SLP_STEP: &str = "native.slp.step.v1";

pub struct Store {
    // Fields drop in declaration order. Close SQLite before releasing ownership.
    db: Connection,
    _owner: OwnerLease,
}

struct OwnerLease {
    file: File,
    pid: u32,
}

impl Drop for OwnerLease {
    fn drop(&mut self) {
        // A concurrent fork can retain a descriptor until exec, even with
        // CLOEXEC. Release our own lock explicitly after the connection closes.
        // Never unlock on behalf of a parent from an inherited handle.
        if self.pid == std::process::id() {
            let _ = self.file.unlock();
        }
    }
}
pub struct Snapshot<T> {
    pub revision: u64,
    pub state: T,
}

pub struct Mutation<'a>(&'a Transaction<'a>);
#[derive(Debug)]
pub struct Claim {
    pub id: String,
    pub stream: String,
    pub generation: u64,
    pub kind: String,
    pub payload: serde_json::Value,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replay {
    New(u64),
    Duplicate(u64),
}

fn required(s: &str) -> Result<()> {
    if s.trim().is_empty() || s.len() > 4096 || s.contains('\0') {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn validate_worktree_id(id: &str) -> Result<()> {
    if id.strip_prefix("wt-").is_some_and(|id| {
        id.len() == 64
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    }) {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}

fn create_private_dir(path: &Path) -> std::io::Result<()> {
    let builder = &mut fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

impl Store {
    /// A dedicated directory, never the existing T3 user-data directory.
    /// The caller must use a trusted private parent. We refuse to adopt arbitrary files.
    pub fn open(path: &Path, project: &str, owner: &str) -> Result<Self> {
        required(project)?;
        required(owner)?;
        if !path.try_exists()? {
            create_private_dir(path)?;
        }
        if !path.symlink_metadata()?.is_dir() {
            return Err(Error::Invalid);
        }
        for item in fs::read_dir(path)? {
            let entry = item?;
            let kind = entry.file_type()?;
            let name = entry.file_name();
            if name == "skills" && kind.is_dir() {
                // Only host-provisioned digest files. Reject reparse points,
                // unrelated folders and links before opening this data root.
                if entry.path().canonicalize()? != path.canonicalize()?.join("skills") {
                    return Err(Error::Invalid);
                }
                for item in fs::read_dir(entry.path())? {
                    let skill = item?;
                    let filename = skill.file_name();
                    let digest = filename.to_str().and_then(|name| name.strip_suffix(".md"));
                    if !skill.file_type()?.is_file()
                        || !digest.is_some_and(|s| {
                            s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
                        })
                    {
                        return Err(Error::Invalid);
                    }
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::MetadataExt;
                        if skill.metadata()?.nlink() != 1 {
                            return Err(Error::Invalid);
                        }
                    }
                }
                continue;
            }
            if !kind.is_file()
                || !matches!(
                    name.to_str(),
                    Some(DB | ".dreaming.lock" | "dreaming.sqlite3-journal")
                )
            {
                return Err(Error::Invalid);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if entry.metadata()?.nlink() != 1 {
                    return Err(Error::Invalid);
                }
            }
        }
        let lease = path.join(".dreaming.lock");
        let file = path.join(DB);
        if file.try_exists()? && !lease.try_exists()? {
            return Err(Error::Invalid);
        }
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lease)?;
        lock.try_lock().map_err(|_| Error::Conflict)?;
        // Arm only after try_lock succeeds. On any opening error the later
        // connection and transaction drop before this guard.
        let lease = OwnerLease {
            file: lock,
            pid: std::process::id(),
        };
        let mut db = Connection::open(file)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;",
        )?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let app: u32 = tx.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: u32 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        match (app, version) {
            (0, 0)
                if tx.query_row("SELECT count(*)=0 FROM sqlite_master", [], |r| {
                    r.get::<_, bool>(0)
                })? =>
            {
                tx.execute_batch(SCHEMA)?;
                tx.execute(
                    "INSERT INTO workspace(singleton,project,owner,revision) VALUES(1,?1,?2,0)",
                    params![project, owner],
                )?;
                tx.pragma_update(None, "application_id", APP)?;
                tx.pragma_update(None, "user_version", 1)?;
            }
            (APP, 1) => {
                let matches: bool = tx.query_row(
                    "SELECT project=?1 AND owner=?2 FROM workspace WHERE singleton=1",
                    params![project, owner],
                    |r| r.get(0),
                )?;
                if !matches {
                    return Err(Error::Invalid);
                }
            }
            _ => return Err(Error::Invalid),
        }
        // Additive migration for existing v1 projects, after the owner and
        // project match. Chat has a separate cursor from workspace commands.
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS chat (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                state BLOB NOT NULL
            ) STRICT;
            CREATE TABLE IF NOT EXISTS owner_rule_v1 (
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                scope TEXT NOT NULL CHECK(length(scope)=71),
                version INTEGER NOT NULL CHECK(version>0),
                body TEXT CHECK(body IS NULL OR length(CAST(body AS BLOB)) BETWEEN 1 AND 2048),
                enabled INTEGER NOT NULL CHECK(enabled IN (0,1) AND (enabled=0 OR body IS NOT NULL))
            ) STRICT;
            CREATE TABLE IF NOT EXISTS linked_checkout_receipts (
                id TEXT PRIMARY KEY CHECK(length(id)=67),
                state BLOB NOT NULL CHECK(length(state)<=4096)
            ) STRICT;",
        )?;
        // Additive v1 queue index. For one kind, SQLite uses implicit rowid
        // order without walking old settled or currently claimed effects.
        tx.execute(
            "CREATE INDEX IF NOT EXISTS effects_queued_kind
             ON effects(kind) WHERE state='queued'",
            [],
        )?;
        tx.execute(
            "UPDATE effects SET state='uncertain' WHERE state='claimed'",
            [],
        )?;
        tx.commit()?;
        Ok(Self { db, _owner: lease })
    }

    pub fn read<T: DeserializeOwned + Default>(&self) -> Result<Snapshot<T>> {
        snapshot(&self.db)
    }

    /// Private, owner-scoped native sessions. An invalid stored document
    /// must never silently reset conversation or pending-delivery history.
    pub fn chat_read<T: DeserializeOwned + Default>(&self) -> Result<T> {
        let state: Option<Vec<u8>> = self
            .db
            .query_row("SELECT state FROM chat WHERE singleton=1", [], |row| {
                row.get(0)
            })
            .optional()?;
        match state {
            Some(bytes) => Ok(serde_json::from_slice(&bytes)?),
            None => Ok(T::default()),
        }
    }

    pub fn chat_write<T: Serialize>(&mut self, state: &T) -> Result<()> {
        if self.db.execute(
            "INSERT INTO chat(singleton,state) VALUES(1,?1)
             ON CONFLICT(singleton) DO UPDATE SET state=excluded.state",
            [serde_json::to_vec(state)?],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    /// Provenance only, written after Git confirms a fresh creation. Never
    /// replace a receipt merely because a later checkout reused its name/ID.
    pub fn record_linked_checkout(&mut self, id: &str, state: &impl Serialize) -> Result<()> {
        validate_worktree_id(id)?;
        let bytes = serde_json::to_vec(state)?;
        if bytes.len() > 4096 {
            return Err(Error::Invalid);
        }
        match self.db.execute(
            "INSERT INTO linked_checkout_receipts(id,state) VALUES(?1,?2)
             ON CONFLICT(id) DO NOTHING",
            params![id, bytes],
        )? {
            1 => Ok(()),
            0 if self.linked_checkout_receipt::<serde_json::Value>(id)?
                == Some(serde_json::to_value(state)?) =>
            {
                Ok(())
            }
            _ => Err(Error::Conflict),
        }
    }

    pub fn linked_checkout_receipt<T: DeserializeOwned>(&self, id: &str) -> Result<Option<T>> {
        validate_worktree_id(id)?;
        let raw: Option<Vec<u8>> = self
            .db
            .prepare_cached("SELECT state FROM linked_checkout_receipts WHERE id=?1")?
            .query_row([id], |r| r.get(0))
            .optional()?;
        Ok(raw.as_deref().map(serde_json::from_slice).transpose()?)
    }

    /// Read-only hint to skip expensive preflight work on replays and stale requests.
    /// Never an authorization or a reservation. Always route the actual decision
    /// through mutate, which validates the digest and owns the write transaction.
    pub fn fresh_request(&self, actor: &str, request: &str, revision: u64) -> Result<bool> {
        required(actor)?;
        required(request)?;
        if revision > i64::MAX as u64 {
            return Ok(false);
        }
        Ok(self.db.query_row(
            "SELECT revision=?3 AND NOT EXISTS(SELECT 1 FROM receipts WHERE actor=?1 AND request=?2) FROM workspace WHERE singleton=1",
            params![actor,request,revision],
            |row| row.get(0),
        )?)
    }

    /// The envelope includes every command parameter including its authenticated
    /// scope. Duplicate submissions return the original revision, never a stale
    /// projection; callers should read current state for the response.
    pub fn mutate<T: DeserializeOwned + Default + Serialize>(
        &mut self,
        actor: &str,
        request: &str,
        envelope: &impl Serialize,
        decide: impl FnOnce(&mut Snapshot<T>, &Mutation<'_>) -> Result<()>,
    ) -> Result<Replay> {
        required(actor)?;
        required(request)?;
        let digest = Sha256::digest(serde_json::to_vec(envelope)?);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let replay: Option<(Vec<u8>, u64)> = tx
            .query_row(
                "SELECT digest,revision FROM receipts WHERE actor=?1 AND request=?2",
                params![actor, request],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((seen, version)) = replay {
            return if seen.as_slice() == &digest[..] {
                Ok(Replay::Duplicate(version))
            } else {
                Err(Error::Conflict)
            };
        }
        let mut current = snapshot::<T>(&tx)?;
        let old = current.revision;
        decide(&mut current, &Mutation(&tx))?;
        let next = old.checked_add(1).ok_or(Error::Conflict)?;
        if tx.execute(
            "UPDATE workspace SET revision=?1, state=?2 WHERE singleton=1 AND revision=?3",
            params![next, serde_json::to_vec(&current.state)?, old],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        tx.execute(
            "INSERT INTO receipts(actor,request,digest,revision) VALUES(?1,?2,?3,?4)",
            params![actor, request, &digest[..], next],
        )?;
        tx.commit()?;
        Ok(Replay::New(next))
    }

    /// A scheduler hint only. Stale reads cannot bypass dispatch's claim CAS.
    /// FIFO across streams prevents a busy mission from starving another.
    pub fn next_queued(&self, kind: &str) -> Result<Option<(String, String)>> {
        queued_head(&self.db, kind)
    }

    /// Keep the owner lock from inspection through the actual nonblocking
    /// handoff; returning a clonable launch token would reopen the Stop race.
    /// A handoff failure remains claimed for explicit reconciliation.
    /// Exclude local markers in the claim itself: checking in the callback
    /// would already have turned an inert row into a Stop obligation.
    pub fn dispatch<R>(&mut self, id: &str, handoff: impl FnOnce(Claim) -> R) -> Result<R> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let claim = tx
            .query_row(
                "UPDATE effects SET state='claimed' WHERE id=?1 AND state='queued' AND kind<>?2
                AND generation=(SELECT generation FROM streams WHERE id=effects.stream)
                RETURNING stream,generation,kind,payload",
                params![id, PLANNING_PENDING],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get::<_, Vec<u8>>(3)?,
                    ))
                },
            )
            .optional()?
            .ok_or(Error::Conflict)?;
        let claim = Claim {
            id: id.into(),
            stream: claim.0,
            generation: claim.1,
            kind: claim.2,
            payload: serde_json::from_slice(&claim.3)?,
        };
        tx.commit()?;
        Ok(handoff(claim))
    }

    /// No payloads or secrets in the recovery list.
    pub fn outstanding(&self, stream: &str) -> Result<Vec<String>> {
        let mut stmt=self.db.prepare("SELECT id FROM effects WHERE stream=?1 AND state IN ('uncertain','claimed') ORDER BY id")?;
        let ids = stmt
            .query_map([stream], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(ids)
    }
}

// Keep the read hint and transactional retirement on the same FIFO rule.
fn queued_head(db: &Connection, kind: &str) -> Result<Option<(String, String)>> {
    if kind == PLANNING_PENDING {
        return Ok(None);
    }
    Ok(db
        .query_row(
            "SELECT e.id,e.stream FROM effects e JOIN streams s ON s.id=e.stream
             WHERE e.kind=?1 AND e.state='queued' AND e.generation=s.generation
             AND NOT EXISTS (SELECT 1 FROM effects other WHERE other.stream=e.stream
                              AND other.state IN ('claimed','uncertain'))
             ORDER BY e.rowid LIMIT 1",
            [kind],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

fn snapshot<T: DeserializeOwned + Default>(db: &Connection) -> Result<Snapshot<T>> {
    let (revision, bytes): (u64, Option<Vec<u8>>) = db.query_row(
        "SELECT revision,state FROM workspace WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let state = match bytes {
        Some(x) => serde_json::from_slice(&x)?,
        None if revision == 0 => T::default(),
        None => return Err(Error::Invalid),
    };
    Ok(Snapshot { revision, state })
}

impl Mutation<'_> {
    pub fn begin(&self, stream: &str) -> Result<()> {
        required(stream)?;
        if self.0.execute(
            "INSERT INTO streams(id,generation) VALUES(?1,1) ON CONFLICT DO NOTHING",
            [stream],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    pub fn enqueue(
        &self,
        stream: &str,
        generation: u64,
        id: &str,
        kind: &str,
        payload: &impl Serialize,
    ) -> Result<()> {
        required(id)?;
        required(kind)?;
        if self.0.execute(
            "INSERT INTO effects(id,stream,generation,kind,payload,state)
            SELECT ?1,?2,?3,?4,?5,'queued' FROM streams WHERE id=?2 AND generation=?3",
            params![id, stream, generation, kind, serde_json::to_vec(payload)?],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    /// Retire one never-claimed native SLP head in this workspace transaction.
    /// The trusted scheduler must adjudicate elapsed expiry and bind the
    /// authoritative Mission revision before calling. This creates no handoff
    /// or terminal process receipt and does not advance the stream generation.
    pub fn retire_queued_head(
        &self,
        stream: &str,
        generation: u64,
        id: &str,
        kind: &str,
        expected_revision: &u64,
    ) -> Result<()> {
        required(stream)?;
        required(id)?;
        if kind != NATIVE_SLP_STEP || !(1..=i64::MAX as u64).contains(&generation) {
            return Err(Error::Conflict);
        }
        // Both the head check and the update run inside Store::mutate's
        // IMMEDIATE transaction, with no claim or outside I/O between them.
        let Some((head_id, head_stream)) = queued_head(self.0, kind)? else {
            return Err(Error::Conflict);
        };
        if head_id != id || head_stream != stream {
            return Err(Error::Conflict);
        }
        if self.0.execute(
            "UPDATE effects SET state='cancelled'
             WHERE id=?1 AND stream=?2 AND generation=?3 AND kind=?4 AND payload=?5
             AND state='queued' AND generation=(SELECT generation FROM streams WHERE id=?2)",
            params![
                id,
                stream,
                generation,
                kind,
                serde_json::to_vec(expected_revision)?
            ],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    /// Atomically fence further starts. False means recovery/interruption of
    /// *every* outstanding handoff is required before quiescence can be asserted.
    pub fn fence(&self, stream: &str, old: u64) -> Result<bool> {
        if self.0.execute(
            "UPDATE streams SET generation=generation+1 WHERE id=?1 AND generation=?2",
            params![stream, old],
        )? != 1
        {
            return Err(Error::Conflict);
        }
        self.0.execute(
            "UPDATE effects SET state='cancelled' WHERE stream=?1 AND state='queued'",
            [stream],
        )?;
        self.0.execute(
            "UPDATE effects SET state='uncertain' WHERE stream=?1 AND state='claimed'",
            [stream],
        )?;
        self.quiet(stream)
    }
    pub fn quiet(&self, stream: &str) -> Result<bool> {
        Ok(self.0.query_row("SELECT EXISTS(SELECT 1 FROM streams WHERE id=?1) AND NOT EXISTS(SELECT 1 FROM effects WHERE stream=?1 AND state NOT IN ('cancelled','settled'))",[stream],|r|r.get(0))?)
    }
    /// Trusted terminal process observation only. Does not itself advance the
    /// domain or accept work. False means the receipt is stale and may only
    /// discharge the obligation to stop, never deliver a result.
    pub fn settle(&self, stream: &str, id: &str, generation: u64, receipt: &str) -> Result<bool> {
        required(receipt)?;
        if self.0.execute("UPDATE effects SET state='settled',receipt=?1 WHERE stream=?2 AND id=?3 AND generation=?4 AND state IN ('claimed','uncertain')",params![receipt,stream,id,generation])?!=1{return Err(Error::Conflict);}
        Ok(self.0.query_row(
            "SELECT generation=?2 FROM streams WHERE id=?1",
            params![stream, generation],
            |r| r.get(0),
        )?)
    }
}

#[cfg(all(test, unix))]
mod owner_tests {
    use super::*;

    #[test]
    fn close_releases_owner_even_while_an_inherited_descriptor_is_still_open() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Store::open(dir.path(), "project", "owner");
        let first = open().unwrap();
        // As during fork before exec, this descriptor refers to the same
        // open file description but is not itself an owner of the database.
        let inherited = first._owner.file.try_clone().unwrap();
        assert!(matches!(open(), Err(Error::Conflict)));
        // A denied opener must not disarm the live owner.
        assert!(matches!(open(), Err(Error::Conflict)));
        drop(first);
        let second = open().unwrap();
        drop(inherited);
        assert!(matches!(open(), Err(Error::Conflict)));
        drop(second);
        assert!(matches!(
            Store::open(dir.path(), "project", "wrong-owner"),
            Err(Error::Invalid)
        ));
        let recovered = open().unwrap();
        assert_eq!(recovered.read::<()>().unwrap().revision, 0);
    }
}
