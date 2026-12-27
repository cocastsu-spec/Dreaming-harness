use super::git::{rows, Git};
use std::{
    fs,
    io::{ErrorKind, Read},
    path::Path,
    time::{Duration, Instant},
};

const LIMIT: usize = 8 * 1024 * 1024;

pub(super) fn plain(path: &Path) -> Option<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes() & 0x400 != 0 {
                    return None;
                }
            }
            if m.is_file() || m.is_dir() {
                Some(Some(m))
            } else {
                None
            }
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Some(None),
        _ => None,
    }
}

pub(super) fn file(path: &Path, cap: usize) -> Option<Option<Vec<u8>>> {
    let Some(m) = plain(path)? else {
        return Some(None);
    };
    if !m.is_file() || m.len() > cap as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(1 + cap as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() == m.len() as usize).then_some(Some(bytes))
}

pub(super) fn dir(path: &Path) -> Option<()> {
    (plain(path)??.is_dir() && path.canonicalize().ok()?.as_path() == path).then_some(())
}

// Refuse linked checkouts, alternate object stores and redirecting filesystem
// entries. The provider may have changed the worktree since the last turn.
fn objects(path: &Path, depth: usize, budget: &mut usize, deadline: Instant) -> Option<()> {
    if depth > 2 {
        return None;
    }
    dir(path)?;
    for item in fs::read_dir(path).ok()? {
        *budget = budget.checked_sub(1)?;
        if Instant::now() >= deadline {
            return None;
        }
        let p = item.ok()?.path();
        if plain(&p)??.is_dir() {
            objects(&p, depth + 1, budget, deadline)?;
        }
    }
    Some(())
}

fn oid(raw: &[u8]) -> Option<Vec<u8>> {
    let raw = raw.strip_suffix(b"\n").unwrap_or(raw);
    (raw.len() == 40 && raw.iter().all(u8::is_ascii_hexdigit) && raw.iter().any(|b| *b != b'0'))
        .then(|| raw.to_vec())
}

// Support ordinary SHA-1 files/packed-refs only. Never translate damaged
// references to an unborn branch: that would silently change the comparison.
fn reference(name: &str) -> Option<()> {
    (name.len() <= 2048
        && name.starts_with("refs/")
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains(['\\', ':', '~', '^', '?', '*', '[', ' '])
        && !name.chars().any(char::is_control)
        && name.split('/').all(|p| {
            !p.is_empty() && !p.starts_with('.') && !p.ends_with('.') && !p.ends_with(".lock")
        }))
    .then_some(())
}

fn packed(root: &Path, target: Option<&str>) -> Option<Option<Vec<u8>>> {
    let Some(data) = file(&root.join("packed-refs"), LIMIT)? else {
        return Some(None);
    };
    let text = std::str::from_utf8(&data).ok()?.strip_suffix('\n')?;
    let mut result = None;
    let mut previous = None;
    let mut can_peel = false;
    for (i, line) in text.split('\n').enumerate() {
        if i >= 65536 {
            return None;
        }
        if let Some(features) = line.strip_prefix("# pack-refs with: ") {
            if i != 0
                || !features
                    .split_ascii_whitespace()
                    .all(|t| matches!(t, "peeled" | "fully-peeled" | "sorted"))
            {
                return None;
            }
            continue;
        }
        if let Some(hash) = line.strip_prefix('^') {
            if !can_peel {
                return None;
            }
            oid(hash.as_bytes())?;
            can_peel = false;
            continue;
        }
        let (hash, name) = line.split_once(' ')?;
        let object = oid(hash.as_bytes())?;
        reference(name)?;
        // Git's canonical file is sorted; refuse duplicates, ambiguous and
        // nonstandard files rather than make our own choice of winner.
        if previous.is_some_and(|p| p >= name) {
            return None;
        }
        previous = Some(name);
        can_peel = true;
        if Some(name) == target {
            result = Some(object);
        }
    }
    Some(result)
}

