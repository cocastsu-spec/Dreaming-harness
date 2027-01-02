use super::*;

thread_local! {
    static ROLE_BOOK: RefCell<relay::RoleBook> = RefCell::new(relay::RoleBook::default());
    static ROLE_NOTICE: RefCell<Option<RoleNotice>> = const { RefCell::new(None) };
    static ROLE_ABORT: RefCell<Option<(relay::RoleAttempt, AbortController)>> = const { RefCell::new(None) };
}

struct RoleNotice {
    epoch: relay::RoleEpoch,
    witness: String,
    result: relay::RoleResult,
    // Restore the rejected (never committed) text once, and only to the
    // identical accepted scope, after a real refresh clears the error.
    edit: Option<(String, String)>,
}

pub(super) fn role_access_stamp() -> Option<relay::RoleEpoch> {
    ROLE_BOOK.with_borrow(|book| book.stamp(PAIRING.get()))
}

fn role_ready_epoch() -> Option<relay::RoleEpoch> {
    let stamp = role_access_stamp()?;
    ROLE_BOOK.with_borrow(|book| book.ready(stamp)).then_some(stamp)
}

pub(super) fn role_workspace_read(stamp: Option<relay::RoleEpoch>) {
    if let Some(stamp) = stamp { ROLE_BOOK.with_borrow_mut(|book| book.mark_workspace(stamp)); }
}

pub(super) fn role_chat_read(stamp: Option<relay::RoleEpoch>) {
    if let Some(stamp) = stamp { ROLE_BOOK.with_borrow_mut(|book| book.mark_chat(stamp)); }
}

// Called synchronously for global access loss, before an unpaired redraw or
// a retained-pairing denial can expose another role editor. This is no
// server cancellation or allocator-erasure claim. Existing host work may
// still commit; only opaque blockers survive and the client wait is aborted.
pub(super) fn retire_role_access(next_pairing: u32) {
    ROLE_BOOK.with_borrow_mut(|book| book.retire(next_pairing));
    ROLE_NOTICE.replace(None);
    chatting::retire_role_transport();
    if let Some((_, controller)) = ROLE_ABORT.take() { controller.abort(); }
    if let Ok(rows) = document().query_selector_all("#app #relay-role-direct") {
        for i in 0..rows.length() {
            if let Some(root) = rows.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                role_retire(&root);
            }
        }
    }
}

pub(super) fn role_attempt_live(attempt: relay::RoleAttempt) -> bool {
    role_ready_epoch().is_some() && ROLE_BOOK.with_borrow(|book| book.live(attempt))
}

pub(super) fn role_reply_scope(attempt: relay::RoleAttempt) -> Option<(String,String)> {
    if !role_attempt_live(attempt) { return None; }
    ROLE_BOOK.with_borrow(|book| book.reply_scope(attempt))
}

pub(super) fn role_request_body(attempt: relay::RoleAttempt) -> Option<String> {
    if !role_attempt_live(attempt) || BUSY.get() || rebind::preparing() { return None; }
    SESSION.with_borrow(|s| {
        if !s.chat.pending { return None; }
        let model = relay::role_model(s)?;
        ROLE_BOOK.with_borrow(|book| book.request_body(attempt, &model))
    })
}

pub(super) struct RoleAbortLease(relay::RoleAttempt);
impl Drop for RoleAbortLease {
    fn drop(&mut self) {
        ROLE_ABORT.with_borrow_mut(|slot| {
            if slot.as_ref().is_some_and(|(attempt,_)| *attempt == self.0) { *slot = None; }
        });
    }
}

pub(super) fn role_abort_lease(attempt: relay::RoleAttempt, controller: AbortController) -> Option<RoleAbortLease> {
    if !role_attempt_live(attempt) { return None; }
    ROLE_ABORT.with_borrow_mut(|slot| {
        if slot.is_some() { return None; }
        *slot = Some((attempt, controller));
        Some(RoleAbortLease(attempt))
    })
}

fn unique_role(selector: &str) -> Option<Element> {
    let rows = document().query_selector_all(selector).ok()?;
    if rows.length() != 1 { return None; }
    rows.item(0)?.dyn_into::<Element>().ok().filter(|el| el.is_connected())
}

