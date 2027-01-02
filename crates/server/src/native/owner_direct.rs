//! Internal adapter: unlike the shared wire request, its type cannot express
//! continuation, routing, write access, profiles or another destination.
use super::*;
use crate::embedded::owner_rules::{current_scope, OwnerDirectDraft, PreparedOwnerDirect};

pub(crate) fn validate(d: &OwnerDirectDraft) -> Result<(), Error> {
    if d.request_id.trim().is_empty()
        || d.request_id.len() > 128
        || d.request_id.chars().any(char::is_control)
        || d.prompt.trim().is_empty()
        || d.prompt.len() > 64 * 1024
        || d.prompt.contains('\0')
        || d.model.is_empty()
        || d.model.len() > 256
        || d.model.starts_with('-')
        || d.model.trim() != d.model
        || d.model.chars().any(char::is_control)
        || d.model.eq_ignore_ascii_case("default")
        || d.model.eq_ignore_ascii_case("unavailable")
        || d.effort.as_deref().is_some_and(|v| {
            !matches!(
                v,
                "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            )
        })
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn request(host: &Host, d: &OwnerDirectDraft) -> SendRequest {
    SendRequest {
        expected_edit_v1: None,
        expected_archive_revision: None,
        request_id: d.request_id.clone(),
        project_id: host.native.project.clone(),
        thread_id: None,
        provider: d.provider,
        prompt: d.prompt.clone(),
        router_instance_id: None,
        model: Some(d.model.clone()),
        effort: d.effort.clone(),
        mode: None,
        profile: None,
    }
}

// The operation nonce binds the exact frozen revision/preview; it is never
// derived from note bytes nor accepted from transport to dispatch a turn.
fn digest(request: &SendRequest, scope: &str, operation: &str) -> Result<String, Error> {
    if operation.len() != 64
        || !operation
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err(Error::Invalid);
    }
    Ok(dreaming_slp::sha256(&serde_json::to_vec(&(
        "owner-direct-v1",
        scope,
        operation,
        request,
    ))?))
}

pub(crate) fn lookup(
    host: &Host,
    root: &Arc<same_file::Handle>,
    draft: &OwnerDirectDraft,
    operation: &str,
) -> Result<Option<String>, Error> {
    validate(draft)?;
    let h = host.native.state.lock().map_err(|_| Error::Invalid)?;
    let scope = current_scope(host, root)?;
    let key = digest(&request(host, draft), &scope, operation)?;
    match h.receipts.get(&draft.request_id) {
        None => Ok(None),
        Some(found) if found == &key => h
            .selections
            .get(&draft.request_id)
            .cloned()
            .map(Some)
            .ok_or(Error::Conflict),
        _ => Err(Error::Conflict),
    }
}

pub(crate) fn confirm(
    host: &Host,
    root: &Arc<same_file::Handle>,
    p: &PreparedOwnerDirect,
) -> Result<String, Error> {
    let mut h = host.native.state.lock().map_err(|_| Error::Invalid)?;
    let scope = current_scope(host, root)?;
    if !p.applies_to(root, &scope) {
        return Err(Error::Conflict);
    }
    let req = request(host, p.draft());
    let key = digest(&req, &scope, p.operation_id())?;
    let selected = start_bound(host, &mut h, req, key, Some(root.clone()), |h| {
        let input = p.admit(host, root, h)?;
        host.native.changes.send_replace(());
        Ok(Some(input))
    })?;
    selected.ok_or(Error::Conflict)
}
