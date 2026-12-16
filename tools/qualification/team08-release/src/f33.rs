//! F33: inspect fixed local artifact roles against independently supplied
//! expectations. This is not packaging, attestation or dependency resolution.
//! Use a private staging directory, not a directory writable by another user.

const SCHEMA: &str = "schema=team08-f33-v1";
const INPUT_LIMIT: usize = 4096;
const MIB: u64 = 1024 * 1024;
const PACKAGE_ROLE: usize = 0;

struct Role {
    label: &'static str,
    filename: &'static str,
    limit: u64,
}

const ROLES: [Role; 6] = [
    Role { label: "package", filename: "Dreaming-Windows-x64.zip", limit: 128 * MIB },
    Role { label: "exe", filename: "Dreaming.exe", limit: 96 * MIB },
    Role { label: "loader", filename: "WebView2Loader.dll", limit: 16 * MIB },
    Role { label: "wasm", filename: "dreaming_web_bg.wasm", limit: 16 * MIB },
    Role { label: "root_lock", filename: "Cargo.lock", limit: 4 * MIB },
    Role { label: "desktop_lock", filename: "desktop.Cargo.lock", limit: 4 * MIB },
];

#[derive(Clone, Copy)]
struct Expected {
    size: u64,
    sha256: [u8; 32],
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum State {
    Match,
    Red,
    Missing,
    NotRun,
}

type Expectations = [Option<Expected>; ROLES.len()];

fn decode_sha256(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let nibble = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let mut digest = [0; 32];
    for (pair, slot) in s.as_bytes().chunks_exact(2).zip(digest.iter_mut()) {
        *slot = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(digest)
}

fn parse(input: &str) -> Result<Expectations, &'static str> {
    if input.len() > INPUT_LIMIT {
        return Err("f33_expectations_too_large");
    }
    let mut out = [None; ROLES.len()];
    let mut lines = input.lines();
    if lines.next() != Some(SCHEMA) {
        return Err("f33_invalid_schema");
    }
    for line in lines {
        let mut columns = line.split('\t');
        let (Some(label), Some(size), Some(sha), None) =
            (columns.next(), columns.next(), columns.next(), columns.next())
        else {
            return Err("f33_invalid_row");
        };
        let index = ROLES
            .iter()
            .position(|r| r.label == label)
            .ok_or("f33_invalid_role")?;
        if out[index].is_some() {
            return Err("f33_duplicate_role");
        }
        if size.is_empty() || !size.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err("f33_invalid_size");
        }
        let size: u64 = size.parse().map_err(|_| "f33_invalid_size")?;
        if size == 0 || size > ROLES[index].limit {
            return Err("f33_invalid_size");
        }
        let sha256 = decode_sha256(sha).ok_or("f33_invalid_sha256")?;
        out[index] = Some(Expected { size, sha256 });
    }
    Ok(out)
}

fn report(status: &'static str, states: [State; ROLES.len()]) -> String {
    let mut out = String::from("status=");
    out.push_str(status);
    out.push_str("\nscope=LOCAL_FILE_IDENTITY_ONLY\n");
    for (role, state) in ROLES.iter().zip(states) {
        out.push_str(role.label);
        out.push('=');
        out.push_str(match state {
            State::Match => "MATCH",
            State::Red => "RED",
            State::Missing => "INCOMPLETE",
            State::NotRun => "NOT_RUN",
        });
        out.push('\n');
    }
    out.push_str("package_content=NOT_RUN\nstaging_custody=TEAM02_REQUIRED\n\
                  dependency_graph=NOT_RUN\nprovenance_policy=NOT_RUN\nsignature_trust=NOT_RUN\nwindows_runtime=NOT_RUN\n");
    out
}