fn role_root() -> Option<Element> {
    let root = unique_role("#relay-role-direct")?;
    if root.tag_name() != "SECTION"
        || unique_role("#app #workspace #inspector-surface #detail-content #relay #relay-role-direct").as_ref() != Some(&root)
    {
        return None;
    }
    Some(root)
}

struct RoleMount {
    controls: Element,
    choice: HtmlSelectElement,
    prompt: HtmlTextAreaElement,
    button: Element,
    status: Element,
}

impl RoleMount {
    fn current(root: &Element) -> Option<Self> {
        let controls = unique_role("#relay-role-controls")?;
        let choice = unique_role("#relay-role-choice")?.dyn_into::<HtmlSelectElement>().ok()?;
        let prompt = unique_role("#relay-role-prompt")?.dyn_into::<HtmlTextAreaElement>().ok()?;
        let button = unique_role("#relay-role-submit")?;
        let status = unique_role("#relay-role-status")?;
        if controls.parent_element().as_ref() != Some(root)
            || !controls.contains(Some(&choice)) || !controls.contains(Some(&prompt))
            || button.parent_element().as_ref() != Some(&controls)
            || status.parent_element().as_ref() != Some(&controls)
            || choice.form().is_some() || prompt.form().is_some()
            || !matches!(button.closest("form"), Ok(None))
            || button.get_attribute("type").as_deref() != Some("button")
            || button.get_attribute("data-action").as_deref() != Some(relay::ROLE_DIRECT_ACTION)
        {
            return None;
        }
        Some(Self { controls, choice, prompt, button, status })
    }
    fn witness(&self) -> Option<String> { self.controls.get_attribute("data-role-witness") }
    fn epoch(&self) -> Option<String> { self.controls.get_attribute("data-role-epoch") }
    fn matches(&self, m: &relay::RoleModel, epoch: relay::RoleEpoch) -> bool {
        self.witness().as_deref() == Some(m.witness().as_str())
            && self.epoch().as_deref() == Some(epoch.dom_token().as_str())
    }
    fn disable(&self, fields: bool, button: bool) {
        self.choice.set_disabled(fields);
        self.prompt.set_disabled(fields);
        let _ = self.button.toggle_attribute_with_force("disabled", button);
    }
    fn visible(&self) -> bool {
        if !matches!(self.button.closest("[inert], [hidden], [aria-hidden=true]"), Ok(None))
            || !self.button.dyn_ref::<HtmlElement>().is_some_and(|el| el.offset_width() > 0 && el.offset_height() > 0)
        {
            return false;
        }
        let Ok(modals) = document().query_selector_all("dialog[open], [aria-modal=true]") else { return false; };
        // On mobile the Inspector itself may be the covering modal. Other
        // top-layer or covering surfaces must not activate a private action.
        !(0..modals.length()).any(|i| modals.item(i).and_then(|n| n.dyn_into::<Element>().ok())
            .is_none_or(|modal| !modal.contains(Some(&self.button))))
    }
}

fn role_busy() -> bool {
    BUSY.get() || rebind::preparing() || chatting::role_transport_busy()
}

fn role_report(mount: &RoleMount, message: &str) {
    if mount.status.text_content().as_deref().unwrap_or_default() != message {
        mount.status.set_text_content(Some(message));
    }
}

fn role_retire(root: &Element) {
    // Wipe the entire dedicated container (including choice IDs, private
    // prompt, witness and notice) even if its former mount is now malformed.
    root.set_text_content(None);
    let _ = root.set_attribute("hidden", "");
    let _ = root.set_attribute("inert", "");
}

fn role_unavailable(root: &Element, can_refresh: bool) {
    let message = if can_refresh {
        "Refresh activity to check direct role availability."
    } else {
        "Direct role questions are unavailable for this connection."
    };
    if root.text_content().as_deref() != Some(message) || root.child_element_count() != 0 {
        root.set_text_content(Some(message));
    }
    let _ = root.remove_attribute("hidden");
    // No controls or private data remain in either case. The actionable
    // guidance is accessible text pointing at the existing Refresh activity.
    let _ = root.toggle_attribute_with_force("inert", !can_refresh);
}

