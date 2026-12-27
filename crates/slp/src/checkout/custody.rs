//! Cooperative, non-blocking OS lease for one explicitly registered linked
//! worktree. The owner controls Git, the repository and its metadata; this is
//! not a sandbox, a distributed lease, a ref lock or a process-liveness test.
use super::{canonical, oid, sha256, text, Git, ReadError};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// Trusted local registry entry, never a request DTO. A lease ID is unique
/// across acquisitions; task names are scoped by the host to the relevant run.
pub struct Registration {
    pub owner: String,
    pub project_id: String,
    pub task: String,
    pub generation: u64,
    pub worktree_id: String,
    pub lease_id: String,
    pub expires: Instant,
    pub executable: PathBuf,
    pub repository: PathBuf,
    pub worktree: PathBuf,
    pub branch: Option<String>,
    pub head: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CustodyError {
    Scope,
    Expired,
    Busy,
    /// Incomplete, abandoned, replaced or unreadable record. Never auto-steal.
    Uncertain,
    Git(ReadError),
}
type Result<T> = std::result::Result<T, CustodyError>;
use CustodyError::*;

impl From<ReadError> for CustodyError {
    fn from(e: ReadError) -> Self {
        Self::Git(e)
    }
}

impl From<io::Error> for CustodyError {
    fn from(_: io::Error) -> Self {
        Self::Uncertain
    }
}

pub(super) const SLOT: &str = "dreaming-custody-v1";

impl Registration {
    fn valid(&self) -> Result<()> {
        if ![
            &self.owner,
            &self.project_id,
            &self.task,
            &self.worktree_id,
            &self.lease_id,
        ]
        .iter()
        .all(|s| text(s) && !s.chars().any(char::is_control))
            || self.generation == 0
            || !oid(&self.head)
            || self.branch.as_deref().is_some_and(|b| !text(b))
            || self.repository == self.worktree
            || !self.executable.is_file()
        {
            return Err(Scope);
        }
        for p in [&self.repository, &self.worktree, &self.executable] {
            if !p.is_absolute() || canonical(p)?.as_os_str() != p.as_os_str() {
                return Err(Scope);
            }
        }
        Ok(())
    }

    /// Derive the single slot from Git's own admin directory, not an owner,
    /// lease, task, branch, alias or caller-chosen lock path.
    fn slot(&self, inspect: bool) -> Result<PathBuf> {
        self.valid()?;
        let repo = Git {
            executable: &self.executable,
            dir: &self.repository,
            deadline: Instant::now() + Duration::from_secs(30),
        };
        let tree = Git {
            dir: &self.worktree,
            ..repo
        };
        let common = repo.common()?;
        let dir = tree.lines(&["rev-parse", "--absolute-git-dir"])?;
        let admin = canonical(Path::new(dir.trim_end_matches(['\n', '\r'])))?;
        if common != self.repository.join(".git")
            || tree.common()? != common
            || admin.parent() != Some(common.join("worktrees").as_path())
            || !fs::symlink_metadata(self.worktree.join(".git"))?.is_file()
        {
            return Err(Scope);
        }
        // Two linked checkouts can legitimately have identical HEADs. The
        // admin directory must also point back to this specific worktree.
        let back = admin.join("gitdir");
        if !fs::symlink_metadata(&back)?.is_file() {
            return Err(Scope);
        }
        let mut path = String::new();
        File::open(back)?.take(65537).read_to_string(&mut path)?;
        if path.len() > 65536
            || canonical(&admin.join(path.trim_end_matches(['\n', '\r'])))?
                != self.worktree.join(".git")
        {
            return Err(Scope);
        }
        if inspect {
            repo.registered(&tree, self.branch.as_deref(), &self.head)?;
            // Confirm the commit and tree are available locally, without lazy fetch.
            tree.object(&self.head, "commit")?;
            tree.object(&self.head, "tree")?;
        }
        Ok(admin.join(SLOT))
    }

    /// The owner can journal this expected receipt before acquisition, so
    /// even a crash before the return can be reconciled without guessing.
    pub fn expected_receipt(&self) -> Result<String> {
        Ok(self.mark()?.receipt)
    }

    fn mark(&self) -> Result<Mark> {
        let hash =
            |bytes: serde_json::Result<Vec<u8>>| bytes.map(|v| sha256(&v)).map_err(|_| Scope);
        let binding = hash(serde_json::to_vec(&(
            "custody:v1",
            &self.owner,
            &self.project_id,
            &self.worktree_id,
            &self.repository,
            &self.worktree,
        )))?;
        let task = sha256(self.task.as_bytes());
        let receipt = hash(serde_json::to_vec(&(
            &binding,
            &task,
            self.generation,
            &self.lease_id,
            &self.branch,
            &self.head,
        )))?;
        Ok(Mark {
            binding,
            task,
            generation: self.generation,
            receipt,
            held: true,
        })
    }
}

/// Nothing here authorizes a process. Persist only digests, a fence and state.
/// An interrupted write that does not parse requires manual reconciliation.
#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Mark {
    binding: String,
    task: String,
    generation: u64,
    receipt: String,
    held: bool,
}

