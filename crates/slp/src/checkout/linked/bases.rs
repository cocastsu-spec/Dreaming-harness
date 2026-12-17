//! Local branch candidates for an explicit, commit-pinned checkout. No
//! network lookup, remote tracking branches, symbolic refs or typed refspecs.
use super::*;

const LIMIT: usize = 96;
const FORMAT: &str = "--format=%(refname)%00%(objectname)%00%(objecttype)%00%(symref)";

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct LocalBases {
    available: bool,
    truncated: bool,
    branches: Vec<LocalBase>,
}

#[derive(Serialize)]
pub(super) struct LocalBase {
    id: String,
    label: String,
    commit: String,
    #[serde(skip)]
    reference: String,
}

fn parse(git: &Git<'_>, raw: &str) -> Result<Option<LocalBase>> {
    let mut fields = raw.split('\0');
    let reference = fields.next().ok_or(ReadError::Git)?;
    let name = reference
        .strip_prefix("refs/heads/")
        .filter(|s| !s.is_empty())
        .ok_or(ReadError::Git)?;
    let commit = fields.next().filter(|s| oid(s)).ok_or(ReadError::Git)?;
    let kind = fields.next().ok_or(ReadError::Git)?;
    let symbolic = fields.next().ok_or(ReadError::Git)?;
    if fields.next().is_some() {
        return Err(ReadError::Git);
    }
    if kind != "commit"
        || !symbolic.is_empty()
        || name.len() > 1024
        || commit.bytes().all(|b| b == b'0')
    {
        return Ok(None);
    }
    let label = inventory::display(name);
    if label.is_empty() {
        return Ok(None);
    }
    let project = git.dir.to_str().ok_or(ReadError::Scope)?;
    let digest = sha256(format!("worktree-local-base:v1\0{project}\0{reference}").as_bytes());
    Ok(Some(LocalBase {
        id: format!("base-{}", &digest[7..]),
        label,
        commit: commit.into(),
        reference: reference.into(),
    }))
}

impl LocalBases {
    pub(super) fn inspect(git: &Git<'_>) -> Result<Self> {
        let count = format!("--count={}", LIMIT + 1);
        let raw = git.read(
            &[
                "for-each-ref",
                "--sort=refname",
                &count,
                FORMAT,
                "--",
                "refs/heads",
            ],
            512 * 1024,
        )?;
        let text = std::str::from_utf8(&raw).map_err(|_| ReadError::Unsupported)?;
        let mut list = Self {
            available: true,
            ..Self::default()
        };
        for (i, row) in text.lines().enumerate() {
            if i == LIMIT {
                list.truncated = true;
                break;
            }
            if let Some(base) = parse(git, row)? {
                list.branches.push(base);
            }
        }
        Ok(list)
    }

    pub(super) fn selected(self, id: &str) -> Result<LocalBase> {
        if !id
            .strip_prefix("base-")
            .is_some_and(|part| part.len() == 64 && hex(part))
        {
            return Err(ReadError::Scope);
        }
        let mut candidates = self.branches.into_iter().filter(|b| b.id == id);
        let candidate = candidates.next().ok_or(ReadError::Changed)?;
        if candidates.next().is_some() {
            return Err(ReadError::Changed);
        }
        Ok(candidate)
    }
}

impl LocalBase {
    pub(super) fn recheck(&self, git: &Git<'_>, expected: &str) -> Result<()> {
        if self.commit != expected {
            return Err(ReadError::Changed);
        }
        // The name is from the bounded Git report, never from a command
        // payload. Re-resolve the exact fully-qualified ref before writing.
        // Pass only the immutable approved OID to the checkout subprocess.
        let raw = git.lines(&[
            "for-each-ref",
            "--sort=refname",
            "--count=2",
            FORMAT,
            "--",
            &self.reference,
        ])?;
        let mut found = false;
        for raw in raw.lines() {
            if let Some(row) = parse(git, raw)?.filter(|row| row.reference == self.reference) {
                if found || row.id != self.id || row.commit != expected {
                    return Err(ReadError::Changed);
                }
                found = true;
            }
        }
        if !found {
            return Err(ReadError::Changed);
        }
        Ok(())
    }
}
