//! A private Desktop read-only draft handoff. Never clone a Thread, persist
//! a draft or reuse provider sessions. The preview digest is not authority.
use super::*;
pub(crate) use dreaming_ui_contract::fork_draft::ROUTE;
use dreaming_ui_contract::fork_draft::{
    admissible_text, choice_label, digest_text, offered_users, Anchor, Choice, Listing, Material,
    Omitted, Query, Quote, Receipt, Role, Source, MAX_CONTEXT, MAX_LOOKBACK,
    MAX_PROVENANCE_RECEIPTS, MAX_PROVENANCE_ROWS, MAX_QUOTES,
};

impl Chat {
    pub(crate) fn fork_draft_epoch(&self, revision: u64) -> Option<String> {
        let generation = self.read_generation.load(Ordering::Relaxed);
        (generation != u64::MAX).then(|| {
            dreaming_slp::sha256(
                format!(
                    "fork-draft-v1:{}:{generation}:{revision}",
                    self.prefix_scope
                )
                .as_bytes(),
            )
        })
    }
}

pub(crate) async fn prepare(State(host): State<Host>, Json(query): Json<Query>) -> Response {
    if host.origin != crate::embedded::ORIGIN {
        return crate::problem(StatusCode::FORBIDDEN);
    }
    run(host, move |host, history| {
        // Validate the host's independently held workspace registration. A
        // caller's epoch, body, path or currently displayed draft is not a grant.
        if !host.native.same_project(host.knowledge_root.as_deref()) {
            return Err(Error::Conflict);
        }
        let revision = *host.revisions.borrow();
        let epoch = host
            .native
            .fork_draft_epoch(revision)
            .ok_or(Error::Conflict)?;
        let reply = match query {
            Query::Choices { anchor } => {
                serde_json::to_value(choices(&host.native.project, &epoch, history, anchor)?)?
            }
            query => serde_json::to_value(project(&host.native.project, &epoch, history, query)?)?,
        };
        if revision != *host.revisions.borrow() {
            return Err(Error::Conflict);
        }
        Ok(reply)
    })
    .await
}

pub(super) fn ordinary_settled(history: &History, thread: &Thread) -> bool {
    thread.mode == Mode::ReadOnly
        && thread.profile.is_none()
        && !thread.archived
        && thread.status == "completed"
        && !thread.stopping
        && thread.approval.is_none()
        && thread.supervisor_for.is_none()
        && thread.cockpit_pin.is_none()
        && !history.active.contains_key(&thread.turn_id)
}

// No hot snapshot scan or guessed wording. The only ordinary direct user
// producer, native::start, appends exactly one literal owner prompt AND a
// selection+receipt for the same thread in the same persisted state. It
// rolls both back on failure; no production path replaces a user row.
// Relay has a separate publisher and never writes a selection for its
// synthetic wrapper. Completed Relay remains independently vetoed even if
// a malformed snapshot claims an agreeing count. Unproven legacy and
// oversized histories are ineligible rather than reconstructed.
pub(super) fn known_owner_history(history: &History, thread: &Thread) -> bool {
    if history.receipts.len() > MAX_PROVENANCE_RECEIPTS
        || history.selections.len() > MAX_PROVENANCE_RECEIPTS
        || thread.messages.len() > MAX_PROVENANCE_ROWS
        || history
            .relay
            .excluded_from_owner_drafts(&thread.id, MAX_PROVENANCE_RECEIPTS)
    {
        return false;
    }
    let mut user_rows = 0_usize;
    for message in &thread.messages {
        match message.role.as_str() {
            "user" => user_rows += 1,
            "assistant" | "tool" | "context" | "system" => {}
            // Including a standalone peer row with no surviving ledger
            // (unsupported/legacy origin) and any future unknown role.
            _ => return false,
        }
    }
    if user_rows == 0 {
        return false;
    }
    let mut witnessed = 0_usize;
    for (request, _) in history
        .selections
        .iter()
        .filter(|(_, id)| id.as_str() == thread.id)
    {
        if request.trim().is_empty()
            || request.len() > 128
            || request.chars().any(char::is_control)
            || !history
                .receipts
                .get(request)
                .is_some_and(|d| digest_text(d))
        {
            return false;
        }
        witnessed += 1;
    }
    user_rows == witnessed
}