#[derive(PartialEq)]
pub(super) enum Head {
    Detached(Vec<u8>),
    Branch { name: String, tip: Option<Vec<u8>> },
}

impl Head {
    fn tip(&self) -> Option<&[u8]> {
        match self {
            Self::Detached(tip) => Some(tip),
            Self::Branch { tip, .. } => tip.as_deref(),
        }
    }
}

pub(super) fn resolve(root: &Path) -> Option<Option<Vec<u8>>> {
    Some(match read_head(root)? {
        Head::Detached(tip) => Some(tip),
        Head::Branch { tip, .. } => tip,
    })
}

fn read_head(root: &Path) -> Option<Head> {
    let head = file(&root.join("HEAD"), 2048)??;
    let Some(name) = head.strip_prefix(b"ref: ") else {
        packed(root, None)?;
        return Some(Head::Detached(oid(&head)?));
    };
    let name = std::str::from_utf8(name.strip_suffix(b"\n").unwrap_or(name)).ok()?;
    reference(name)?;
    let branch = name.strip_prefix("refs/heads/")?;
    let mut target = root.to_owned();
    for part in name.split('/') {
        target.push(part);
        plain(&target)?;
    }
    if plain(&root.join(format!("{name}.lock")))?.is_some() {
        return None;
    }
    let candidate = packed(root, Some(name))?;
    let tip = match file(&target, 128)? {
        Some(value) => Some(oid(&value)?),
        None => candidate,
    };
    Some(Head::Branch {
        name: branch.to_owned(),
        tip,
    })
}

// Keep this descriptor alive for one observation, not between separate status
// requests. A Git index can be atomically replaced with byte-identical contents.
// Comparing bytes alone would then accept two different underlying files.
#[derive(PartialEq)]
struct IndexSnapshot {
    file: same_file::Handle,
    bytes: Vec<u8>,
}

fn index_snapshot(path: &Path) -> Option<Option<IndexSnapshot>> {
    let Some(named) = plain(path)? else {
        return Some(None);
    };
    if !named.is_file() || named.len() > LIMIT as u64 {
        return None;
    }
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = same_file::Handle::from_file(options.open(path).ok()?).ok()?;
    let metadata = file.as_file().metadata().ok()?;
    if !metadata.is_file() || metadata.len() != named.len() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (named.dev(), named.ino()) != (metadata.dev(), metadata.ino()) {
            return None;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return None;
        }
    }
    let mut bytes = Vec::new();
    file.as_file()
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 != metadata.len() {
        return None;
    }
    Some(Some(IndexSnapshot { file, bytes }))
}

#[derive(PartialEq)]
struct Inputs {
    head: Head,
    index: Option<IndexSnapshot>,
    exclude: Option<Vec<u8>>,
    config: Vec<u8>,
}

fn snapshot(root: &Path) -> Option<Inputs> {
    dir(root)?;
    for path in ["objects", "objects/info", "info", "refs"] {
        let p = root.join(path);
        if plain(&p)?.is_some() {
            dir(&p)?;
        }
    }
    for path in [
        "commondir",
        "index.lock",
        "HEAD.lock",
        "packed-refs.lock",
        "shallow",
        "objects/info/alternates",
        "objects/info/http-alternates",
        "info/attributes",
        "info/sparse-checkout",
    ] {
        if plain(&root.join(path))?.is_some() {
            return None;
        }
    }
    Some(Inputs {
        head: read_head(root)?,
        index: index_snapshot(&root.join("index"))?,
        exclude: file(&root.join("info/exclude"), 128 * 1024)?,
        config: file(&root.join("config"), 128 * 1024)??,
    })
}