fn attached(file: &File, slot: &Path) -> Result<()> {
    let path = fs::symlink_metadata(slot)?;
    let fd = file.metadata()?;
    if !path.is_file() || !fd.is_file() || canonical(slot)? != slot {
        return Err(Uncertain);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if path.nlink() != 1 || path.dev() != fd.dev() || path.ino() != fd.ino() {
            return Err(Uncertain);
        }
    }
    Ok(())
}

// Only the acquiring process may use or release this lock. A concurrent Git
// fork can retain a duplicate of the open file description until exec, so
// closing the owner's descriptor alone need not release the OS lease.
struct SlotLock {
    pid: u32,
    file: Mutex<File>,
}

impl SlotLock {
    fn handle(&self) -> Result<MutexGuard<'_, File>> {
        if self.pid != std::process::id() {
            return Err(Scope);
        }
        self.file.lock().map_err(|_| Uncertain)
    }

    fn save(&self, mark: &Mark) -> Result<()> {
        let mut file = self.handle()?;
        write(&mut file, mark)
    }
}

impl Drop for SlotLock {
    fn drop(&mut self) {
        if self.pid == std::process::id() {
            // A poisoned writer leaves its mark for reconciliation, not an
            // inherited lock. Never change, clear or remove a marker here.
            let file = self.file.get_mut().unwrap_or_else(|e| e.into_inner());
            let _ = file.unlock();
        }
    }
}

fn lock(slot: &Path, create: bool) -> Result<(SlotLock, Option<Mark>)> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(3); // Allow read/write contenders but deny rename/delete.
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let (file, fresh) = match fs::symlink_metadata(slot) {
        Ok(m) if m.is_file() && canonical(slot)? == slot => (options.open(slot)?, false),
        Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
            (options.create_new(true).open(slot)?, true)
        }
        _ => return Err(Uncertain),
    };
    file.try_lock().map_err(|e| match e {
        fs::TryLockError::WouldBlock => Busy,
        fs::TryLockError::Error(_) => Uncertain,
    })?;
    // Arm only on success, before any fallible metadata or journal checks.
    let held = SlotLock {
        pid: std::process::id(),
        file: Mutex::new(file),
    };
    let prior = {
        let mut file = held.handle()?;
        attached(&file, slot)?;
        if fresh {
            None
        } else {
            Some(read(&mut file)?)
        }
    };
    Ok((held, prior))
}

fn read(file: &mut File) -> Result<Mark> {
    file.rewind()?;
    let mut bytes = Vec::new();
    file.take(513).read_to_end(&mut bytes)?;
    if bytes.len() > 512 {
        return Err(Uncertain);
    }
    let mark: Mark = serde_json::from_slice(&bytes).map_err(|_| Uncertain)?;
    if mark.generation == 0
        || [&mark.binding, &mark.task, &mark.receipt]
            .iter()
            .any(|v| !v.starts_with("sha256:") || !crate::digest(v))
    {
        return Err(Uncertain);
    }
    Ok(mark)
}

fn write(file: &mut File, mark: &Mark) -> Result<()> {
    let bytes = serde_json::to_vec(mark).map_err(|_| Uncertain)?;
    file.rewind()?;
    file.write_all(&bytes)?;
    file.set_len(bytes.len() as u64)?;
    file.sync_all()?;
    if read(file)? != *mark {
        return Err(Uncertain);
    }
    Ok(())
}

/// Not clonable or serializable. Dropping releases the OS handle but leaves
/// the uncertainty marker; only an explicit, exact release clears that state.
pub struct Custody {
    registration: Registration,
    slot: PathBuf,
    mark: Mark,
    lease: Option<SlotLock>,
}

impl Custody {
    pub fn acquire(registration: Registration) -> Result<Self> {
        if registration.expires <= Instant::now() {
            return Err(Expired);
        }
        let mark = registration.mark()?;
        let slot = registration.slot(true)?;
        let (lease, prior) = lock(&slot, true)?;
        if let Some(previous) = prior {
            if previous.binding != mark.binding {
                return Err(Scope);
            }
            if previous.held {
                return Err(Uncertain);
            }
            if previous.receipt == mark.receipt
                || (previous.task == mark.task && previous.generation > mark.generation)
            {
                return Err(Scope);
            }
        }
        lease.save(&mark)?;
        let mut held = Self {
            registration,
            slot,
            mark,
            lease: Some(lease),
        };
        let r = &held.registration;
        if let Err(reason) = held.verify(&r.owner, &r.project_id, &r.task, r.generation) {
            // No capability was delivered. Retire only our own exact record;
            // any uncertainty leaves the marker for explicit reconciliation.
            held.check(&r.owner, &r.project_id, &r.task, r.generation)?;
            held.retire()?;
            return Err(reason);
        }
        Ok(held)
    }