fn verified<'a>(
    project: &str,
    epoch: &str,
    history: &'a History,
    anchor: &Anchor,
) -> Result<&'a Thread, Error> {
    if !anchor.valid() {
        return Err(Error::Rejected(
            "That chat cannot safely be used as a draft.",
        ));
    }
    if anchor.project_id != project || anchor.read_epoch != epoch {
        return Err(Error::Conflict);
    }
    let mut matches = history.threads.iter().filter(|t| t.id == anchor.thread_id);
    let thread = matches.next().ok_or(Error::Conflict)?;
    if matches.next().is_some()
        || !ordinary_settled(history, thread)
        || thread.turn_id != anchor.turn_id
        || thread.archive_revision != anchor.archive_revision
    {
        return Err(Error::Conflict);
    }
    if !known_owner_history(history, thread) {
        return Err(Error::Rejected(
            "This chat lacks verified direct-owner message history.",
        ));
    }
    Ok(thread)
}

fn offered(thread: &Thread) -> impl Iterator<Item = (usize, &str)> {
    offered_users(
        thread
            .messages
            .iter()
            .enumerate()
            .map(|(i, m)| (i, m.role.as_str(), m.text.as_str())),
    )
}

fn choices(
    project: &str,
    epoch: &str,
    history: &History,
    anchor: Anchor,
) -> Result<Listing, Error> {
    let thread = verified(project, epoch, history, &anchor)?;
    let choices = offered(thread)
        .map(|(i, t)| {
            let index = i as u32; // verified history length is bounded long before casting
            Choice {
                message_index: index,
                label: choice_label(index, t),
            }
        })
        .collect();
    let out = Listing { anchor, choices };
    if !out.valid() {
        return Err(Error::Rejected(
            "This chat has no supported recent user messages.",
        ));
    }
    Ok(out)
}

fn project(project: &str, epoch: &str, history: &History, query: Query) -> Result<Receipt, Error> {
    let (source, confirm) = match query {
        Query::Preview { source } => (source, None),
        Query::Confirm {
            source,
            preview_digest,
        } => (source, Some(preview_digest)),
        Query::Choices { .. } => return Err(Error::Invalid),
    };
    if !source.valid() || confirm.as_deref().is_some_and(|v| !digest_text(v)) {
        return Err(Error::Rejected(
            "That message cannot safely be used as a draft.",
        ));
    }
    let thread = verified(project, epoch, history, &source.anchor())?;
    let index = source.message_index as usize;
    if !offered(thread).any(|(i, text)| i == index && text == source.text) {
        return Err(Error::Conflict);
    }
    let material = project_material(source, &thread.messages[..index]);
    if !material.valid() {
        return Err(Error::Invalid);
    }
    let preview_digest = dreaming_slp::sha256(&serde_json::to_vec(&("fork-draft-v1", &material))?);
    if confirm.as_ref().is_some_and(|d| d != &preview_digest) {
        return Err(Error::Conflict);
    }
    Ok(Receipt {
        material,
        preview_digest,
    })
}

fn project_material(source: Source, prefix: &[Message]) -> Material {
    // Review nearest earlier messages first; return surviving text in reading
    // order. Nothing after the selected user message is even examined.
    let mut earlier = Vec::new();
    let mut bytes = 0_usize;
    let skip = prefix.len().saturating_sub(MAX_LOOKBACK);
    let mut omitted = Omitted {
        older: skip as u32,
        ..Omitted::default()
    };
    for msg in prefix[skip..].iter().rev() {
        let role = match msg.role.as_str() {
            "user" => Role::User,
            "assistant" => Role::Assistant,
            _ => {
                omitted.non_dialogue += 1;
                continue;
            }
        };
        if !admissible_text(&msg.text, MAX_CONTEXT) {
            omitted.size_or_format += 1;
            continue;
        }
        if earlier.len() >= MAX_QUOTES || bytes + msg.text.len() > MAX_CONTEXT {
            omitted.limit += 1;
            continue;
        }
        bytes += msg.text.len();
        earlier.push(Quote {
            role,
            text: msg.text.as_str().to_owned(),
        });
    }
    earlier.reverse();
    Material {
        source,
        earlier,
        omitted,
    }
}

#[cfg(test)]
mod tests;