fn paths(git: &Git, data: &[u8], index: bool) -> Option<()> {
    for line in rows(data)? {
        if Instant::now() >= git.deadline {
            return None;
        }
        let record = if index {
            let (&flag, rest) = line.split_first()?;
            if flag != b'H' && flag != b'M' {
                return None;
            }
            rest.strip_prefix(b" ")?
        } else {
            line
        };
        if !record.starts_with(b"100644 ") && !record.starts_with(b"100755 ") {
            return None;
        }
        let raw = record.splitn(2, |b| *b == b'\t').nth(1)?;
        if !index {
            continue;
        }
        let path = std::str::from_utf8(raw).ok()?;
        // Validate every component before walking, including a suffix
        // below an absent path or a directory replaced by a regular file.
        if path.split('/').any(|part| {
            part.is_empty()
                || matches!(part, "." | ".." | ".git" | ".gitmodules")
                || part.contains(['\\', ':'])
        }) {
            return None;
        }
        let mut current = git.project.to_owned();
        for part in path.split('/') {
            current.push(part);
            // Once a checked component is missing or a regular file, its
            // descendants cannot exist. Do not probe below it (ENOTDIR).
            // plain() still rejects links, special files and other errors.
            match plain(&current)? {
                None => break,
                Some(metadata) if metadata.is_file() => break,
                Some(_) => {}
            }
        }
    }
    Some(())
}

// The shared Scratch guard only removes an empty directory. Track the exact
// files we create, including partially written ones. No recursive deletion,
// wildcard matching, links, or cleanup of any other child-created object.
struct Staging {
    created: Vec<(std::path::PathBuf, bool)>,
}

impl Staging {
    fn directory(&mut self, path: std::path::PathBuf) -> Option<()> {
        dir(path.parent()?)?;
        fs::create_dir(&path).ok()?;
        self.created.push((path, true));
        Some(())
    }

    fn write(&mut self, path: std::path::PathBuf, data: &[u8]) -> Option<()> {
        use std::io::Write;
        dir(path.parent()?)?;
        let mut out = fs::File::create_new(&path).ok()?;
        self.created.push((path, false));
        out.write_all(data).ok()
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        for (path, directory) in self.created.drain(..).rev() {
            if path.parent().and_then(dir).is_none() {
                continue;
            }
            let Some(Some(item)) = plain(&path) else {
                continue;
            };
            if directory && item.is_dir() {
                let _ = fs::remove_dir(path);
            } else if !directory && item.is_file() {
                let _ = fs::remove_file(path);
            }
        }
    }
}
// These are optional metadata from the already validated HEAD/index streams,
// not a content reader. Bound retained *capacity*, not merely length.
const MODE_STREAM_CAP: usize = 256 * 1024;

fn retain_mode_stream(raw: Vec<u8>) -> Option<Vec<u8>> {
    (raw.capacity() <= MODE_STREAM_CAP).then_some(raw)
}

#[derive(Clone, Copy)]
struct ModeRecord<'a> {
    path: &'a [u8],
    oid: &'a [u8],
    executable: bool,
}

fn mode_record(line: &[u8], index: bool) -> Option<ModeRecord<'_>> {
    let mut parts = line.splitn(2, |&b| b == b'\t');
    let mut fields = parts.next()?.split(|&b| b == b' ');
    let path = parts.next()?;
    if path.split(|&b| b == b'/').any(|p| {
        p.is_empty()
            || matches!(p, b"." | b".." | b".git" | b".gitmodules")
            || p.contains(&b'\\')
            || p.contains(&b':')
    }) {
        return None;
    }
    if index && fields.next()? != b"H" {
        return None;
    }
    let executable = match fields.next()? {
        b"100644" => false,
        b"100755" => true,
        _ => return None,
    };
    if !index && fields.next()? != b"blob" {
        return None;
    }
    let oid = fields.next()?;
    if oid.len() != 40
        || !oid.iter().all(|&b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        || oid.iter().all(|&b| b == b'0')
        || (index && fields.next()? != b"0")
        || fields.next().is_some()
    {
        return None;
    }
    Some(ModeRecord {
        path,
        oid,
        executable,
    })
}