pub(super) fn sync_role_controls() {
    let Some(root) = role_root() else { return };
    let current = SESSION.with_borrow(|s| relay::role_model(s).map(|m| (m, s.chat.pending)));
    let Some((model, pending)) = current else {
        role_retire(&root);
        return;
    };
    let Some(epoch) = role_ready_epoch() else {
        // A missing current-chat read can be checked by the existing explicit
        // Refresh activity. Denial, opaque blockers and other cases stay
        // indistinguishably unavailable. No automatic read is initiated.
        let can_refresh = role_access_stamp().is_some_and(|stamp|
            ROLE_BOOK.with_borrow(|book| book.needs_activity_refresh(stamp, &model)));
        role_unavailable(&root, can_refresh);
        return;
    };
    if ROLE_BOOK.with_borrow(|book| book.blocked(&model)) {
        role_unavailable(&root, false);
        return;
    }
    let witness = model.witness();
    if RoleMount::current(&root).is_none_or(|mount| !mount.matches(&model, epoch)) {
        root.set_inner_html(&relay::role_controls(&model).into_string());
        if let Some(mount) = RoleMount::current(&root) {
            let _ = mount.controls.set_attribute("data-role-epoch", &epoch.dom_token());
        }
    }
    let Some(mount) = RoleMount::current(&root).filter(|mount| mount.matches(&model, epoch)) else {
        role_retire(&root);
        return;
    };
    let _ = root.remove_attribute("hidden");
    let _ = root.remove_attribute("inert");
    let busy = pending || role_busy();
    let retained = ROLE_BOOK.with_borrow(|book| book.retained(epoch, &model).map(|(key, body)| (key.to_owned(), body.clone())));
    if let Some((key, body)) = retained {
        let prompt = body["prompt"].as_str().unwrap_or_default();
        let allowed = model.body(&key, prompt, body["requestId"].as_str().unwrap_or_default()).as_ref() == Some(&body);
        // An uncertain question always keeps its own ID/body. A changed
        // recipient or grant cannot be substituted and no new ID can take
        // this binding's place, even if a later read or rejection arrived.
        if allowed {
            if mount.choice.value() != key { mount.choice.set_value(&key); }
            if mount.prompt.value() != prompt { mount.prompt.set_value(prompt); }
        } else {
            mount.choice.set_value("");
            mount.prompt.set_value("");
        }
        mount.disable(true, busy || !allowed);
        mount.button.set_text_content(Some("Retry exact question"));
        role_report(&mount, if busy { "Waiting for host confirmation…" }
            else if allowed { "No confirmation. Retry this exact question with the same request ID, or inspect activity." }
            else { "A prior question is unconfirmed, but its original role is no longer available here." });
        return;
    }
    if ROLE_BOOK.with_borrow(|book| book.full()) {
        role_unavailable(&root, false);
        return;
    }
    // A normal GET or unrelated command temporarily disables Queue without
    // blurring the editable question or disrupting its caret on every poll.
    mount.disable(false, busy);
    mount.button.set_text_content(Some("Queue direct role question"));
    ROLE_NOTICE.with_borrow_mut(|notice| {
        if notice.as_ref().is_some_and(|n| n.epoch != epoch || n.witness != witness) { *notice = None; }
        if let Some(n) = notice.as_mut() {
            if !busy {
                if let Some((key, prompt)) = n.edit.take() {
                    if mount.prompt.value().is_empty() && mount.choice.value().is_empty()
                        && model.body(&key, &prompt, "check").is_some()
                    {
                        mount.choice.set_value(&key);
                        mount.prompt.set_value(&prompt);
                    }
                }
            }
            role_report(&mount, match n.result {
                relay::RoleResult::Queued => "Last confirmation: host recorded a queued question. Delivery is not confirmed; a reply is optional.",
                relay::RoleResult::Recorded => "Last confirmation: host recorded the exact request. Delivery is not confirmed; inspect activity.",
                relay::RoleResult::Rejected => "The host rejected this question. Review the role and text before trying again.",
            });
        } else {
            role_report(&mount, "");
        }
    });
}

