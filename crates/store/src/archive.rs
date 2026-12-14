//! Versioned **read-only** migration of an offline T3 SQLite export. An
//! archive is never a runnable mission. No old access grant, handshake or
//! process is trusted by the new runtime. Keep every original byte for rollback.
use crate::{required, Error, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
};

mod attempts;
pub use attempts::{FrozenAttempt, FrozenReviewRecord};

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct History {
    pub schema: u32,
    pub source_sha256: String,
    pub project_id: String,
    pub stable_owner_id: String,
    pub missions: Vec<FrozenMission>,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FrozenMission {
    pub id: String,
    pub objective: String,
    pub version: u64,
    pub generation: u64,
    pub raw_status: String,
    pub completion_recorded: Option<bool>,
    pub reconciliation_required: bool,
    pub tasks: Vec<FrozenTask>,
}
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct FrozenTask {
    pub id: String,
    pub status: String,
    pub attempt_id: String,
    /// Unknown when the export predates the dedicated review table. A
    /// decision is counted from its original row, never from the task state.
    pub review_decisions: Option<u64>,
    pub consumed_review_rounds: Option<u8>,
    pub accepted_attempts: Option<u64>,
    /// Optional V1 extension. The task's attempt_id is the sole current pointer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_history: Option<Vec<FrozenAttempt>>,
}

fn standalone(file: &Path) -> Result<()> {
    if !file.symlink_metadata()?.is_file() {
        return Err(Error::Invalid);
    }
    no_sidecars(file)
}
fn no_sidecars(file: &Path) -> Result<()> {
    for ext in ["-wal", "-shm", "-journal"] {
        let mut sidecar = OsString::from(file);
        sidecar.push(ext);
        match PathBuf::from(sidecar).symlink_metadata() {
            Ok(_) => return Err(Error::Invalid),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
fn sha(file: &Path) -> Result<String> {
    let mut reader = BufReader::new(File::open(file)?);
    let mut hash = Sha256::new();
    let mut buf = [0_u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn verify(file: &Path, digest: &str) -> Result<()> {
    standalone(file)?;
    if sha(file)? != digest {
        return Err(Error::Invalid);
    }
    Ok(())
}
fn table(db: &Connection, name: &str) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main' AND type='table' AND name=?1)",[name],|r|r.get(0))?)
}
fn index(file: &Path, digest: &str, project: &str, owner: &str) -> Result<History> {
    let db = Connection::open_with_flags(
        file,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    if !table(&db, "slp_missions")? || !table(&db, "slp_tasks")? {
        return Err(Error::Invalid);
    }
    let attempts = table(&db, "slp_attempts")?;
    let reviews = table(&db, "slp_mission_review_attempts")?;
    let lineages = table(&db, "slp_task_lineages")?;
    let completions = table(&db, "slp_mission_completions")?;
    let mut stmt=db.prepare("SELECT mission_id,objective,version,generation,status FROM main.slp_missions WHERE project_id COLLATE BINARY=?1 AND stable_owner_id COLLATE BINARY=?2 ORDER BY mission_id")?;
    let items = stmt.query_map([project, owner], |r| {
        let status: String = r.get(4)?;
        Ok(FrozenMission {
            id: r.get(0)?,
            objective: r.get(1)?,
            version: r.get(2)?,
            generation: r.get(3)?,
            reconciliation_required: !matches!(status.as_str(), "DRAFT" | "STOPPED"),
            raw_status: status,
            completion_recorded: None,
            tasks: vec![],
        })
    })?;
    let mut missions = Vec::new();
    for item in items {
        let mut mission = item?;
        if completions {
            let completed:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM main.slp_mission_completions WHERE project_id COLLATE BINARY=?1 AND mission_id COLLATE BINARY=?2)",[project,&mission.id],|row|row.get(0))?;
            mission.completion_recorded = Some(completed);
            if completed {
                mission.reconciliation_required = false;
            }
        }
        let mut ts=db.prepare("SELECT task_id,current_attempt_id,status FROM main.slp_tasks WHERE project_id COLLATE BINARY=?1 AND mission_id COLLATE BINARY=?2 ORDER BY task_id")?;
        let tasks = ts.query_map([project, &mission.id], |r| {
            Ok(FrozenTask {
                id: r.get(0)?,
                attempt_id: r.get(1)?,
                status: r.get(2)?,
                review_decisions: None,
                consumed_review_rounds: None,
                accepted_attempts: None,
                attempt_history: None,
            })
        })?;
        for task in tasks {
            let mut task = task?;
            if reviews {
                let (decisions,accepted)=db.query_row(
                    "SELECT count(review_decision_json),count(acceptance_json) FROM main.slp_mission_review_attempts WHERE project_id COLLATE BINARY=?1 AND mission_id COLLATE BINARY=?2 AND task_id COLLATE BINARY=?3",
                    [project,&mission.id,&task.id],|r|Ok((r.get(0)?,r.get(1)?)))?;
                task.review_decisions = Some(decisions);
                task.accepted_attempts = Some(accepted);
            }
            if lineages {
                task.consumed_review_rounds=db.query_row(
                    "SELECT review_rounds FROM main.slp_task_lineages WHERE project_id COLLATE BINARY=?1 AND mission_id COLLATE BINARY=?2 AND task_id COLLATE BINARY=?3",
                    [project,&mission.id,&task.id],|r|r.get(0)).optional()?;
                if task.consumed_review_rounds.is_some_and(|n| n > 6) {
                    return Err(Error::Invalid);
                }
            }
            if attempts {
                task.attempt_history = Some(attempts::read(
                    &db,
                    project,
                    &mission.id,
                    owner,
                    &task,
                    reviews,
                )?);
            }
            mission.tasks.push(task);
        }
        missions.push(mission);
    }
    if missions.is_empty() {
        return Err(Error::Rejected(
            "no archived missions for this project and owner",
        ));
    }
    Ok(History {
        schema: 1,
        source_sha256: digest.to_owned(),
        project_id: project.to_owned(),
        stable_owner_id: owner.to_owned(),
        missions,
    })
}

fn copy_verified(from: &Path, to: &Path, digest: &str) -> Result<()> {
    verify(from, digest)?;
    let mut source = File::open(from)?;
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut target = options.open(to)?;
    std::io::copy(&mut source, &mut target)?;
    target.sync_all()?;
    drop(target);
    verify(to, digest)?;
    verify(from, digest)
}

/// Accept only a specifically named standalone export and an independently
/// supplied SHA-256. Never open the input with SQLite. The sealed result
/// contains the full private database, not just the filtered JSON projection.
/// Incomplete copies have no completion marker and are never resumed in place.
pub fn migrate(
    source: &Path,
    target: &Path,
    digest: &str,
    project: &str,
    owner: &str,
) -> Result<History> {
    required(project)?;
    required(owner)?;
    if source.file_name().and_then(|s| s.to_str()) != Some("t3.snapshot.sqlite3") {
        return Err(Error::Invalid);
    }
    verify(source, digest)?;
    let mut dir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    dir.create(target)?;
    let backup = target.join("original.sqlite3");
    copy_verified(source, &backup, digest)?;
    // WAL-header databases may create sidecars even with READ_ONLY. Give
    // SQLite a private disposable copy; never open the sealed backup itself.
    let scratch = tempfile::tempdir_in(target)?;
    let working = scratch.path().join("index.sqlite3");
    copy_verified(&backup, &working, digest)?;
    let history = index(&working, digest, project, owner)?;
    scratch.close()?;
    verify(&backup, digest)?;
    let mut out = File::create_new(target.join("history.v1.json"))?;
    serde_json::to_writer_pretty(&out, &history)?;
    out.flush()?;
    out.sync_all()?;
    let marker = File::create_new(target.join("COMPLETE.v1"))?;
    marker.sync_all()?;
    Ok(history)
}

/// Never overwrite a possibly live database or resume a failed extraction.
pub fn rollback(archive: &Path, destination: &Path, digest: &str) -> Result<()> {
    if !archive.symlink_metadata()?.is_dir()
        || !archive.join("COMPLETE.v1").symlink_metadata()?.is_file()
        || destination.file_name().and_then(|s| s.to_str()) != Some("restored.snapshot.sqlite3")
    {
        return Err(Error::Invalid);
    }
    // Publish only once the exact bytes have passed all checks. Preserve
    // abandoned journals and dangling links just as conservatively as a DB.
    no_sidecars(destination)?;
    let source = archive.join("original.sqlite3");
    verify(&source, digest)?;
    let dir = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    std::io::copy(&mut File::open(&source)?, temporary.as_file_mut())?;
    temporary.as_file_mut().sync_all()?;
    verify(temporary.path(), digest)?;
    verify(&source, digest)?;
    no_sidecars(destination)?;
    temporary
        .persist_noclobber(destination)
        .map_err(|err| Error::File(err.error))?;
    Ok(())
}
