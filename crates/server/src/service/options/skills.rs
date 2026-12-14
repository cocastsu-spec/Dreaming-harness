//! The private renderer may list digest metadata for this project, never
//! choose a path, read the body or write a skill. Limit work for large stores.
use super::*;
use std::{fs, io::Read};
const MAX: usize = 256;

fn entry(path: &Path) -> Option<(std::time::SystemTime, Value)> {
    let digest = path.file_name()?.to_str()?.strip_suffix(".md")?;
    if digest.len() != 64
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || !(1..=65536).contains(&meta.len()) || path.canonicalize().ok()? != path {
        return None;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return None;
        }
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(65537)
        .read_to_end(&mut bytes)
        .ok()?;
    let sha = sha256(&bytes);
    if !crate::embedded::valid_skill_body(&bytes) || sha.strip_prefix("sha256:") != Some(digest) {
        return None;
    }
    Some((
        meta.modified().ok()?,
        json!({"digest":sha,"bytes":bytes.len()}),
    ))
}

fn verified(data: &Path) -> Result<Vec<Value>, Error> {
    let dir = data.join("skills");
    match dir.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(meta) if meta.is_dir() && dir.canonicalize().ok().as_ref() == Some(&dir) => {}
        _ => return Err(Error::Rejected("The skills folder is unavailable.")),
    }
    let mut list = Vec::new();
    for (i, entry_result) in fs::read_dir(&dir)?.take(MAX + 1).enumerate() {
        if i == MAX {
            return Err(Error::Rejected(
                "Too many installed skills. Enter the exact digest manually.",
            ));
        }
        if let Some(row) = entry(&entry_result?.path()) {
            list.push(row);
        }
    }
    list.sort_by_key(|(stamp, _)| std::cmp::Reverse(*stamp));
    Ok(list.into_iter().map(|(_, row)| row).collect())
}

pub(super) async fn list(host: Host, headers: HeaderMap, input: List) -> Response {
    if host.origin != crate::embedded::ORIGIN
        || input.discover_local_codex
        || input.check_desktop_profile.is_some()
    {
        return crate::problem(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let Ok(slot) = host.option_readers.clone().try_acquire_owned() else {
        return crate::problem(StatusCode::TOO_MANY_REQUESTS);
    };
    let pairing = host.pairing.clone();
    let result = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let data = {
            let service = host.service.lock().map_err(|_| Error::Invalid)?;
            service.match_options(&input)?;
            service.data.clone()
        };
        let rows = verified(&data)?;
        host.service
            .lock()
            .map_err(|_| Error::Invalid)?
            .match_options(&input)?;
        Ok(json!({
            "projectId": input.project_id,
            "revision": input.expected_revision,
            "installedSkills": rows,
        }))
    })
    .await;
    if !pairing.lock().is_ok_and(|p| p.authorized(&headers)) {
        return crate::problem(StatusCode::UNAUTHORIZED);
    }
    response(result)
}