// Called only by the dedicated trusted click delegate, never a form submit
// or the generic relay dispatcher. Native keyboard activation produces the
// same trusted button click; typing/IME in the textarea never queues.
pub(super) fn role_click(button: &Element, trusted: bool) {
    let Some(root) = role_root() else { return; };
    let Some(mount) = RoleMount::current(&root) else { return; };
    let Some(epoch) = role_ready_epoch() else { return; };
    if mount.button != *button || mount.button.has_attribute("disabled")
        || !SESSION.with_borrow(|s| relay::role_model(s).is_some_and(|model|
            mount.matches(&model, epoch) && model.can_activate(mount.witness().as_deref(), trusted, mount.visible(), s.chat.pending || role_busy())))
    {
        sync_role_controls();
        return;
    }
    chatting::request_role();
}

// The request dispatcher calls this synchronously after the trusted click
// and before marking the command pending. All identity/wire values originate
// from the accepted model, not from data attributes or a free-form actor.
pub(super) fn role_command(s: &Session, uuid: &str) -> Option<relay::RoleAttempt> {
    if role_busy() || s.chat.pending { return None; }
    let epoch = role_ready_epoch()?;
    let model = relay::role_model(s)?;
    let root = role_root()?;
    let mount = RoleMount::current(&root)?;
    if !mount.matches(&model, epoch) || !model.can_activate(mount.witness().as_deref(), true, mount.visible(), s.chat.pending || role_busy())
        || mount.button.has_attribute("disabled")
    {
        return None;
    }
    let key = mount.choice.value();
    let prompt = mount.prompt.value();
    if model.body(&key, &prompt, uuid).is_none() {
        role_report(&mount, "Choose a role and enter a non-empty question within its UTF-8 byte limit.");
        return None;
    }
    let attempt = ROLE_BOOK.with_borrow_mut(|book| book.begin(
        epoch, &model, &key, &prompt, uuid, s.chat.snapshot.as_ref()?
    ))?;
    ROLE_NOTICE.replace(None);
    Some(attempt)
}

pub(super) fn role_attempt_current(s: &Session, attempt: relay::RoleAttempt) -> bool {
    !BUSY.get() && !rebind::preparing() && role_attempt_live(attempt)
        && relay::role_model(s).is_some_and(|m| ROLE_BOOK.with_borrow(|book| book.matches(attempt, &m)))
}

pub(super) fn role_finish(attempt: relay::RoleAttempt, current: bool, accepted: bool,
    definitive_rejection: bool)
{
    let Some(epoch) = role_ready_epoch() else { return; };
    if !role_attempt_live(attempt) { return; }
    let outcome = SESSION.with_borrow(|s| {
        let snapshot = (current && accepted && role_attempt_current(s, attempt))
            .then_some(s.chat.snapshot.as_ref()).flatten();
        ROLE_BOOK.with_borrow_mut(|book| book.finish(attempt, snapshot, current && definitive_rejection))
    });
    if let Some(o) = outcome {
        ROLE_NOTICE.replace(Some(RoleNotice { epoch, witness: o.witness, result: o.result, edit: o.edit }));
    }
}

struct RoleDraft {
    epoch: String,
    witness: String,
    choice: String,
    prompt: String,
    selection: Option<(u32, u32, String)>,
}

fn role_draft() -> Option<RoleDraft> {
    let mount = RoleMount::current(&role_root()?)?;
    let witness = mount.witness()?;
    let epoch = mount.epoch()?;
    if role_ready_epoch()?.dom_token() != epoch { return None; }
    let selection = mount.prompt.selection_start().ok().flatten()
        .zip(mount.prompt.selection_end().ok().flatten())
        .map(|(start,end)| (start,end,mount.prompt.selection_direction().ok().flatten().unwrap_or_else(|| "none".into())));
    Some(RoleDraft { epoch, witness, choice: mount.choice.value(), prompt: mount.prompt.value(), selection })
}

fn restore_role_draft(draft: RoleDraft) {
    let Some(mount) = role_root().and_then(|root| RoleMount::current(&root)) else { return; };
    if role_ready_epoch().is_none_or(|e| e.dom_token() != draft.epoch)
        || mount.epoch().as_deref() != Some(draft.epoch.as_str())
        || mount.witness().as_deref() != Some(draft.witness.as_str()) { return; }
    mount.choice.set_value(&draft.choice);
    mount.prompt.set_value(&draft.prompt);
    if let Some((a,b,direction)) = draft.selection {
        let _ = mount.prompt.set_selection_range_with_direction(a,b,&direction);
    }
}