// Merge the complete sorted stream against at most 64 accepted display
// paths. Keep references only for those paths, never a map of all repo paths.
fn matching_records<'a>(
    raw: &'a [u8],
    index: bool,
    candidates: &[(usize, &[u8])],
    deadline: Instant,
) -> Option<[Option<ModeRecord<'a>>; 64]> {
    let mut found = [None; 64];
    let mut previous: Option<&[u8]> = None;
    let mut cursor = 0;
    for line in rows(raw)? {
        if Instant::now() >= deadline {
            return None;
        }
        let record = mode_record(line, index)?;
        if previous.is_some_and(|p| p >= record.path) {
            return None;
        }
        previous = Some(record.path);
        while cursor < candidates.len() && candidates[cursor].1 < record.path {
            cursor += 1;
        }
        if cursor < candidates.len() && candidates[cursor].1 == record.path {
            found[cursor] = Some(record);
            cursor += 1;
        }
    }
    Some(found)
}

pub(super) struct StagedModeMetadata {
    head: Vec<u8>,
    index: Vec<u8>,
    deadline: Instant,
}

#[derive(Clone, Copy)]
pub(super) enum StagedModeOnly {
    ExecutableBitAdded,
    ExecutableBitRemoved,
}

impl StagedModeOnly {
    pub(super) fn token(self) -> &'static str {
        match self {
            Self::ExecutableBitAdded => "executableBitAdded",
            Self::ExecutableBitRemoved => "executableBitRemoved",
        }
    }
}

impl StagedModeMetadata {
    pub(super) fn new(head: Vec<u8>, index: Vec<u8>, deadline: Instant) -> Option<Self> {
        Some(Self {
            head: retain_mode_stream(head)?,
            index: retain_mode_stream(index)?,
            deadline,
        })
    }

    pub(super) fn within_deadline(&self) -> bool {
        Instant::now() < self.deadline
    }

    pub(super) fn directions(
        &self,
        candidates: &mut [(usize, &[u8])],
    ) -> Option<Vec<(usize, StagedModeOnly)>> {
        if candidates.len() > 64 || Instant::now() >= self.deadline {
            return None;
        }
        candidates.sort_unstable_by(|a, b| a.1.cmp(b.1));
        if candidates.windows(2).any(|w| w[0].1 >= w[1].1) {
            return None;
        }
        let head = matching_records(&self.head, false, candidates, self.deadline)?;
        let index = matching_records(&self.index, true, candidates, self.deadline)?;
        let mut directions = Vec::new();
        for (slot, &(row, _)) in candidates.iter().enumerate() {
            if Instant::now() >= self.deadline {
                return None;
            }
            let (h, i) = (head[slot]?, index[slot]?);
            if h.oid == i.oid {
                // Raw X=M cannot describe a changed staged regular file
                // whose HEAD/index OID and Git mode both stayed identical.
                if h.executable == i.executable {
                    return None;
                }
                directions.push((
                    row,
                    if i.executable {
                        StagedModeOnly::ExecutableBitAdded
                    } else {
                        StagedModeOnly::ExecutableBitRemoved
                    },
                ));
            }
        }
        // Publish no partial annotation when optional validation cannot finish.
        (Instant::now() < self.deadline).then_some(directions)
    }
}

