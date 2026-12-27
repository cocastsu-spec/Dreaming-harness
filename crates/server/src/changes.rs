//! File-level working-tree observation, never provider attribution or a patch.
//! Only the desktop handler supplies paths. Use a disposable Git directory:
//! inspect a bounded selection of local settings but never activate the
//! owner's config, hooks, external filters, lazy fetch or optional index writes.
//!
//! Support regular local SHA-1 checkouts with a real .git directory and a
//! system Git supporting --no-lazy-fetch. Refuse ambiguous or redirecting
//! metadata, linked worktrees, submodules and unsupported config. The scan
//! has bounded inputs and a five-second Git deadline; failure is unknown,
//! not clean. Show at most 64 relative paths; count omitted rows without
//! exposing their names. A branch label may also be withheld. This is not
//! a content diff, authorship claim or atomic snapshot.
//! Compare only explicit reads under the same grant and repository anchor.
mod git;
mod identity;
// This pure leaf is not reachable without a separately approved content boundary.
#[allow(dead_code)]
mod local_file_diff;
mod repository;
// No live reader or desktop route: staged content requires a separate grant.
#[allow(dead_code)]
mod staged_diff;
// Private ticket ordering; only the offline fixture joins it to the reader.
#[allow(dead_code)]
mod staged_ticket;
pub(crate) use identity::{identity, Identity};
#[cfg(test)]
mod tests;

use crate::Error;
use serde_json::{json, Value};
use std::path::Path;

pub(crate) fn inspect(project: &Path, data: &Path) -> Result<Value, Error> {
    let unavailable = || Error::Rejected("Status unavailable.");
    let git = git::program(project, data).ok_or_else(unavailable)?;
    dreaming_providers::process::with_inspection_directory(project, data, &git, |scratch| {
        let (head, bytes, mode_metadata) = repository::read(project, &git, scratch)?;
        let mut changes = report_with_modes(&bytes, mode_metadata.as_ref())?;
        let (kind, branch) = match head {
            repository::Head::Detached(_) => ("detached", None),
            repository::Head::Branch { name, tip } => {
                let kind = if tip.is_some() { "attached" } else { "unborn" };
                (kind, safe_label(&name).then_some(name))
            }
        };
        // Dirty describes all validated rows, even if none can be displayed.
        changes["repository"] = json!({
            "headKind": kind, "branch": branch, "dirty": !bytes.is_empty()
        });
        Some(changes)
    })
    .flatten()
    .ok_or_else(unavailable)
}

fn safe_label(path: &str) -> bool {
    if path.len() > 240
        || path.contains(['\\', ':'])
        || path.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' |
        '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
    {
        return false;
    }
    path.split('/').all(|name| {
        let lower = name.to_ascii_lowercase();
        let part = lower.as_str();
        !matches!(
            part,
            "" | "."
                | ".."
                | ".git"
                | ".npmrc"
                | ".netrc"
                | ".ssh"
                | "id_rsa"
                | "id_ed25519"
                | ".aws"
                | ".gnupg"
        ) && name.trim() == name
            && ![
                ".env",
                ".pem",
                ".key",
                ".pfx",
                ".p12",
                "secret",
                "password",
                "credential",
                "api_key",
                "apikey",
                "token",
                "private_key",
            ]
            .iter()
            .any(|needle| part.contains(needle))
    })
}

fn change(byte: u8) -> Option<&'static str> {
    Some(match byte {
        b' ' => "unchanged",
        b'A' => "added",
        b'M' | b'T' => "modified",
        b'D' => "deleted",
        _ => return None,
    })
}

#[cfg(test)]
fn report(raw: &[u8]) -> Option<Value> {
    report_with_modes(raw, None)
}

fn report_with_modes(
    raw: &[u8],
    metadata: Option<&repository::StagedModeMetadata>,
) -> Option<Value> {
    let mut files: Vec<Value> = Vec::new();
    let mut mode_candidates = Vec::new();
    let mut seen = std::collections::BTreeMap::new();
    let mut omitted = 0usize;
    for (i, row) in git::rows(raw)?.enumerate() {
        if i >= 65536 || row.len() < 4 || row[2] != b' ' {
            return None;
        }
        let (index, worktree) = match &row[..2] {
            b"??" => ("unchanged", "untracked"),
            b"DD" | b"AU" | b"UD" | b"UA" | b"DU" | b"AA" | b"UU" => ("conflict", "conflict"),
            b"  " => return None,
            xy => (change(xy[0])?, change(xy[1])?),
        };
        let Some(path) = std::str::from_utf8(&row[3..])
            .ok()
            .filter(|p| safe_label(p))
        else {
            omitted += 1;
            continue;
        };
        if let Some(&prior) = seen.get(path) {
            // Porcelain reports a staged deletion and a replacement at
            // the same name as two entries. Show both in one line.
            let file: &mut Value = files.get_mut(prior)?;
            if worktree != "untracked"
                || file["index"] != "deleted"
                || file["worktree"] != "unchanged"
            {
                return None;
            }
            file["worktree"] = json!("untracked");
            continue;
        }
        if files.len() == 64 {
            omitted += 1;
            continue;
        }
        seen.insert(path, files.len());
        let mut file = json!({"path":path, "index":index, "worktree":worktree});
        // In unmerged porcelain-v1 rows XY describe the two merge sides,
        // not staged/unstaged changes. Carry only the seven codes above.
        if index == "conflict" {
            file["conflict"] = json!(std::str::from_utf8(&row[..2]).ok()?);
        }
        // Keep raw X, because the public compatibility label maps both M
        // and T to modified. Select only paths we actually display.
        if metadata.is_some() && row[0] == b'M' && index == "modified" {
            mode_candidates.push((files.len(), &row[3..]));
        }
        files.push(file);
    }
    if let Some(metadata) = metadata.filter(|_| !mode_candidates.is_empty()) {
        if let Some(directions) = metadata.directions(&mut mode_candidates) {
            for &(row, mode) in &directions {
                files[row]["stagedModeOnly"] = json!(mode.token());
            }
            // A deadline during the bounded materialization also removes
            // every optional value, not the already validated legacy report.
            if !metadata.within_deadline() {
                for (row, _) in directions {
                    if let Some(file) = files[row].as_object_mut() {
                        file.remove("stagedModeOnly");
                    }
                }
            }
        }
    }
    Some(json!({"files":files,"omitted":omitted}))
}