fn field(id: &str) -> Option<String> {
    let el = element(id)?;
    if let Some(v) = el.dyn_ref::<HtmlInputElement>() {
        return Some(v.value());
    }
    if let Some(v) = el.dyn_ref::<HtmlSelectElement>() {
        return Some(v.value());
    }
    el.dyn_ref::<HtmlTextAreaElement>().map(|v| v.value())
}
fn checked(id: &str) -> bool {
    element(id)
        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        .is_some_and(|e| e.checked())
}
pub(super) fn action(action: &str) {
    // The direct-role action is dispatched only by its trusted explicit button.
    if action == relay::ROLE_DIRECT_ACTION || SESSION.with_borrow(|s| s.desktop || !s.paired) {
        return;
    }
    if action == "relay.expand" {
        if let Some(el) = element("workspace") {
            let _ = el.toggle_attribute("data-expanded");
        }
    } else {
        chatting::request(action);
    }
}

pub(super) fn command(s: &Session, action: &str) -> Option<Value> {
    let project = &s.data.as_ref()?.project_id;
    let source = relay::source(s)?;
    let a = relay::attachment(s);
    let generation = a.and_then(|x| x["generation"].as_u64()).unwrap_or_default();
    let pane = element("relay")?;
    if pane.get_attribute("data-source")? != source
        || pane.get_attribute("data-generation")? != generation.to_string()
    {
        return None;
    }
    let mut body = json!({"projectId":project,"threadId":source,"generation":generation});
    match action {
        "relay.configure" | "relay.disable" => {
            let enabled = action == "relay.configure";
            let mut selected = Vec::new();
            if let Some(m) = s.mission() {
                body["missionId"] = json!(m.id);
                let inputs = document()
                    .query_selector_all("input[name=relay-actor]:checked")
                    .ok()?;
                let actors = relay::actors(m);
                for i in 0..inputs.length() {
                    let value = inputs.item(i)?.dyn_into::<HtmlInputElement>().ok()?.value();
                    if !actors.contains(&value.as_str()) {
                        return None;
                    }
                    selected.push(value);
                }
            }
            body["actors"] = json!(selected);
            body["enabled"] = json!(enabled);
            if enabled {
                body["provider"] = json!(field("relay-provider")?);
                body["model"] = json!(field("relay-model").filter(|m| !m.is_empty()));
                body["systemPrompt"] = json!(field("relay-prompt")?);
            } else {
                for key in ["provider", "model", "systemPrompt"] {
                    body[key] = a?[key].clone();
                }
            }
            for key in [
                "observeTranscript",
                "observeTools",
                "observeFiles",
                "allowSend",
            ] {
                body[key] = json!(enabled && checked(key));
            }
        }
        "relay.ask" if a?["enabled"] == true => body["prompt"] = json!(field("relay-question")?),
        "relay.peer" | "relay.advice" => {
            let supervisor = action == "relay.advice";
            let key = if supervisor { "advice" } else { "peer" };
            let sender = if supervisor {
                if a?["allowSend"] != true || a?["enabled"] != true {
                    return None;
                }
                relay::private(s)?
            } else {
                s.chat
                    .thread()
                    .filter(|t| t.status == "completed" && t.cockpit_pin.is_none())?
            };
            let recipient = field(&format!("{key}-recipient"))?;
            body = json!({"projectId":project,"senderThreadId":sender.id,"recipientThreadId":recipient,
                        "prompt":field(&format!("{key}-request"))?});
            if supervisor {
                body["generation"] = json!(generation);
            } else if s.chat.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot.project_id == *project && snapshot.thread_archive_v1
            }) {
                let revision = if recipient == "external" {
                    None
                } else {
                    let mut rows = s.chat.threads().iter().filter(|t| t.id == recipient);
                    let row = rows.next()?;
                    if row.archived || row.supervisor_for.is_some() || rows.next().is_some() {
                        return None;
                    }
                    Some(row.archive_revision)
                };
                body["expectedArchiveV1"] = json!({"senderRevision":sender.archive_revision,
                                                  "recipientRevision":revision});
            }
        }
        _ => return None,
    }
    Some(body)
}