    pub fn worktree_id(&self) -> &str {
        &self.registration.worktree_id
    }
    pub fn repository(&self) -> &Path {
        &self.registration.repository
    }
    pub fn receipt(&self) -> &str {
        &self.mark.receipt
    }

    fn check(&self, owner: &str, project_id: &str, task: &str, generation: u64) -> Result<()> {
        let r = &self.registration;
        if r.owner != owner
            || r.project_id != project_id
            || r.task != task
            || r.generation != generation
        {
            return Err(Scope);
        }
        let mut file = self.lease.as_ref().ok_or(Scope)?.handle()?;
        attached(&file, &self.slot)?;
        if read(&mut file)? != self.mark {
            return Err(Uncertain);
        }
        Ok(())
    }

    /// Local pin, held handle, marker and deadline only. Not a Git observation.
    pub fn live(&self, owner: &str, project_id: &str, task: &str, generation: u64) -> bool {
        self.check(owner, project_id, task, generation).is_ok()
            && Instant::now() < self.registration.expires
    }

    /// Run on a blocking worker before admission. Recheck live under owner CAS.
    pub fn verify(&self, owner: &str, project_id: &str, task: &str, generation: u64) -> Result<()> {
        self.check(owner, project_id, task, generation)?;
        if Instant::now() >= self.registration.expires {
            return Err(Expired);
        }
        if self.registration.slot(true)? != self.slot {
            return Err(Uncertain);
        }
        self.check(owner, project_id, task, generation)?;
        if Instant::now() >= self.registration.expires {
            return Err(Expired);
        }
        Ok(())
    }

    /// Call only after the host has fenced work and confirmed quiescence.
    /// Expiry disables admission but never prevents the exact owner releasing.
    pub fn release(
        &mut self,
        owner: &str,
        project_id: &str,
        task: &str,
        generation: u64,
    ) -> Result<()> {
        self.check(owner, project_id, task, generation)?;
        self.retire()
    }

    fn retire(&mut self) -> Result<()> {
        let lease = self.lease.take().ok_or(Scope)?;
        self.mark.held = false;
        lease.save(&self.mark)
    }

    /// Explicit recovery only after independent process reconciliation. An
    /// exact prior record, pristine matching HEAD and OS lock are all required.
    /// This retires the old receipt; it does not issue a new grant.
    pub fn reconcile(registration: &Registration, previous_receipt: &str) -> Result<()> {
        let mut mark = registration.mark()?;
        if mark.receipt != previous_receipt {
            return Err(Scope);
        }
        let slot = registration.slot(false)?;
        let (lease, prior) = lock(&slot, false)?;
        if prior.as_ref() != Some(&mark) {
            return Err(Uncertain);
        }
        if registration.slot(true)? != slot {
            return Err(Uncertain);
        }
        let mut file = lease.handle()?;
        attached(&file, &slot)?;
        if read(&mut file)? != mark {
            return Err(Uncertain);
        }
        mark.held = false;
        write(&mut file, &mark)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn abandoned_mark_survives_while_a_copied_descriptor_cannot_hold_the_slot() {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "dreaming-slot-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let slot = root.join(SLOT);
        let mark = Mark {
            binding: sha256(b"owner"),
            task: sha256(b"task"),
            generation: 2,
            receipt: sha256(b"lease"),
            held: true,
        };
        let (first, prior) = lock(&slot, true).unwrap();
        assert!(prior.is_none());
        first.save(&mark).unwrap();
        // A fork before exec holds the same open file description, not ownership.
        let inherited = first.handle().unwrap().try_clone().unwrap();
        let foreign = SlotLock {
            pid: 0,
            file: Mutex::new(inherited.try_clone().unwrap()),
        };
        assert!(matches!(foreign.handle(), Err(Scope)));
        drop(foreign);
        assert!(matches!(lock(&slot, false), Err(Busy)));
        drop(first);
        let (successor, prior) = lock(&slot, false).unwrap();
        assert!(prior.as_ref() == Some(&mark));
        drop(inherited);
        assert!(matches!(lock(&slot, false), Err(Busy)));
        drop(successor);
        assert!(lock(&slot, false).unwrap().1.as_ref() == Some(&mark));
        fs::remove_file(slot).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