/// Input: schema line then six tab-separated role, decimal size, lowercase
/// SHA-256 rows. Arguments: a private artifact staging directory and the
/// independently supplied package SHA-256 from the verified outer envelope.
/// No file names or trust inputs are inferred from the unsigned artifacts.
pub fn check(input: &str, args: &[String]) -> Result<String, &'static str> {
    let [dir, outer_package_sha] = args else {
        return Err("f33_expected_directory_and_outer_digest");
    };
    if dir.is_empty() {
        return Err("f33_expected_directory_and_outer_digest");
    }
    let outer_package_sha = decode_sha256(outer_package_sha)
        .filter(|digest| digest.iter().any(|byte| *byte != 0))
        .ok_or("f33_invalid_outer_package_digest")?;
    let pending = [State::NotRun; ROLES.len()];
    if input.is_empty() {
        return Ok(report("INCOMPLETE", pending));
    }
    let expected = parse(input)?;
    // Bind the package row to the outer candidate before opening any path.
    if expected[PACKAGE_ROLE].is_some_and(|row| row.sha256 != outer_package_sha) {
        return Err("f33_outer_package_digest_mismatch");
    }
    if expected.iter().any(Option::is_none) {
        return Ok(report("INCOMPLETE", pending));
    }
    let Some(states) = local::inspect(dir, expected) else {
        return Ok(report("NOT_RUN", pending));
    };
    let status = if states.contains(&State::Red) {
        "RED"
    } else if states.contains(&State::Missing) {
        "INCOMPLETE"
    } else if states.iter().all(|state| *state == State::Match) {
        "READY"
    } else {
        "NOT_RUN"
    };
    Ok(report(status, states))
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod local {
    use super::{Expected, Expectations, Role, State, ROLES};
    use sha2::{Digest, Sha256};
    use std::env;
    use std::fs::{self, File, Metadata, OpenOptions};
    use std::io::{self, Read};
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Component, Path, PathBuf};

    // Linux x86_64 UAPI flags only. O_PATH avoids opening a device or FIFO
    // for reading before its type has been verified; a link itself may be the
    // result of O_PATH|O_NOFOLLOW, so the type checks below are mandatory.
    const O_PATH: i32 = 0o10000000;
    const O_NOFOLLOW: i32 = 0o400000;
    const O_DIRECTORY: i32 = 0o200000;
    const CHUNK: usize = 32 * 1024;

    fn fd_path(f: &File) -> PathBuf {
        Path::new("/proc/self/fd").join(f.as_raw_fd().to_string())
    }

    fn open_path(path: &Path, directory: bool) -> io::Result<File> {
        let constraint = if directory { O_DIRECTORY } else { 0 };
        OpenOptions::new()
            .read(true)
            .custom_flags(O_PATH | O_NOFOLLOW | constraint)
            .open(path)
    }

    fn typed_error(e: io::Error) -> State {
        if e.kind() == io::ErrorKind::NotFound { State::Missing } else { State::Red }
    }

    fn checked_root(path: &Path) -> Result<(File, PathBuf), State> {
        let absolute = if path.is_absolute() {
            path.to_owned()
        } else {
            env::current_dir().map_err(|_| State::Red)?.join(path)
        };
        let mut anchor = open_path(Path::new("/"), true).map_err(|_| State::Red)?;
        let mut normalized = PathBuf::from("/");
        for component in absolute.components() {
            match component {
                Component::RootDir | Component::CurDir => {}
                Component::Normal(part) => {
                    // Each step is relative to an open parent, not to a
                    // pathname looked up again after validation.
                    anchor = open_path(&fd_path(&anchor).join(part), true)
                        .map_err(typed_error)?;
                    normalized.push(part);
                }
                _ => return Err(State::Red), // parent traversal is never accepted
            }
        }
        if normalized == Path::new("/")
            || !anchor.metadata().map_err(|_| State::Red)?.is_dir()
            || fs::read_link(fd_path(&anchor)).map_err(|_| State::Red)? != normalized
        {
            return Err(State::Red);
        }
        Ok((anchor, normalized))
    }

    fn regular_single_link(meta: &Metadata) -> bool {
        meta.is_file() && meta.nlink() == 1
    }

    fn same_snapshot(a: &Metadata, b: &Metadata) -> bool {
        regular_single_link(a)
            && regular_single_link(b)
            && (a.dev(), a.ino(), a.len()) == (b.dev(), b.ino(), b.len())
            && (a.mtime(), a.mtime_nsec(), a.ctime(), a.ctime_nsec())
                == (b.mtime(), b.mtime_nsec(), b.ctime(), b.ctime_nsec())
    }

    fn inspect_file(root: &File, root_path: &Path, role: &Role, expected: Expected) -> Result<(), State> {
        let resolved = root_path.join(role.filename);
        let candidate = open_path(&fd_path(root).join(role.filename), false)
            .map_err(typed_error)?;
        let before = candidate.metadata().map_err(|_| State::Red)?;
        if !regular_single_link(&before)
            || before.len() != expected.size
            || before.len() > role.limit
            || fs::read_link(fd_path(&candidate)).map_err(|_| State::Red)? != resolved
        {
            return Err(State::Red);
        }

        // Reopen the already checked inode through the kernel's fd reference,
        // never by its caller-selected filename. This intentionally follows
        // only the /proc/self/fd reference of the held local file descriptor.
        let file = File::open(fd_path(&candidate)).map_err(|_| State::Red)?;
        let opened = file.metadata().map_err(|_| State::Red)?;
        if !same_snapshot(&before, &opened) {
            return Err(State::Red);
        }
        let mut limited = (&file).take(expected.size + 1);
        let mut hash = Sha256::new();
        let mut bytes_read = 0;
        let mut buf = [0; CHUNK];
        loop {
            let n = match limited.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(State::Red),
            };
            bytes_read += n as u64;
            hash.update(&buf[..n]);
        }
        let after = file.metadata().map_err(|_| State::Red)?;
        let measured: [u8; 32] = hash.finalize().into();
        if bytes_read != expected.size
            || !same_snapshot(&opened, &after)
            || fs::read_link(fd_path(&candidate)).map_err(|_| State::Red)? != resolved
            || measured != expected.sha256
        {
            return Err(State::Red);
        }
        Ok(())
    }

    pub(super) fn inspect(dir: &str, expected: Expectations) -> Option<[State; ROLES.len()]> {
        // /proc/self/fd must be usable; do not fall back to a racy path open.
        if !Path::new("/proc/self/fd").is_dir() {
            return None;
        }
        let (root, path) = match checked_root(Path::new(dir)) {
            Ok(dir) => dir,
            Err(state) => return Some([state; ROLES.len()]),
        };
        let mut outcomes = [State::NotRun; ROLES.len()];
        for ((state, role), expected) in outcomes.iter_mut().zip(&ROLES).zip(expected) {
            if let Some(expected) = expected {
                *state = match inspect_file(&root, &path, role, expected) {
                    Ok(()) => State::Match,
                    Err(state) => state,
                };
            }
        }
        Some(outcomes)
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
mod local {
    use super::{Expectations, State, ROLES};

    pub(super) fn inspect(_: &str, _: Expectations) -> Option<[State; ROLES.len()]> {
        // Do not simulate platform-dependent no-follow behavior.
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Independently known hash of the three ASCII bytes "abc".
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn expected() -> String {
        let mut input = format!("{SCHEMA}\n");
        for role in &ROLES {
            input.push_str(&format!("{}\t3\t{ABC}\n", role.label));
        }
        input
    }

    #[test]
    fn parser_fails_closed() {
        assert_eq!(parse(&expected()).ok().unwrap().iter().flatten().count(), 6);
        for (input, code) in [
            (format!("{}package\t3\t{ABC}\n", expected()), "f33_duplicate_role"),
            (format!("{SCHEMA}\nsecret_marker\t3\t{ABC}"), "f33_invalid_role"),
            (format!("{SCHEMA}\nloader\t0\t{ABC}"), "f33_invalid_size"),
            (format!("{SCHEMA}\nloader\t18446744073709551615\t{ABC}"), "f33_invalid_size"),
            (format!("{SCHEMA}\nloader\t3\t{}", ABC.to_uppercase()), "f33_invalid_sha256"),
            (format!("{SCHEMA}\nloader\t3\t{ABC}\tignored"), "f33_invalid_row"),
        ] {
            assert_eq!(parse(&input).err(), Some(code));
        }
    }

    #[test]
    fn incomplete_or_invalid_arguments_never_run() {
        let out = check(SCHEMA, &["do_not_echo".into(), ABC.into()]).unwrap();
        assert!(out.starts_with("status=INCOMPLETE\n"));
        assert!(!out.contains("do_not_echo"));
        assert!(out.contains("signature_trust=NOT_RUN\n"));
        assert!(out.contains("package_content=NOT_RUN\n"));
        assert!(out.contains("staging_custody=TEAM02_REQUIRED\n"));
        assert_eq!(
            check(&expected(), &[]),
            Err("f33_expected_directory_and_outer_digest")
        );
        assert_eq!(
            check(&expected(), &["do_not_echo".into(), "0".repeat(64)]),
            Err("f33_invalid_outer_package_digest")
        );
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    mod linux {
        use super::*;
        use std::env;
        use std::fs;
        use std::io::ErrorKind;
        use std::os::unix::fs::symlink;
        use std::path::{Path, PathBuf};
        use std::sync::atomic::{AtomicU64, Ordering};

        struct Stage(PathBuf);

        impl Stage {
            fn new() -> Self {
                static NEXT: AtomicU64 = AtomicU64::new(0);
                // Use a private synthetic directory. Separate from evidence
                // passed by the caller, and never remove an existing path.
                for _ in 0..1000 {
                    let p = env::temp_dir().join(format!(
                        "f33-stage-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)
                    ));
                    match fs::create_dir(&p) {
                        Ok(()) => return Self(p),
                        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                        Err(e) => panic!("could not create synthetic directory: {e}"),
                    }
                }
                panic!("no fresh synthetic directory")
            }

            fn fixture(&self) {
                for role in &ROLES {
                    fs::write(self.0.join(role.filename), b"abc").unwrap();
                }
            }

            fn run(path: &Path) -> String {
                check(&expected(), &[path.to_str().unwrap().into(), ABC.into()]).unwrap()
            }
        }

        impl Drop for Stage {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        #[test]
        fn matches_only_real_files_without_echoing_paths_or_digests() {
            let stage = Stage::new();
            stage.fixture();
            let out = Stage::run(&stage.0);
            assert!(out.starts_with("status=READY\n"), "{out}");
            assert_eq!(out.matches("=MATCH\n").count(), ROLES.len());
            assert!(out.contains("dependency_graph=NOT_RUN\n"));
            assert!(out.contains("signature_trust=NOT_RUN\n"));
            assert!(!out.contains(stage.0.to_str().unwrap()));
            assert!(!out.contains(ABC));
        }

        #[test]
        fn rejects_self_consistent_package_b_under_independent_subject_a() {
            let stage = Stage::new();
            stage.fixture();
            // B's byte set and internal expectations are mutually consistent.
            assert!(Stage::run(&stage.0).starts_with("status=READY\n"));
            let other = "a".repeat(64);
            for path in [&stage.0, &stage.0.join("absent")] {
                assert_eq!(
                    check(&expected(), &[path.to_str().unwrap().into(), other.clone()]),
                    Err("f33_outer_package_digest_mismatch"),
                );
            }
        }

        #[test]
        fn distinguishes_missing_wrong_size_and_wrong_digest() {
            let stage = Stage::new();
            stage.fixture();
            fs::remove_file(stage.0.join(ROLES[0].filename)).unwrap();
            let out = Stage::run(&stage.0);
            assert!(out.starts_with("status=INCOMPLETE\n"));
            assert!(out.contains("package=INCOMPLETE\n"));
            fs::write(stage.0.join(ROLES[1].filename), b"abcd").unwrap();
            fs::write(stage.0.join(ROLES[2].filename), b"def").unwrap();
            let out = Stage::run(&stage.0);
            assert!(out.starts_with("status=RED\n"));
            assert!(out.contains("exe=RED\n"));
            assert!(out.contains("loader=RED\n"));
        }

        #[test]
        fn rejects_escapes_symlinks_hardlinks_and_nonregular_files() {
            let stage = Stage::new();
            let outside = Stage::new();
            stage.fixture();
            let target = outside.0.join("secret_marker");
            fs::write(&target, b"abc").unwrap();
            let file = stage.0.join(ROLES[0].filename);
            fs::remove_file(&file).unwrap();
            symlink(&target, &file).unwrap();
            assert!(Stage::run(&stage.0).contains("package=RED\n"));
            fs::remove_file(&file).unwrap();
            fs::hard_link(&target, &file).unwrap();
            assert!(Stage::run(&stage.0).contains("package=RED\n"));
            fs::remove_file(&file).unwrap();
            fs::create_dir(&file).unwrap();
            assert!(Stage::run(&stage.0).contains("package=RED\n"));
            let link = outside.0.join("root-link");
            symlink(&stage.0, &link).unwrap();
            assert!(Stage::run(&link).starts_with("status=RED\n"));
            assert!(Stage::run(&link.join("nested")).starts_with("status=RED\n"));
            let dotdot = stage.0.join("..").join(stage.0.file_name().unwrap());
            assert!(Stage::run(&dotdot).starts_with("status=RED\n"));
        }
    }

    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    #[test]
    fn unsupported_platform_does_not_open_files() {
        assert!(check(&expected(), &["not-a-directory".into(), ABC.into()])
            .unwrap()
            .starts_with("status=NOT_RUN\n"));
    }
}