// Equal snapshots normally leave the panel alone. Restore only the read-only
// projections cleared by an earlier failure, never the user's editable DOM.
pub(super) fn recover_receipts(origin: Option<&str>) {
    let Some(pane) = element("relay").filter(|e| e.has_attribute("data-receipts-unavailable"))
    else {
        return;
    };
    SESSION.with_borrow(|s| {
        let Some(source) = relay::source(s) else {
            return;
        };
        if !s.paired
            || s.desktop
            || !s.inspect
            || s.panel != Panel::Supervisor
            || s.notice.is_some()
            || s.chat.error.is_some()
            || origin != Some(source)
            || pane.get_attribute("data-source").as_deref() != Some(source)
            || !s.data.as_ref().zip(s.chat.snapshot.as_ref())
                .is_some_and(|(w, snap)| w.project_id == snap.project_id)
        {
            return;
        }
        let generation = relay::attachment(s)
            .and_then(|a| a["generation"].as_u64())
            .unwrap_or_default()
            .to_string();
        if pane.get_attribute("data-generation").as_deref() != Some(generation.as_str()) {
            return;
        }
        if let Some(thread) = s.chat.thread().filter(|_| s.chat.open) {
            if let Some(body) = element("relay-inbox-body") {
                body.set_inner_html(&relay::inbox_body(s, thread).into_string());
            }
            if let Some(body) = element("relay-outgoing-receipts") {
                body.set_inner_html(&relay::exchange_receipts(s, thread, false).into_string());
            }
        }
        if let Some((body, thread)) = element("relay-supervisor-receipts").zip(relay::private(s)) {
            body.set_inner_html(&relay::exchange_receipts(s, thread, true).into_string());
        }
        if let Some(error) = element("relay-error") {
            error.set_text_content(None);
        }
        let _ = pane.remove_attribute("data-receipts-unavailable");
    });
}

// Selection belongs to the focused peer editor and its exact mounted recipient.
fn focused_peer_draft(origin: Option<&str>) -> Option<(HtmlTextAreaElement, String, String)> {
    let pane = element("relay")?;
    let active = document().active_element()?;
    if pane.get_attribute("data-source").as_deref()? != origin?
        || active.id() != "peer-request" || !pane.contains(Some(&active))
    {
        return None;
    }
    let editor = active.dyn_into::<HtmlTextAreaElement>().ok()?;
    let recipient = pane.query_selector("#peer-recipient").ok()??
        .dyn_into::<HtmlSelectElement>().ok()?.value();
    if recipient.is_empty() { return None; }
    Some((editor, pane.get_attribute("data-generation")?, recipient))
}

