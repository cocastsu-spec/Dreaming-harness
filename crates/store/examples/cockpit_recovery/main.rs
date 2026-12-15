//! Offline, opt-in repair of the exact EMPTY legacy Cockpit layout only.
//! Not linked by the service. Never invoke at startup or while another owner
//! can change this private data root. See docs/core/cockpit-recovery.md.
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
    process::ExitCode,
};
mod os;
use os::id;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const LEGACY: &str = "cockpit-codex";
const DB: &str = "dreaming.sqlite3";
const LOCK: &str = ".dreaming.lock";
fn require(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err("unsupported".into())
    }
}
fn hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn names(path: &Path, max: usize) -> Result<BTreeSet<String>> {
    let mut set = BTreeSet::new();
    for e in fs::read_dir(path)? {
        require(set.len() < max)?;
        require(set.insert(e?.file_name().into_string().map_err(|_| "invalid")?))?;
    }
    Ok(set)
}
fn folder(raw: &Path) -> Result<PathBuf> {
    require(raw.is_absolute())?;
    let mut p = PathBuf::new();
    for c in raw.components() {
        require(!matches!(c, Component::ParentDir))?;
        p.push(c);
        if matches!(c, Component::Normal(_)) {
            require(p.symlink_metadata()?.is_dir())?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                require(p.symlink_metadata()?.file_attributes() & 0x400 == 0)?;
            }
        }
    }
    Ok(p.canonicalize()?)
}
// Only fields establishing the project and matching persisted native pins.
// No prompts, session IDs, account values, runtime config or provider files.
fn pinned(db_path: &Path, project: &str) -> Result<BTreeSet<String>> {
    // Even a read-only SQLite connection can recreate WAL and SHM files.
    // Reject non-rollback databases before SQLite ever sees their paths.
    let mut header = [0; 100];
    File::open(db_path)?.read_exact(&mut header)?;
    require(&header[..16] == b"SQLite format 3\0" && header[18..20] == [1, 1])?;
    let db = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    let yes = |sql: &str| db.query_row(sql, [], |r| r.get::<_, bool>(0));
    require(yes("SELECT application_id=0x44524d47 FROM pragma_application_id")? &&
        yes("SELECT user_version=1 FROM pragma_user_version")? &&
        yes("SELECT count(*)=2 FROM sqlite_schema WHERE type='table' AND name IN ('workspace','chat') AND sql LIKE 'CREATE TABLE %'")?)?;
    let pid = format!("sha256:{:x}", Sha256::digest(project.as_bytes()));
    require(db.query_row("SELECT project COLLATE BINARY=?1 AND owner COLLATE BINARY='local-owner' FROM workspace WHERE singleton=1",[pid],|r|r.get(0))?)?;
    let mut rows = db.prepare(
        "SELECT DISTINCT json_extract(t.value,'$.cockpitPin.instanceId')
        FROM chat AS c, json_each(CAST(c.state AS TEXT),'$.threads') AS t
        WHERE c.singleton=1 AND json_extract(t.value,'$.provider')='codex'
        AND json_extract(t.value,'$.cockpitPin.execution')='native_codex'
        AND json_extract(t.value,'$.cockpitPin.requested')=json_extract(t.value,'$.model')
        AND json_extract(t.value,'$.cockpitPin.effective')=json_extract(t.value,'$.model')
        AND coalesce(json_extract(t.value,'$.mode'),'read-only')='read-only' LIMIT 257",
    )?;
    let mut result = BTreeSet::new();
    for r in rows.query_map([], |r| r.get::<_, String>(0))? {
        let route = r?;
        let h = route.strip_prefix("sha256:").ok_or("unknown")?;
        require(hex(h) && result.len() < 256)?;
        result.insert(h.to_owned());
    }
    Ok(result)
}
struct Locked {
    data: PathBuf,
    project: PathBuf,
    _lease: File,
    lease_id: (u64, u64),
}
impl Locked {
    fn open(data: &Path, project: &Path) -> Result<Self> {
        let data = folder(data)?;
        let project = folder(project)?;
        require(!data.starts_with(&project) && !project.starts_with(&data))?;
        id(data.parent().ok_or("unsupported")?, true, true)?;
        id(&data, true, false)?;
        let path = data.join(LOCK);
        let lease_id = id(&path, false, false)?;
        let lease = File::options().read(true).write(true).open(path)?;
        lease.try_lock()?;
        Ok(Self {
            data,
            project,
            _lease: lease,
            lease_id,
        })
    }
    fn archive(&self, proof: &str) -> Result<PathBuf> {
        require(hex(proof))?;
        let archive = self
            .data
            .with_file_name(format!(".dreaming-empty-cockpit-{proof}"));
        require(!archive.starts_with(&self.project) && !self.project.starts_with(&archive))?;
        Ok(archive)
    }
    fn inspect(&self, restore: Option<&str>) -> Result<String> {
        let data = &self.data;
        let project = self.project.to_str().ok_or("unsupported")?;
        let parent = id(data.parent().ok_or("unsupported")?, true, true)?;
        let data_id = id(data, true, false)?;
        require(data_id.0 == parent.0 && id(&data.join(LOCK), false, false)? == self.lease_id)?;
        let mut entries = names(data, 4)?;
        let mut ids = BTreeMap::new();
        if entries.remove("skills") {
            let skills = data.join("skills");
            ids.insert("skills".to_owned(), id(&skills, true, false)?);
            for name in names(&skills, 256)? {
                require(name.strip_suffix(".md").is_some_and(hex))?;
                ids.insert(name.clone(), id(&skills.join(name), false, false)?);
            }
        }
        require(
            entries.remove(LEGACY) == restore.is_none()
                && entries == BTreeSet::from([LOCK.into(), DB.into()]),
        )?;
        let db = data.join(DB);
        let db_id = id(&db, false, false)?;
        require(db.symlink_metadata()?.len() <= 256 * 1024 * 1024)?;
        let pins = pinned(&db, project)?;
        let home = match restore {
            Some(proof) => self.archive(proof)?,
            None => data.join(LEGACY),
        };
        let home_id = id(&home, true, false)?;
        require(home_id.0 == parent.0)?;
        let homes = names(&home, 256)?;
        require(!homes.is_empty() && homes.is_subset(&pins))?;
        for name in homes {
            let p = home.join(&name);
            let key = id(&p, true, false)?;
            require(key.0 == parent.0 && fs::read_dir(&p)?.next().is_none())?;
            ids.insert(name, key);
        }
        let proof = serde_json::to_vec(&(
            "cockpit-empty-v1",
            data,
            parent,
            data_id,
            project,
            id(&self.project, true, false)?,
            self.lease_id,
            db_id,
            db.symlink_metadata()?.modified()?,
            home_id,
            pins,
            ids,
        ))?;
        Ok(format!("{:x}", Sha256::digest(proof)))
    }
    fn apply(&self, expected: &str, restore: bool) -> Result<()> {
        let archive = self.archive(expected)?;
        let original = self.data.join(LEGACY);
        let (from, to) = if restore {
            (&archive, &original)
        } else {
            (&original, &archive)
        };
        require(matches!(to.symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound))?;
        require(self.inspect(restore.then_some(expected))? == expected)?;
        os::relocate(from, to)
    }
}
fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    require(matches!(args.len(), 3 | 4))?;
    let root = Locked::open(Path::new(&args[1]), Path::new(&args[2]))?;
    match (args[0].to_str(), args.len()) {
        (Some("inspect"), 3) => println!(
            "Eligible: empty provider slots only. Proof: {}",
            root.inspect(None)?
        ),
        (Some("archive"), 4) => {
            root.apply(args[3].to_str().ok_or("invalid")?, false)?;
            println!("Archived empty slots. No provider state imported.");
        }
        (Some("restore"), 4) => {
            root.apply(args[3].to_str().ok_or("invalid")?, true)?;
            println!("Original blocking layout restored.");
        }
        _ => return Err("unsupported".into()),
    }
    Ok(())
}
fn main() -> ExitCode {
    if run().is_ok() {
        ExitCode::SUCCESS
    } else {
        eprintln!("Not applied: verify private offline data, project and proof. Nonempty, linked, busy or unknown layouts require separate review. See docs/core/cockpit-recovery.md.");
        ExitCode::FAILURE
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
