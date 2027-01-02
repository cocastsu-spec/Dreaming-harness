// Run from tools/team02-loose-replay in a disposable checkout; the decoder is adjacent.
#[path = "../../crates/server/src/changes/local_file_diff.rs"]
mod local_file_diff;
#[allow(dead_code)]
#[path = "../../crates/server/src/changes/staged_diff.rs"]
mod staged_diff;
#[allow(dead_code)]
#[path = "../../crates/server/src/changes/staged_ticket.rs"]
mod staged_ticket;
#[path = "staged_loose.rs"]
mod staged_loose;

use staged_diff::{preview, Binding, Entry, Grant, IndexEntry, Oid, Preview, Rejection};
use staged_loose::{Counts, Decoded, Decoder, FrozenObject, FrozenPair, Limits, LooseReader, Topology};
use staged_ticket::{Refusal, TicketGuard};
use std::{cell::Cell, fs, io::Write, path::{Path, PathBuf}, process::{Command, Stdio},
          time::{Duration, Instant, SystemTime, UNIX_EPOCH}};

const FILE: &str = "selected.txt";
const HEAD_TEXT: &[u8] = b"same committed text\n";
const STAGED_TEXT: &[u8] = b"same staged edit\n";
thread_local! { static GIT_CALLS: Cell<u32> = const { Cell::new(0) }; }
const GRANT: Grant = Grant { checkout: 10, generation: 11 };

fn oid(hex: &str) -> Oid {
    assert_eq!(hex.len(), 40);
    let mut raw = [0; 20];
    for (i, b) in raw.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap();
    }
    Oid(raw)
}
fn hex(oid: Oid) -> String { oid.0.iter().map(|b| format!("{b:02x}")).collect() }
fn text(bytes: &[u8]) -> &str { std::str::from_utf8(bytes).unwrap().trim() }

fn git(dir: &Path, args: &[&str]) -> Vec<u8> {
    GIT_CALLS.with(|n| n.set(n.get() + 1));
    let res = Command::new("/usr/bin/git")
        .env_clear().env("LC_ALL", "C").env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0").env("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z").current_dir(dir)
        .args(["--no-pager", "--no-optional-locks", "--no-lazy-fetch", "--literal-pathspecs",
               "-c", "core.hooksPath=/dev/null", "-c", "core.autocrlf=false",
               "-c", "commit.gpgSign=false", "-c", "user.name=Fixture",
               "-c", "user.email=fixture@example.invalid"])
        .args(args).output().unwrap();
    assert!(res.status.success(), "synthetic Git fixture: {}", args[0]);
    res.stdout
}

#[derive(Clone, Copy)]
enum Storage { Loose, PackedHead }

struct Scratch {
    root: PathBuf,
    binding: Binding,
    ids: [Oid; 2],
    raw: [Option<Vec<u8>>; 2],
    packed_blobs: Vec<String>,
}
impl Scratch {
    fn create(storage: Storage, old: &[u8], new: &[u8]) -> Self {
        let ns = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("ea883-loose-fixture-{}-{ns}", std::process::id()));
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "--template=", "--object-format=sha1", "-b", "main"]);
        fs::write(root.join(FILE), old).unwrap();
        git(&root, &["add", "--", FILE]);
        git(&root, &["commit", "-qm", "synthetic HEAD"]);
        if matches!(storage, Storage::PackedHead) {
            // Read-only preview is not running here. This creates the physical
            // packed-only condition before the staged blob even exists.
            git(&root, &["repack", "-ad"]);
            git(&root, &["prune-packed"]);
        }
        fs::write(root.join(FILE), new).unwrap();
        git(&root, &["add", "--", FILE]);
        fs::write(root.join(FILE), b"not staged and not read by adapter\n").unwrap();
        let head = oid(text(&git(&root, &["rev-parse", "HEAD"])));
        let index = root.join(".git/index");
        let index_revision = oid(text(&git(&root, &["hash-object", "--no-filters", "--", index.to_str().unwrap()])));
        let old_row_bytes = git(&root, &["ls-tree", "HEAD", "--", FILE]);
        let new_row_bytes = git(&root, &["ls-files", "--stage", "--", FILE]);
        let old_row: Vec<_> = text(&old_row_bytes).split_whitespace().collect();
        let new_row: Vec<_> = text(&new_row_bytes).split_whitespace().collect();
        assert_eq!((old_row[0], old_row[1], old_row[3]), ("100644", "blob", FILE));
        assert_eq!((new_row[0], new_row[2], new_row[3]), ("100644", "0", FILE));
        let ids = [oid(old_row[2]), oid(new_row[1])];
        let raw = ids.map(|id| {
            let name = hex(id);
            let path = root.join(".git/objects").join(&name[..2]).join(&name[2..]);
            if !path.exists() { return None; }
            assert!(fs::symlink_metadata(&path).unwrap().is_file());
            // Fixture freeze reads whole bounded compressed files from the known
            // freshly created repository, before the test ever calls the adapter.
            assert!(fs::metadata(&path).unwrap().len() <= 128 * 1024);
            Some(fs::read(path).unwrap())
        });
        let packed_blobs = fs::read_dir(root.join(".git/objects/pack")).unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|file| file.extension().is_some_and(|ext| ext == "idx"))
            .flat_map(|idx| {
                let verified = git(&root, &["verify-pack", "-v", idx.to_str().unwrap()]);
                text(&verified).lines().filter_map(|line| {
                    let mut row = line.split_whitespace();
                    let id = row.next()?;
                    (id.len() == 40 && row.next() == Some("blob")).then(|| id.to_owned())
                }).collect::<Vec<_>>()
            }).collect();
        let binding = Binding {
            grant: GRANT, row: 3, view_epoch: 4, head, index_revision,
            committed: Some(Entry { oid: ids[0], mode: 0o100644 }),
            indexed: IndexEntry::Stage0(Entry { oid: ids[1], mode: 0o100644 }),
        };
        Self { root, binding, ids, raw, packed_blobs }
    }
    fn pair(&self) -> FrozenPair<'_> {
        FrozenPair {
            binding: self.binding,
            topology: Topology { both_primary_loose: self.raw.iter().all(Option::is_some), ..Default::default() },
            objects: [
                FrozenObject { oid: self.ids[0], compressed: self.raw[0].as_deref().unwrap_or_default() },
                FrozenObject { oid: self.ids[1], compressed: self.raw[1].as_deref().unwrap_or_default() },
            ],
        }
    }
    fn snapshot(&self) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        (git(&self.root, &["show-ref", "--head"]), fs::read(self.root.join(".git/index")).unwrap(),
         fs::read(self.root.join(FILE)).unwrap())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.root); }
}