pub(super) fn update(action: &str, origin: Option<&str>, configure: bool) {
    let Some(content) = element("detail-content").filter(|_| {
        SESSION.with_borrow(|s| s.inspect && s.panel == Panel::Supervisor && !s.desktop)
    }) else {
        return;
    };
    if SESSION.with_borrow(|s| relay::source(s).is_none()) {
        // A readback can archive or remove the selected chat. Do not keep
        // the previous source's controls or receipt contents on screen.
        if element("relay").is_some() {
            SESSION.with_borrow(|s| content.set_inner_html(&relay::panel(s).into_string()));
        }
        return;
    }
    if let Some(reason) = SESSION.with_borrow(|s| s.chat.error.clone()) {
        if let Some(el) = element("relay-error") {
            el.set_text_content(Some(&reason));
        }
        if let Some(pane) = element("relay") {
            let _ = pane.set_attribute("data-receipts-unavailable", "");
        }
        // The general chat view keeps its previous snapshot for recovery.
        // Do not leave old receipt rows mounted for a failed relay readback.
        if let Some(body) = element("relay-inbox-body") {
            body.set_text_content(Some(relay::INBOX_UNAVAILABLE));
        }
        for id in ["relay-outgoing-receipts", "relay-supervisor-receipts"] {
            if let Some(body) = element(id) {
                body.set_text_content(None);
            }
        }
        return;
    }
    let same = SESSION.with_borrow(|s| {
        !configure
            && origin == relay::source(s)
            && element("relay").and_then(|e| e.get_attribute("data-generation"))
                == Some(
                    relay::attachment(s)
                        .and_then(|a| a["generation"].as_u64())
                        .unwrap_or_default()
                        .to_string(),
                )
    });
    // Never carry private drafts or grant edits to a different source or generation.
    let prior_role_witness = role_root().and_then(|root| RoleMount::current(&root)).and_then(|m| m.witness().zip(m.epoch()));
    let role_draft = (same && action != relay::ROLE_DIRECT_ACTION).then(role_draft).flatten();
    let mut keep = Vec::new();
    let mut grants = Vec::new();
    let mut opened = Vec::new();
    if same {
        for id in [
            "relay-provider",
            "relay-model",
            "relay-prompt",
            "relay-question",
            "peer-request",
            "advice-request",
            "peer-recipient",
            "advice-recipient",
        ] {
            if matches!(
                (action, id),
                ("relay.ask", "relay-question")
                    | ("relay.peer", "peer-request")
                    | ("relay.advice", "advice-request")
            ) {
                continue;
            }
            if let Some(value) = field(id) {
                keep.push((id, value));
            }
        }
        if let Ok(items) = content.query_selector_all("input[type=checkbox]") {
            for i in 0..items.length() {
                if let Some(el) = items
                    .item(i)
                    .and_then(|n| n.dyn_into::<HtmlInputElement>().ok())
                {
                    grants.push((el.id(), el.value(), el.checked()));
                }
            }
        }
        for id in [
            "relay-grants",
            "relay-observations",
            "relay-peers",
            "relay-inbox",
        ] {
            if let Some(el) = element(id) {
                opened.push((id, el.has_attribute("open")));
            }
        }
    }
    let focus_id = document()
        .active_element()
        .filter(|e| content.contains(Some(e)))
        .map(|e| e.id());
    let peer_selection = if same && action != "relay.peer" && focus_id.as_deref() == Some("peer-request") {
        focused_peer_draft(origin).and_then(|(editor, generation, recipient)| {
            Some((generation, recipient, editor.selection_start().ok()??,
                editor.selection_end().ok()??, editor.selection_direction().ok()??))
        })
    } else { None };
    let scroll = content.scroll_top();
    SESSION.with_borrow(|s| content.set_inner_html(&relay::panel(s).into_string()));
    sync_role_controls();
    let same_role = prior_role_witness.as_ref().is_some_and(|w|
        role_root().and_then(|root| RoleMount::current(&root)).and_then(|m| m.witness().zip(m.epoch())).as_ref() == Some(w));
    if let Some(draft) = role_draft { restore_role_draft(draft); }
    for (id, value) in keep {
        if let Some(el) = element(id) {
            if let Some(x) = el.dyn_ref::<HtmlTextAreaElement>() {
                x.set_value(&value);
            }
            if let Some(x) = el.dyn_ref::<HtmlSelectElement>() {
                x.set_value(&value);
            }
            if let Some(x) = el.dyn_ref::<HtmlInputElement>() {
                x.set_value(&value);
            }
        }
    }
    if let Ok(items) = content.query_selector_all("input[type=checkbox]") {
        for i in 0..items.length() {
            if let Some(el) = items
                .item(i)
                .and_then(|n| n.dyn_into::<HtmlInputElement>().ok())
            {
                if let Some((_, _, checked)) = grants
                    .iter()
                    .find(|(id, v, _)| *id == el.id() && *v == el.value())
                {
                    el.set_checked(*checked);
                }
            }
        }
    }
    for (id, open) in opened {
        if let Some(el) = element(id) {
            let _ = el.toggle_attribute_with_force("open", open);
        }
    }
    if let Some(el) = element("private-history") {
        el.set_scroll_top(el.scroll_height());
    }
    if let Some(id) = focus_id {
        if !id.is_empty() && (!id.starts_with("relay-role-") || same_role) {
            focus(&id);
        }
    }
    if let Some((generation, recipient, start, end, direction)) = peer_selection {
        if let Some((editor, _, _)) = focused_peer_draft(origin)
            .filter(|(_, g, r)| g == &generation && r == &recipient)
        {
            let _ = editor.set_selection_range_with_direction(start, end, &direction);
        }
    }
    content.set_scroll_top(scroll);
}
