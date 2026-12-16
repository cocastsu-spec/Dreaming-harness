//! Admission for logical names in a host-verified snapshot, not a filesystem
//! resolver. The host must pin the actual directory and supply a fresh scope
//! at release. Neither a path nor a scope copied out of a cache is authority.
use std::{collections::BTreeSet, sync::Arc};

const MAX_PATHS: usize = 65_536;
const MAX_PATH_BYTES: usize = 1_024;

/// Host-only: no deserialization, no wildcard grants, no ambient workspace.
/// Epochs must advance on revocation and regrant, including a return to the
/// same directory. The host must not reuse epochs across retained snapshots.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Scope {
    workspace: String,
    grant_epoch: u64,
    paths: Arc<BTreeSet<String>>,
}

impl Scope {
    pub(super) fn new(workspace: &str, grant_epoch: u64, paths: &[&str]) -> Option<Self> {
        if workspace.is_empty()
            || matches!(workspace, "." | "..")
            || workspace.len() > 256
            || !workspace
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
            || matches!(grant_epoch, 0 | u64::MAX)
            || paths.len() > MAX_PATHS
        {
            return None;
        }
        let mut allowed = BTreeSet::new();
        for &path in paths {
            if !valid_path(path) || !allowed.insert(path.to_owned()) {
                return None;
            }
        }
        Some(Self {
            workspace: workspace.to_owned(),
            grant_epoch,
            paths: Arc::new(allowed),
        })
    }

    pub(super) fn workspace(&self) -> &str {
        &self.workspace
    }

    pub(super) fn grant_epoch(&self) -> u64 {
        self.grant_epoch
    }

    pub(super) fn allows(&self, workspace: &str, grant_epoch: u64, path: &str) -> bool {
        self.workspace == workspace
            && self.grant_epoch == grant_epoch
            && path.len() <= MAX_PATH_BYTES
            && self.paths.contains(path)
    }

    // Compare the full set too; an unchanged epoch cannot hide a narrowed grant.
    pub(super) fn same_grant(&self, live: &Self) -> bool {
        self == live
    }
}

/// Use the same unambiguous slash-separated labels on every platform. Reject
/// rather than normalize; in particular never turn a path into a different key.
pub(super) fn valid_path(path: &str) -> bool {
    path.len() <= MAX_PATH_BYTES
        && !path.contains(['\\', ':', '*', '?', '"', '<', '>', '|', '%'])
        && !path.chars().any(|c| {
            c.is_control()
                || matches!(
                    c,
                    '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' |
                    '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                )
        })
        && path.split('/').all(ordinary_component)
}

fn ordinary_component(name: &str) -> bool {
    if name.is_empty() || name.trim() != name || name.ends_with('.') {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or_default().trim_end();
    // A device name can have a file extension on Windows.
    if matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        || ["com", "lpt"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|n| {
                let mut suffix = n.chars();
                matches!(suffix.next(), Some('1'..='9' | '¹' | '²' | '³'))
                    && suffix.next().is_none()
            })
        })
    {
        return false;
    }
    // Defense in depth only. The host still owns classification of file contents.
    !matches!(
        lower.as_str(),
        ".git"
            | ".ssh"
            | ".aws"
            | ".gnupg"
            | ".npmrc"
            | ".netrc"
            | ".env"
            | "id_rsa"
            | "id_ed25519"
            | "node_modules"
            | "target"
    ) && !lower.starts_with(".env.")
        && ![".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|ext| lower.ends_with(ext))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_prefix_alias_case_folding_or_ambient_access() {
        let path = "src/đọc.rs";
        let grant = Scope::new("project:a", 7, &[path]).unwrap();
        assert!(grant.allows(grant.workspace(), grant.grant_epoch(), path));
        for other in ["src", "src/ĐỌC.rs", "src/đọc.rs.bak", "other/đọc.rs"] {
            assert!(!grant.allows("project:a", 7, other));
        }
        assert!(!grant.allows("project:b", 7, path));
        assert!(!grant.allows("project:a", 8, path));
        assert!(!Scope::new("project:a", 8, &[])
            .unwrap()
            .allows("project:a", 8, path));
    }

    #[test]
    fn changed_grant_invalidates_prepared_results_even_after_regrant() {
        let paths = ["a.rs", "b.rs"];
        let saved = Scope::new("work", 1, &paths).unwrap();
        assert!(saved.same_grant(&Scope::new("work", 1, &["b.rs", "a.rs"]).unwrap()));
        for live in [
            Scope::new("other", 1, &paths),
            Scope::new("work", 1, &["a.rs"]),
            Scope::new("work", 1, &["a.rs", "c.rs"]),
            Scope::new("work", 2, &[]),
            Scope::new("work", 3, &paths),
        ] {
            assert!(!saved.same_grant(&live.unwrap()));
        }
    }

    #[test]
    fn malformed_input_rejects_the_whole_grant() {
        for bad in [
            "",
            "/absolute",
            "../outside",
            "src/./a",
            "a/../b",
            "src//a",
            "src/",
            "C:/project/a",
            r"\\server\share",
            r"src\a",
            "a:b",
            "src/*.rs",
            "src/%2e%2e/a",
            "a\0b",
            "a\nb",
            "a\u{202e}b",
            "src/nul.txt",
            "LPT1",
            "com².rs",
            "dir./a",
            "src /a",
            ".GiT/config",
            "dir/.env.local",
            "key.PEM",
            "target/debug/x",
        ] {
            assert!(Scope::new("work", 1, &["ok", bad]).is_none(), "{bad:?}");
        }
        assert!(Scope::new("work", 1, &["ok", "ok"]).is_none());
        assert!(Scope::new("work", 1, &[&"x".repeat(MAX_PATH_BYTES + 1)]).is_none());
        assert!(Scope::new("work", 1, &vec!["x"; MAX_PATHS + 1]).is_none());
        for id in ["", ".", "..", " ", "work\n", "/workspace", r"C:\work"] {
            assert!(Scope::new(id, 1, &[]).is_none());
        }
        for epoch in [0, u64::MAX] {
            assert!(Scope::new("work", epoch, &[]).is_none());
        }
    }
}