#[derive(Debug)]
struct Phase {
    mode: &'static str,
    counts: Option<Counts>,
}
struct Python<'a>(&'a mut Vec<Phase>);
impl Python<'_> {
    fn run(
        &mut self, mode: &'static str, oid_hex: &str, raw: &[u8], lim: Limits, out: &mut [u8],
    ) -> Result<Decoded, Rejection> {
        self.0.push(Phase { mode, counts: None });
        let ms = lim.deadline.saturating_duration_since(Instant::now()).as_millis();
        let mut child = Command::new("/usr/bin/python3")
            .env_clear().arg("-I").arg("loose_fixture.py")
            .args([mode, oid_hex, &lim.compressed.to_string(), &lim.header.to_string(),
                   &lim.body.to_string(), &ms.to_string()])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().map_err(|_| Rejection::Unavailable)?;
        let mut stdin = child.stdin.take().ok_or(Rejection::Unavailable)?;
        let result = std::thread::scope(|scope| {
            scope.spawn(move || {
                // Header decoder may exit after the prefix; nothing in this
                // pipe is an OS-level measure of bytes loaded during freezing.
                let _ = stdin.write_all(raw);
            });
            child.wait_with_output()
        }).map_err(|_| Rejection::Unavailable)?;
        if !result.status.success() { return Err(Rejection::Unavailable); }
        let at = result.stdout.iter().position(|b| *b == b'\n').ok_or(Rejection::Unavailable)?;
        let mut fields = text(&result.stdout[..at]).split_whitespace()
            .map(|n| n.parse::<usize>().map_err(|_| Rejection::Unavailable));
        let mut count = || fields.next().ok_or(Rejection::Unavailable)?;
        let counts = Counts { compressed: count()?, header: count()?, body: count()? };
        let data = &result.stdout[at + 1..];
        if counts.header > lim.header || counts.body > out.len()
            || counts.header.saturating_add(counts.body) != data.len() {
            return Err(Rejection::Unavailable);
        }
        out[..counts.body].copy_from_slice(&data[counts.header..]);
        self.0.last_mut().unwrap().counts = Some(counts);
        Ok(Decoded { header: data[..counts.header].to_vec(), counts })
    }
}
impl Decoder for Python<'_> {
    fn header(&mut self, raw: &[u8], lim: Limits) -> Result<Decoded, Rejection> {
        self.run("header", "-", raw, lim, &mut [])
    }
    fn body(&mut self, object: &FrozenObject<'_>, lim: Limits, out: &mut [u8]) -> Result<Decoded, Rejection> {
        self.run("body", &hex(object.oid), object.compressed, lim, out)
    }
}

fn guarded(
    pair: FrozenPair<'_>, events: &mut Vec<Phase>, revoke_before_claim: bool,
    pre_release: impl FnOnce(&TicketGuard, &staged_ticket::Session, &Result<Preview, Rejection>, &Cell<Option<Binding>>),
) -> Result<Result<Preview, Rejection>, Refusal> {
    let now = pair.binding;
    let (guard, session) = TicketGuard::new();
    guard.set_grant(&session, Some(now.grant)).unwrap();
    let ticket = guard.issue(&session, now).unwrap();
    if revoke_before_claim { guard.set_grant(&session, None).unwrap(); }
    let claim = guard.claim(&session, &ticket)?;
    let observed = Cell::new(Some(now));
    let fresh = || Ok(observed.get());
    let inner = LooseReader::new(pair, Python(events), fresh, Instant::now() + Duration::from_secs(3))
        .and_then(|mut r| preview(claim.binding(), &mut r));
    pre_release(&guard, &session, &inner, &observed);
    // Test-only owner snapshot source. This does not serialize filesystem
    // mutation with a desktop release; the guard orders its own authority only.
    let result = match fresh() {
        Ok(Some(b)) if b == now => inner,
        Ok(Some(b)) if b.grant == now.grant => Err(Rejection::Stale),
        Ok(_) => Err(Rejection::Denied),
        Err(err) => Err(err),
    };
    claim.release(result)
}

