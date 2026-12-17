//! Durable rail metadata. Never move the canonical chat vector; provider
//! admission, recent-chat history, and transcript cursors depend on it.
use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Request {
    project_id: String,
    thread_id: String,
    turn_id: String,
    pin_revision: u32,
    #[serde(default)]
    archive_revision: u32,
    pinned: bool,
}

pub(super) async fn update(State(host): State<Host>, Json(req): Json<Request>) -> Response {
    run(host, move |h, data| apply(h, data, req)).await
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
        || t.archived
        || t.archive_revision != req.archive_revision
        || t.supervisor_for.is_some()
        || t.cockpit_pin.is_some()
        || t.turn_id != req.turn_id
        || t.pin_revision != req.pin_revision
        || t.stopping
        || t.approval.is_some()
        || !matches!(t.status.as_str(), "completed" | "failed" | "interrupted")
        || data.active.contains_key(&t.turn_id)
    {
        return Err(Error::Conflict);
    }
    if t.pinned != req.pinned {
        let before = data.pin_sequence;
        let next = before.checked_add(1).ok_or(Error::Conflict)?;
        data.pin_sequence = next;
        data.threads[index].pin_revision = next;
        data.threads[index].pinned = req.pinned;
        if let Err(error) = persist(host, data) {
            data.pin_sequence = before;
            data.threads[index].pin_revision = req.pin_revision;
            data.threads[index].pinned = !req.pinned;
            return Err(error);
        }
    }
    let t = &data.threads[index];
    Ok(
        json!({"projectId":req.project_id,"threadId":t.id,"turnId":t.turn_id,
        "pinRevision":t.pin_revision,"pinned":t.pinned}),
    )
}