pub(super) fn read(
    project: &Path,
    program: &Path,
    scratch: &Path,
) -> Option<(Head, Vec<u8>, Option<StagedModeMetadata>)> {
    let git = Git {
        project,
        program,
        scratch,
        deadline: Instant::now() + Duration::from_secs(5),
    };
    dir(project)?;
    let root = project.join(".git");
    let before = snapshot(&root)?;
    if plain(&project.join(".gitmodules"))?.is_some() {
        return None;
    }
    objects(&root.join("objects"), 0, &mut 65536, git.deadline)?;
    let mut staged = Staging {
        created: Vec::new(),
    };
    staged.directory(scratch.join("refs"))?;
    staged.directory(scratch.join("info"))?;
    staged.write(
        scratch.join("HEAD"),
        before.head.tip().unwrap_or(b"ref: refs/heads/unborn\n"),
    )?;
    if let Some(index) = &before.index {
        staged.write(scratch.join("index"), &index.bytes)?;
    }
    if let Some(exclude) = &before.exclude {
        staged.write(scratch.join("info/exclude"), exclude)?;
    }
    staged.write(scratch.join("config"), git.policy()?.as_bytes())?;
    let head_tree = if before.head.tip().is_some() {
        let raw = git.read(&["ls-tree", "-rz", "HEAD", "--"], LIMIT)?;
        paths(&git, &raw, false)?;
        retain_mode_stream(raw)
    } else {
        None
    };
    let index_rows = git.read(&["ls-files", "--stage", "-v", "-z", "--"], LIMIT)?;
    paths(&git, &index_rows, true)?;
    // Mandatory scans retain their original LIMIT and failure behavior. Any
    // over-cap optional stream is dropped before the status command.
    let mode_metadata = head_tree
        .and_then(|head| StagedModeMetadata::new(head, index_rows, git.deadline));
    let bytes = git.read(
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--no-renames",
            "--ignore-submodules=all",
            "--",
        ],
        LIMIT,
    )?;
    // Detect branch switches even at the same tip, ref changes, and a change
    // in either index contents or its physical file during this one scan.
    // This does not detect concurrent arbitrary content edits.
    // This is an observation, not an atomic snapshot of a live worktree.
    if before != snapshot(&root)? || Instant::now() >= git.deadline {
        return None;
    }
    Some((before.head, bytes, mode_metadata))
}

#[test]
#[cfg(target_os = "linux")]
fn cleanup_does_not_follow_replaced_directory() {
    use std::os::unix::fs::symlink;
    let p = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let root = p.path().join("info");
    let mut staged = Staging { created: vec![] };
    staged.directory(root.clone()).unwrap();
    staged.write(root.join("exclude"), b"temporary").unwrap();
    fs::rename(&root, p.path().join("moved")).unwrap();
    fs::write(other.path().join("exclude"), b"untouched").unwrap();
    symlink(other.path(), &root).unwrap();
    drop(staged);
    assert_eq!(
        fs::read(other.path().join("exclude")).unwrap(),
        b"untouched"
    );
    assert!(root.is_symlink());
}

#[test]
#[cfg(target_os = "linux")]
fn path_walk_stops_at_plain_file_or_missing_but_validates_the_entire_path() {
    use std::os::unix::fs::symlink;
    let project = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::write(root.join("regular"), b"fixture").unwrap();
    fs::create_dir(root.join("dir")).unwrap();
    fs::write(root.join("dir/leaf"), b"fixture").unwrap();
    symlink(root.join("dir"), root.join("linked")).unwrap();
    let git = Git {
        program: Path::new("/usr/bin/git"),
        scratch: scratch.path(),
        project: root,
        deadline: Instant::now() + Duration::from_secs(5),
    };
    // Exercise only the existing index preflight; no Git subprocess.
    let checked = |path: &str| {
        let record = format!("H 100644 {} 0\t{path}\0", "a".repeat(40));
        paths(&git, record.as_bytes(), true)
    };
    for path in ["regular", "regular/leaf", "missing/leaf", "dir/leaf"] {
        assert_eq!(checked(path), Some(()));
    }
    for prefix in ["regular", "missing"] {
        for suffix in ["../leaf", "./leaf", ".git/HEAD", ".gitmodules", "", "a//b", "colon:name", "back\\slash"] {
            assert_eq!(checked(&format!("{prefix}/{suffix}")), None);
        }
    }
    assert_eq!(checked("linked/leaf"), None);
}
