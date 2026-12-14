//! File-level working-tree observation, never provider attribution or a patch.
//! Only the desktop handler supplies paths. Use a disposable Git directory:
//! no project config, hooks, refs, optional locks or index writes in the source.
mod git;
mod repository;
#[cfg(test)]
mod tests;

use crate::Error;
use serde_json::{json, Value};
use std::path::Path;

pub(crate) fn inspect(project: &Path, data: &Path) -> Result<Value, Error> {
    let unavailable = || Error::Rejected("Status unavailable.");
    let git = git::program(project, data).ok_or_else(unavailable)?;
    dreaming_providers::process::with_inspection_directory(project, data, &git, |scratch| {
        repository::read(project, &git, scratch).and_then(|bytes| report(&bytes))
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

fn report(raw: &[u8]) -> Option<Value> {
    let mut files: Vec<Value> = Vec::new();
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
        files.push(json!({"path":path, "index":index, "worktree":worktree}));
    }
    Some(json!({"files":files,"omitted":omitted}))
}