fn staged_oracle(r: &Scratch) -> Vec<u8> {
    // Independent control; never called from guarded or its decoder.
    git(&r.root, &["diff", "--cached", "--no-ext-diff", "--no-textconv", "--no-color", "--", FILE])
}

fn stage(
    r: &Scratch, events: &mut Vec<Phase>, revoke_before_claim: bool,
) -> Result<Result<Preview, Rejection>, Refusal> {
    let calls = GIT_CALLS.get();
    let out = guarded(r.pair(), events, revoke_before_claim, |_, _, _, _| {});
    assert_eq!(GIT_CALLS.get(), calls, "a preview must not run Git or fallback");
    out
}

#[test]
fn same_staged_edit_and_oids_different_physical_storage() {
    let loose = Scratch::create(Storage::Loose, HEAD_TEXT, STAGED_TEXT);
    let packed = Scratch::create(Storage::PackedHead, HEAD_TEXT, STAGED_TEXT);
    assert!(loose.binding.head == packed.binding.head);
    assert!(loose.ids == packed.ids);
    assert!(loose.raw.iter().all(Option::is_some) && loose.packed_blobs.is_empty());
    assert!(packed.raw[0].is_none() && packed.raw[1].is_some());
    assert!(packed.packed_blobs.contains(&hex(packed.ids[0])));
    assert!(!packed.packed_blobs.contains(&hex(packed.ids[1])));
    let baseline = (loose.snapshot(), packed.snapshot());

    let a = staged_oracle(&loose);
    let b = staged_oracle(&packed);
    assert_eq!(a, b, "fixture Git's exact staged diff must match");
    assert!(a.ends_with(b"-same committed text\n+same staged edit\n"));
    let mut counts = vec![];
    let Ok(Ok(Preview::Edits(edits))) = stage(&loose, &mut counts, false) else {
        panic!("both loose must produce one edit");
    };
    assert_eq!(edits.len(), 1);
    assert_eq!((edits[0].before_line, edits[0].after_line), (1, 1));
    assert_eq!(edits[0].removed.as_bytes(), HEAD_TEXT);
    assert_eq!(edits[0].added.as_bytes(), STAGED_TEXT);
    assert_eq!(counts.iter().map(|x| x.mode).collect::<Vec<_>>(), ["header", "header", "body", "body"]);
    for (i, phase) in counts.iter().enumerate() {
        let c = phase.counts.unwrap();
        assert!(c.compressed > 0);
        if i < 2 { assert_eq!(c.body, 0); }
        println!("loose {} compressed_fetched={} decoded_header={} decoded_body={}",
                 phase.mode, c.compressed, c.header, c.body);
    }

    counts.clear();
    assert_eq!(stage(&packed, &mut counts, false), Ok(Err(Rejection::Unsupported)));
    assert!(counts.is_empty(), "packed case must not request header, body or fallback");
    assert_eq!(baseline, (loose.snapshot(), packed.snapshot()));
    println!("synthetic commit={} HEAD_blob={} stage0={}",
             hex(loose.binding.head), hex(loose.ids[0]), hex(loose.ids[1]));
    println!("byte-identical nonempty Git oracle={} bytes; packed HEAD exact OID in verify-pack; stage0 loose only",
             a.len());
    println!("loose=Edits(1); packed=Unsupported; packed header_calls=0 body_calls=0 fallback_git_calls=0; refs/index/worktree unchanged");
}

#[test]
fn empty_and_revoked_are_distinct_from_packed() {
    let empty = Scratch::create(Storage::Loose, HEAD_TEXT, HEAD_TEXT);
    assert!(empty.raw.iter().all(Option::is_some));
    assert!(staged_oracle(&empty).is_empty());
    let empty_before = empty.snapshot();
    let mut counts = vec![];
    assert_eq!(stage(&empty, &mut counts, false), Ok(Ok(Preview::Unchanged)));
    assert_eq!(counts.iter().map(|x| x.mode).collect::<Vec<_>>(), ["header", "header", "body", "body"]);
    assert_eq!(empty.snapshot(), empty_before);

    let changed = Scratch::create(Storage::Loose, HEAD_TEXT, STAGED_TEXT);
    assert!(!staged_oracle(&changed).is_empty());
    let changed_before = changed.snapshot();
    counts.clear();
    assert_eq!(stage(&changed, &mut counts, true), Err(Refusal::Denied));
    assert!(counts.is_empty());
    assert_eq!(changed.snapshot(), changed_before);
    println!("empty=Unchanged; revoked=Denied (before claim, no decoder/Git); neither is packed=Unsupported");
}
