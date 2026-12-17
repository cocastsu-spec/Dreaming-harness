//! Reversible presentation metadata for settled Direct conversations. Do
//! not move history, revoke a profile, destroy a session or launch a turn.
use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Request {
    project_id: String,
    thread_id: String,
    turn_id: String,
    title_revision: u32,
    pin_revision: u32,
    archive_revision: u32,
    archived: bool,
}

pub(super) async fn update(State(host): State<Host>, Json(req): Json<Request>) -> Response {
    run(host, move |host, data| apply(host, data, req)).await
}

fn apply(host: &Host, data: &mut History, req: Request) -> ResultView {
    if req.project_id != host.native.project || req.thread_id.is_empty() || req.turn_id.is_empty() {
        return Err(Error::Conflict);
    }
    let mut rows = data
        .threads
        .iter()
        .enumerate()
        .filter(|(_, t)| t.id == req.thread_id);
    let (index, t) = rows.next().ok_or(Error::Conflict)?;
    if rows.next().is_some()
        || t.supervisor_for.is_some()
        || t.cockpit_pin.is_some()
        || t.turn_id != req.turn_id
        || t.title_revision != req.title_revision
        || t.pin_revision != req.pin_revision
        || t.archive_revision != req.archive_revision
        || t.archived == req.archived
        || t.stopping
        || t.approval.is_some()
        || !matches!(t.status.as_str(), "completed" | "failed" | "interrupted")
        || data.active.contains_key(&t.turn_id)
        || data.relay.archive_dependencies().any(|id| id == t.id)
    {
        return Err(Error::Conflict);
    }
    let revision = t.archive_revision.checked_add(1).ok_or(Error::Conflict)?;
    data.threads[index].archive_revision = revision;
    data.threads[index].archived = req.archived;
    if let Err(error) = persist(host, data) {
        data.threads[index].archive_revision = req.archive_revision;
        data.threads[index].archived = !req.archived;
        return Err(error);
    }
    Ok(json!({
        "projectId":req.project_id,"threadId":req.thread_id,"turnId":req.turn_id,
        "titleRevision":req.title_revision,"pinRevision":req.pin_revision,
        "archiveRevision":revision,"archived":req.archived
    }))
}

// As with the edit epoch, a refreshed retry still owns its existing
// recorded receipt. An absent value is the original never-archived epoch.
pub(super) fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    u32::deserialize(d).map(Some)
}
