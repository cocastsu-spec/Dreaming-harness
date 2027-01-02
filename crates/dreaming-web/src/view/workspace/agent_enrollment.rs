//! Explicit private owner enrollment. This view never captures or recalls
//! memory, authorizes an agent, or starts a provider. Host receipts are
//! last-checked presentation only; the exact ticket is not a credential.
use super::*;
pub(crate) mod memory;
use dreaming_ui_contract::agent_enrollment::{
    parse_enrollment_epoch, valid_project_id, Inspection, Query, Relation, Reply,
    Selection, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
};

pub(crate) fn available(s: &Session) -> bool {
    s.desktop && s.paired && s.ready && !s.start_stale && s.pending_revision.is_none()
        && s.data.as_ref().is_some_and(|w| w.agent_enrollment_v1 && valid_project_id(&w.project_id))
}

pub(crate) fn entry() -> Html {
    html! {
        section.workspace-help #agent-enrollment-entry aria-labelledby="agent-enrollment-entry-title" {
            h3 #agent-enrollment-entry-title { "Owner agent enrollment" }
            p { "Manage one local enrollment for this project. Enrollment alone does not save or recall agent memory or grant access." }
            p { button type="button" #agent-enrollment-open disabled aria-controls="agent-enrollment-panel" { "Manage enrollment" } }
            p #agent-enrollment-entry-status role="status" {}
        }
    }
}

pub(crate) fn panel() -> Html {
    html! {
        section.workspace-help #agent-enrollment-panel aria-labelledby="agent-enrollment-title" hidden inert {
            h3 #agent-enrollment-title { "Owner agent enrollment" }
            p { button type="button" #agent-enrollment-back disabled { "Back to project actions" } }
            p { "One explicit local enrollment lifetime at a time. Revoke it before enrolling another conversation. No automatic memory, provider call or permission is enabled by enrollment." }
            p #agent-enrollment-selected { "No eligible selected conversation identified." }
            p { button type="button" #agent-enrollment-check disabled { "Check enrollment" } }
            p #agent-enrollment-status role="status" { "Choose Check enrollment to read the current local record." }
            p #agent-enrollment-epoch hidden {}
            p { button type="button" #agent-enrollment-review-enroll disabled { "Review enrollment" } }
            p { button type="button" #agent-enrollment-review-revoke disabled { "Review revocation" } }
            div #agent-enrollment-confirm role="group" aria-label="Confirm enrollment change" hidden {
                p #agent-enrollment-confirm-message {}
                p {
                    button type="button" #agent-enrollment-confirm-cancel disabled { "Cancel review" }
                    " "
                    button type="button" #agent-enrollment-confirm-action disabled { "Confirm change" }
                }
            }
            // No memory controls are rendered here. Only the exact private
            // marker can populate these two empty local mount slots.
            div #agent-memory-entry-slot hidden inert {}
            div #agent-memory-panel-slot hidden inert {}
        }
    }
}

// The renderer does not possess durable owner Direct lineage or the private
// DirectTip. Use its accepted ordinary-chat row only as an optional selection
// hint. A missing/unsupported candidate must not disable Inspect or Revoke.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct VisibleSelection {
    pub(crate) chat_open: bool,
    pub(crate) key: Option<String>,
    pub(crate) row: Option<(String, u32, u32)>,
    pub(crate) candidate: Option<Selection>,
    pub(crate) title: Option<String>,
}

pub(crate) fn visible_selection(s: &Session) -> Option<VisibleSelection> {
    let w = s.data.as_ref()?;
    let key = if s.chat.open { s.chat.selected.as_ref() } else { None };
    // Retain a bounded exact local selection even when the wire candidate is
    // None; an ineligible A→B must not be mistaken for the same view.
    if key.is_some_and(|k| k.len() > 128) { return None; }
    let mut out = VisibleSelection {
        chat_open: s.chat.open, key: key.cloned(), row: None, candidate: None, title: None,
    };
    let Some(key) = key else { return Some(out); };
    let Some(snapshot) = s.chat.snapshot.as_ref().filter(|d| d.local && d.project_id == w.project_id
        && d.threads.len() <= 256) else { return Some(out); };
    let mut rows = snapshot.threads.iter().filter(|t| t.id == *key);
    let Some(t) = rows.next() else { return Some(out); };
    if rows.next().is_some() { return Some(out); }
    if t.turn_id.len() > 128 { return None; }
    out.row = Some((t.turn_id.clone(), t.archive_revision, t.title_revision));
    let selection = Selection { thread_id: key.clone(), turn_id: t.turn_id.clone(), archive_revision: t.archive_revision };
    if !selection.valid() || s.chat.pending || s.chat.error.is_some()
        || s.chat.retry.is_some() || s.chat.relay_retry.is_some() || s.chat.local.pending.is_some()
        || s.chat.route.is_some()
        || snapshot.threads.iter().filter(|other| other.turn_id == t.turn_id).take(2).count() != 1
        || t.provider != "codex" || t.mode != "read-only" || t.profile.is_some()
        || t.status != "completed" || t.archived || t.stopping || t.approval.is_some()
        || t.supervisor_for.is_some() || t.cockpit_pin.is_some()
        || t.reported_plan.is_some() || t.retry_reported
    { return Some(out); }
    #[cfg(any(target_arch = "wasm32", test))]
    if !s.chat.held.empty() { return Some(out); }
    // A title labels only the currently selected local row, never a prior
    // enrollment or an other/unavailable relation. The raw ID is not markup.
    out.title = (t.title.len() <= 512 && !t.title.trim().is_empty()
        && !t.title.chars().any(|c| c.is_control() || matches!(c,
            '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')))
        .then(|| t.title.clone());
    out.candidate = Some(selection);
    Some(out)
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Context {
    pub(crate) project: String,
    pub(crate) revision: u64,
    pub(crate) pairing: u32,
    // Existing ordinary navigation witness: A→B→A cannot resurrect an old
    // review while its original mounted modal and scope are still retained.
    pub(crate) navigation: u32,
    pub(crate) selected: VisibleSelection,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change { Enroll, Revoke }

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Review {
    context: Context,
    query: Query,
    previous_epoch: i64,
    pub(crate) change: Change,
}

struct Accepted { context: Context, epoch: i64, inspection: Inspection }
struct Attempt { sequence: u64, context: Context, query: Query, previous_epoch: Option<i64> }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DisplayKind {
    Unavailable, Eligible, ActiveSelected, ActiveOther, Retired, Enrolled, Revoked,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Display { pub(crate) kind: DisplayKind, pub(crate) epoch: i64 }
impl Display {
    pub(crate) fn message(self) -> &'static str {
        match self.kind {
            DisplayKind::Unavailable => "Last check: no active enrollment. No eligible selected conversation was verified.",
            DisplayKind::Eligible if self.epoch > 0 => "Last check: previous lifetime retired. The selected conversation is eligible for a new enrollment.",
            DisplayKind::Eligible => "Last check: the selected conversation is eligible for enrollment. Review before confirming.",
            DisplayKind::ActiveSelected => "Last check: an active enrollment belongs to the selected conversation. This does not send or recall memory.",
            DisplayKind::ActiveOther => "Last check: this project has an active enrollment, not verified for the selected conversation. Revoke it before enrolling another.",
            DisplayKind::Retired => "Last check: no active enrollment. A prior lifetime was retired. No prior details are shown.",
            DisplayKind::Enrolled => "Enrollment confirmed. Choose Check enrollment to manage it. No memory or agent access was enabled.",
            DisplayKind::Revoked => "Revocation confirmed. Choose Check enrollment before starting a new lifetime. Backups and copies are not erased.",
        }
    }
}

#[derive(Default)]
pub(crate) struct Model {
    sequence: u64,
    pending: Option<Attempt>,
    accepted: Option<Accepted>,
    confirmed: Option<Display>,
    retired: bool,
}

pub(crate) fn parse_reply(raw: &str) -> Option<Reply> {
    if raw.len() > MAX_RESPONSE_BYTES || raw.bytes().find(|b| !b.is_ascii_whitespace()) != Some(b'{') {
        return None;
    }
    let reply: Reply = serde_json::from_str(raw).ok()?;
    reply.valid().then_some(reply)
}

impl Model {
    pub(crate) fn pending(&self) -> bool { self.pending.is_some() }
    pub(crate) fn retired(&self) -> bool { self.retired }
    pub(crate) fn owns(&self, sequence: u64) -> bool {
        !self.retired && self.pending.as_ref().is_some_and(|a| a.sequence == sequence)
    }
    pub(crate) fn clear(&mut self) {
        self.pending = None; self.accepted = None; self.confirmed = None;
    }
    pub(crate) fn retire(&mut self) { self.clear(); self.retired = true; }
    fn begin(&mut self, context: &Context, query: Query, previous_epoch: Option<i64>) -> Option<u64> {
        if self.retired || self.pending() || !query.valid() { return None; }
        let sequence = self.sequence.checked_add(1)?;
        self.sequence = sequence;
        self.clear();
        self.pending = Some(Attempt { sequence, context: context.clone(), query, previous_epoch });
        Some(sequence)
    }
    pub(crate) fn inspect(&mut self, c: &Context) -> Option<u64> {
        self.begin(c, Query::Inspect { project_id: c.project.clone(), expected_revision: c.revision.to_string(),
            selection: c.selected.candidate.clone() }, None)
    }
    pub(crate) fn review(&self, c: &Context, change: Change) -> Option<Review> {
        let accepted = self.accepted.as_ref().filter(|a| &a.context == c)?;
        if self.retired || self.pending() { return None; }
        let query = match (change, &accepted.inspection) {
            (Change::Enroll, Inspection::Eligible { ticket }) => Query::Enroll {
                project_id: c.project.clone(), expected_revision: c.revision.to_string(),
                selection: c.selected.candidate.clone()?, ticket: ticket.clone(),
            },
            (Change::Revoke, Inspection::Enrolled { enrollment, ticket, .. }) => Query::Revoke {
                project_id: c.project.clone(), expected_revision: c.revision.to_string(),
                enrollment: enrollment.clone(), ticket: ticket.clone(),
            },
            _ => return None,
        };
        Some(Review { context: c.clone(), query, previous_epoch: accepted.epoch, change })
    }
    pub(crate) fn can_review(&self, c: &Context, change: Change) -> bool { self.review(c, change).is_some() }
    pub(crate) fn active_identity(&self,c:&Context)->Option<dreaming_ui_contract::agent_enrollment::Identity>{
        if self.retired || self.pending(){return None;}
        let a=self.accepted.as_ref().filter(|a|&a.context==c)?;
        match &a.inspection {Inspection::Enrolled{enrollment,..} if enrollment.epoch()==Some(a.epoch)=>Some(enrollment.clone()),_=>None}
    }
    pub(crate) fn confirm(&mut self, c: &Context, review: Review) -> Option<u64> {
        if self.review(c, review.change).as_ref() != Some(&review) { return None; }
        // Consume the exact accepted purpose before dispatch; even an
        // uncertain response cannot make that ticket actionable again.
        self.begin(c, review.query, Some(review.previous_epoch))
    }
    pub(crate) fn wire(&self, c: &Context, sequence: u64) -> Option<String> {
        let a = self.pending.as_ref().filter(|a| self.owns(sequence) && &a.context == c)?;
        let value = serde_json::to_string(&a.query).ok()?;
        (value.len() <= MAX_REQUEST_BYTES).then_some(value)
    }
    pub(crate) fn fail(&mut self, sequence: u64) -> bool {
        if !self.owns(sequence) { return false; }
        self.clear(); true
    }
    pub(crate) fn accept(&mut self, c: &Context, sequence: u64, reply: Reply) -> Option<Display> {
        if !self.owns(sequence) { return None; }
        let a = self.pending.take()?;
        if &a.context != c || !reply.valid() { self.clear(); return None; }
        let matches = |p: &str, r: &str| p == c.project && r == c.revision.to_string();
        let display = match (a.query, reply) {
            (Query::Inspect { selection: expected, .. }, Reply::Inspect { project_id, revision,
                enrollment_epoch, selection, inspection }) if matches(&project_id, &revision) && selection == expected => {
                let epoch = parse_enrollment_epoch(&enrollment_epoch)?;
                self.accepted = Some(Accepted { context: c.clone(), epoch, inspection });
                return self.display();
            }
            (Query::Enroll { selection: expected, ticket: prior, .. }, Reply::Enroll { project_id, revision,
                enrollment_epoch, selection, enrollment, ticket }) if matches(&project_id, &revision)
                && selection == expected && ticket == prior => {
                let epoch = Self::next_epoch(a.previous_epoch, &enrollment_epoch)?;
                if enrollment.epoch() != Some(epoch) { return None; }
                Display { kind: DisplayKind::Enrolled, epoch }
            }
            (Query::Revoke { enrollment: expected, ticket: prior, .. }, Reply::Revoke { project_id, revision,
                enrollment_epoch, enrollment, ticket }) if matches(&project_id, &revision)
                && enrollment == expected && ticket == prior => {
                let epoch = Self::next_epoch(a.previous_epoch, &enrollment_epoch)?;
                Display { kind: DisplayKind::Revoked, epoch }
            }
            _ => { self.clear(); return None; }
        };
        // The echoed ticket is consumed. Do not keep a new actionable
        // identity or ticket in a receipt-only presentation.
        self.confirmed = Some(display);
        Some(display)
    }
    fn next_epoch(previous: Option<i64>, raw: &str) -> Option<i64> {
        let epoch = parse_enrollment_epoch(raw)?;
        (previous?.checked_add(1)? == epoch).then_some(epoch)
    }
    pub(crate) fn display(&self) -> Option<Display> {
        if let Some(a) = &self.accepted {
            let kind = match &a.inspection {
                Inspection::Unavailable if a.epoch > 0 => DisplayKind::Retired,
                Inspection::Unavailable => DisplayKind::Unavailable,
                Inspection::Eligible { .. } => DisplayKind::Eligible,
                Inspection::Enrolled { relation: Relation::Selected, .. } => DisplayKind::ActiveSelected,
                Inspection::Enrolled { relation: Relation::OtherOrUnavailable, .. } => DisplayKind::ActiveOther,
            };
            Some(Display { kind, epoch: a.epoch })
        } else { self.confirmed }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_ui_contract::agent_enrollment::Identity;
    fn key(c: char) -> String { c.to_string().repeat(64) }
    fn selected(c: char) -> Selection { Selection { thread_id: key(c), turn_id: key('b'), archive_revision: 4 } }
    fn context() -> Context { Context { project: format!("sha256:{}", key('a')), revision: u64::MAX,
        pairing: 1, navigation: 3, selected: VisibleSelection { chat_open: true, key: Some(key('c')),
            row: Some((key('b'),4,0)), candidate: Some(selected('c')), title: Some("Owner <chat>".into()) } } }
    fn identity(epoch: i64, c: char) -> Identity { Identity {
        agent_id: format!("ag-v1-{epoch:016x}-{}", key(c)), lifetime_id: format!("al-v1-{epoch:016x}-{}", key('b')),
    } }
    fn inspect_reply(c: &Context, epoch: i64, inspection: Inspection) -> Reply { Reply::Inspect {
        project_id: c.project.clone(), revision: c.revision.to_string(), enrollment_epoch: epoch.to_string(),
        selection: c.selected.candidate.clone(), inspection,
    } }
    fn eligible(c: &Context, epoch: i64, ticket: char) -> Model {
        let mut m=Model::default(); let a=m.inspect(c).unwrap();
        assert!(matches!(m.accept(c,a,inspect_reply(c,epoch,Inspection::Eligible{ticket:key(ticket)})),
            Some(Display{kind:DisplayKind::Eligible,..}))); m
    }
    fn active(c: &Context, id: Identity, relation: Relation) -> Model {
        let mut m=Model::default(); let a=m.inspect(c).unwrap();
        assert!(m.accept(c,a,inspect_reply(c,id.epoch().unwrap(),Inspection::Enrolled{
            enrollment:id,relation,ticket:key('e')})).is_some()); m
    }
    fn enroll_reply(c:&Context, epoch:i64, ticket:char)->Reply { Reply::Enroll {
        project_id:c.project.clone(),revision:c.revision.to_string(),enrollment_epoch:epoch.to_string(),
        selection:c.selected.candidate.clone().unwrap(),enrollment:identity(epoch,'f'),ticket:key(ticket),
    } }
    fn sample_session() -> Session {
        let c=context();let mut s=Session::default();s.desktop=true;
        s.receive(Workspace{project_id:c.project,agent_enrollment_v1:true,..Default::default()});
        s.chat.open=true;
        s.chat.selected=Some(key('c'));
        let mut d:crate::chat::Snapshot=serde_json::from_value(serde_json::json!({
            "projectId":s.data.as_ref().unwrap().project_id,"providers":[],"threads":[{
                "id":key('c'),"turnId":key('b'),"provider":"codex","title":"Current chat","status":"completed",
                "mode":"read-only","stopping":false,"archiveRevision":4,"messages":[]
            }]
        })).unwrap();d.local=true;s.chat.snapshot=Some(d);s
    }

    #[test]
    fn enrollment_menu_requires_exact_native_marker_and_is_separate_from_notes() {
        let mut s=sample_session();assert!(available(&s));
        s.data.as_mut().unwrap().project_notes_v1=true;
        let html=super::super::dialog(&s).unwrap().into_string();
        assert!(html.contains("id=\"project-notes\"") && html.contains("id=\"agent-enrollment-entry\"")
            && html.contains("id=\"agent-enrollment-panel\"") && html.contains("Choose Check enrollment"));
        for html in [entry().into_string(),panel().into_string()] {
            assert!(!html.contains("data-action") && !html.contains("<form") && !html.contains("autofocus")
                && !html.contains("agentId") && !html.contains("lifetimeId") && !html.contains("ticket"));
        }
        s.desktop=false;assert!(!available(&s));
        assert!(!super::super::dialog(&s).unwrap().into_string().contains("agent-enrollment-entry"));
        s.desktop=true;
        let mut old_wire=serde_json::to_value(s.data.as_ref().unwrap()).unwrap();
        old_wire.as_object_mut().unwrap().remove("agentEnrollmentV1");
        s.data=Some(serde_json::from_value(old_wire).unwrap());assert!(!available(&s));
        s.data.as_mut().unwrap().agent_enrollment_v1=true;
        s.start_stale=true;assert!(!available(&s));s.start_stale=false;
        s.deny_access("refresh",403);assert!(!available(&s));
    }

    #[test]
    fn enrollment_selected_hint_is_unique_current_local_and_never_ordinary_lineage_authority() {
        let mut s=sample_session();let hint=visible_selection(&s).unwrap();
        assert!(hint.candidate==Some(selected('c')) && hint.title.as_deref()==Some("Current chat"));
        let d=s.chat.snapshot.as_mut().unwrap();d.local=false;
        assert!(visible_selection(&s).unwrap().candidate.is_none());
        s.chat.snapshot.as_mut().unwrap().local=true;
        s.chat.snapshot.as_mut().unwrap().threads[0].archived=true;
        let archived=visible_selection(&s).unwrap();
        assert!(archived.candidate.is_none() && archived.key==hint.key && archived.row==hint.row);
        s.chat.snapshot.as_mut().unwrap().threads[0].archived=false;
        s.chat.snapshot.as_mut().unwrap().threads[0].profile=Some(serde_json::json!({}));
        assert!(visible_selection(&s).unwrap().candidate.is_none());
        s.chat.snapshot.as_mut().unwrap().threads[0].profile=None;
        s.chat.snapshot.as_mut().unwrap().threads[0].provider="claude".into();
        assert!(visible_selection(&s).unwrap().candidate.is_none());
        s.chat.snapshot.as_mut().unwrap().threads[0].provider="codex".into();
        s.chat.retry=Some(serde_json::json!({}));assert!(visible_selection(&s).unwrap().candidate.is_none());
        s.chat.retry=None;s.chat.local=crate::chat::Local::loading(1);
        assert!(visible_selection(&s).unwrap().candidate.is_none());s.chat.local=Default::default();
        // Duplicate accepted row, not a first-match choice.
        let duplicated:crate::chat::Thread=serde_json::from_value(serde_json::json!({
            "id":key('c'),"turnId":key('d'),"provider":"codex","title":"Duplicate","status":"completed",
            "stopping":false,"messages":[] } )).unwrap();
        s.chat.snapshot.as_mut().unwrap().threads.push(duplicated);
        assert!(visible_selection(&s).unwrap().candidate.is_none());
        s.chat.selected=Some(key('d'));assert!(visible_selection(&s).unwrap().key!=hint.key);
        s.chat.open=false;assert!(visible_selection(&s).unwrap().candidate.is_none());
    }

    #[test]
    fn enrollment_reply_is_raw_closed_bounded_and_exact_current_selection_scope() {
        let c=context();let good=inspect_reply(&c,0,Inspection::Eligible{ticket:key('e')});
        let raw=serde_json::to_string(&good).unwrap();assert!(parse_reply(&raw).is_some());
        assert!(parse_reply("[]").is_none());assert!(parse_reply(&format!("{}{}"," ".repeat(MAX_RESPONSE_BYTES),raw)).is_none());
        assert!(parse_reply(&format!("{{\"operation\":\"inspect\",{}",&raw[1..])).is_none());
        let mut array=serde_json::to_value(&good).unwrap();array["selection"]=serde_json::json!([key('c'),key('b'),4]);
        assert!(parse_reply(&array.to_string()).is_none());
        let mut m=Model::default();
        for changed in [Context{project:format!("sha256:{}",key('d')),..c.clone()},Context{revision:0,..c.clone()},
            Context{selected:VisibleSelection{candidate:Some(selected('d')),..c.selected.clone()},..c.clone()}] {
            let a=m.inspect(&c).unwrap();assert!(m.accept(&c,a,inspect_reply(&changed,0,Inspection::Eligible{ticket:key('e')})).is_none());
            assert!(!m.can_review(&c,Change::Enroll));
        }
        let a=m.inspect(&c).unwrap();let mut changed=c.clone();changed.navigation+=2; // A→B→A
        assert!(m.accept(&changed,a,good).is_none() && !m.can_review(&changed,Change::Enroll));
    }

    #[test]
    fn enrollment_review_and_receipt_consume_exact_ticket_epoch_and_never_replay() {
        let c=context();let mut m=eligible(&c,2,'e');let review=m.review(&c,Change::Enroll).unwrap();
        let mut changed=c.clone();changed.pairing+=1;assert!(m.confirm(&changed,review.clone()).is_none());
        changed=c.clone();changed.navigation+=2;assert!(m.confirm(&changed,review.clone()).is_none());
        let fresh=m.inspect(&c).unwrap();assert!(m.accept(&c,fresh,inspect_reply(&c,2,Inspection::Eligible{ticket:key('f')})).is_some());
        assert!(m.confirm(&c,review).is_none());
        let review=m.review(&c,Change::Enroll).unwrap();let sequence=m.confirm(&c,review).unwrap();
        assert!(!m.can_review(&c,Change::Enroll) && m.inspect(&c).is_none());
        let wire:Query=serde_json::from_str(&m.wire(&c,sequence).unwrap()).unwrap();
        assert!(matches!(wire,Query::Enroll{ticket,selection,..} if ticket==key('f') && selection==selected('c')));
        assert!(m.accept(&c,sequence,enroll_reply(&c,5,'f')).is_none()); // valid new identity, wrong +1
        let mut m=eligible(&c,2,'f');let review=m.review(&c,Change::Enroll).unwrap();let lost=m.confirm(&c,review).unwrap();
        assert!(m.fail(lost) && !m.can_review(&c,Change::Enroll));
        let fresh=m.inspect(&c).unwrap();assert!(m.accept(&c,lost,enroll_reply(&c,3,'f')).is_none() && m.owns(fresh));
        assert!(m.accept(&c,fresh,inspect_reply(&c,2,Inspection::Eligible{ticket:key('d')})).is_some());
        let review=m.review(&c,Change::Enroll).unwrap();let sent=m.confirm(&c,review).unwrap();
        assert!(matches!(m.accept(&c,sent,enroll_reply(&c,3,'d')),Some(Display{kind:DisplayKind::Enrolled,epoch:3})));
        assert!(!m.can_review(&c,Change::Enroll) && !m.can_review(&c,Change::Revoke) && m.wire(&c,sent).is_none());
    }

    #[test]
    fn enrollment_other_or_unavailable_can_revoke_and_retired_never_exposes_prior_identity() {
        let mut c=context();c.selected.candidate=None;c.selected.title=None;
        let id=identity(3,'a');let mut m=active(&c,id.clone(),Relation::OtherOrUnavailable);
        let display=m.display().unwrap();assert!(display.kind==DisplayKind::ActiveOther);
        assert!(!display.message().contains(&id.agent_id) && !display.message().contains(&id.lifetime_id));
        assert!(m.review(&c,Change::Enroll).is_none());
        let review=m.review(&c,Change::Revoke).unwrap();let a=m.confirm(&c,review).unwrap();
        let wrong=Reply::Revoke{project_id:c.project.clone(),revision:c.revision.to_string(),enrollment_epoch:"4".into(),
            enrollment:identity(3,'c'),ticket:key('e')};
        assert!(m.accept(&c,a,wrong).is_none() && !m.can_review(&c,Change::Revoke));
        let mut m=active(&c,id.clone(),Relation::OtherOrUnavailable);let review=m.review(&c,Change::Revoke).unwrap();let a=m.confirm(&c,review).unwrap();
        let exact=Reply::Revoke{project_id:c.project.clone(),revision:c.revision.to_string(),enrollment_epoch:"4".into(),
            enrollment:id,ticket:key('e')};
        assert!(matches!(m.accept(&c,a,exact),Some(Display{kind:DisplayKind::Revoked,epoch:4})));
        let fresh=m.inspect(&c).unwrap();assert!(matches!(m.accept(&c,fresh,inspect_reply(&c,4,Inspection::Unavailable)),
            Some(Display{kind:DisplayKind::Retired,epoch:4})));
        let read=m.inspect(&c).unwrap();m.retire();assert!(m.accept(&c,read,inspect_reply(&c,4,Inspection::Unavailable)).is_none());
        assert!(m.display().is_none() && m.inspect(&c).is_none() && !m.can_review(&c,Change::Revoke));
    }

    #[test]
    fn enrollment_mutation_rejects_wrong_ticket_project_revision_or_operation() {
        let c=context();
        for receipt in [enroll_reply(&c,3,'d'),enroll_reply(&c,3,'e'),enroll_reply(&c,3,'e'),
            inspect_reply(&c,2,Inspection::Eligible{ticket:key('e')})].into_iter().enumerate().map(|(i,mut r)| {
            if i==1 {if let Reply::Enroll{project_id,..}=&mut r {*project_id=format!("sha256:{}",key('d'));}}
            if i==2 {if let Reply::Enroll{revision,..}=&mut r {*revision="0".into();}}
            r
        }) {
            let mut m=eligible(&c,2,'e');let review=m.review(&c,Change::Enroll).unwrap();let a=m.confirm(&c,review).unwrap();
            assert!(receipt.valid());
            assert!(m.accept(&c,a,receipt).is_none() && m.display().is_none() && !m.can_review(&c,Change::Enroll));
        }
        let mut m=eligible(&c,2,'e');let review=m.review(&c,Change::Enroll).unwrap();let a=m.confirm(&c,review).unwrap();
        let mut changed=c.clone();changed.navigation+=2;
        assert!(m.accept(&changed,a,enroll_reply(&c,3,'e')).is_none() && !m.can_review(&changed,Change::Revoke));
    }

    #[test]
    fn enrollment_source_guards_original_notes_cue_navigation_and_denial_order() {
        // Exact source-wiring oracle, not actual browser or Windows evidence.
        let workspace=include_str!("../../browser/workspace.rs");
        let rebind=include_str!("../../browser/rebind.rs");
        let dom=include_str!("../../browser/workspace/agent_enrollment.rs");
        let cue=include_str!("../../browser/mission_handoff.rs");
        assert!(workspace.contains("project_notes::rebind_blocked() || agent_enrollment::rebind_blocked()"));
        assert!(workspace.contains("!project_notes::guard_close(&dialog) && !agent_enrollment::guard_close(&dialog)"));
        assert!(workspace.contains("agent_enrollment::blocks_navigation(&dialog)"));
        assert!(workspace.contains("agent_enrollment::detached()") && workspace.contains("agent_enrollment::retire_dialog(&dialog)"));
        for (start,end) in [("fn prepare()","fn release()"),("fn before_switch()","fn cancel_switch()")] {
            let block=&rebind[rebind.find(start).unwrap()..rebind.find(end).unwrap()];
            assert!(block.find("workspace::notes_rebind_blocked()").unwrap()<block.find("workspace::close()").unwrap());
        }
        assert!(cue.contains("dialog[open], [aria-modal=true]"));
        let enter=&dom[dom.find("fn enter(").unwrap()..dom.find("fn back(").unwrap()];
        assert!(enter.find("project_notes::guard_close(dialog)").unwrap()<enter.find("cover(dialog, nodes)").unwrap());
        assert!(enter.find("knowledge_pending(dialog)").unwrap()<enter.find("cover(dialog, nodes)").unwrap());
        assert!(workspace.contains("state: Rc<RefCell<KnowledgeState>>") && workspace.contains("mounted.map(|b| b.state.as_ref())"));
        assert!(workspace.contains("bound_knowledge_node(dialog, \"#project-knowledge-results\").as_ref() == Some(&binding.result)"));
        let binding=&workspace[workspace.find("fn bind_knowledge(").unwrap()..workspace.find("fn knowledge_pending(").unwrap()];
        assert!(binding.find("agent_enrollment::blocks_navigation(&dialog)").unwrap()<binding.find("let action = if search").unwrap());
        let read=&workspace[workspace.find("let reply = if current_dialog(&dialog)").unwrap()..];
        assert!(read.find("!agent_enrollment::blocks_navigation(&dialog)").unwrap()<read.find("read_knowledge(input).await").unwrap());
        let reveal=&workspace[workspace.find("fn reveal_knowledge(").unwrap()..workspace.find("fn knowledge_feedback(").unwrap()];
        assert!(reveal.find("[hidden], [inert], [aria-hidden=true]").unwrap()<reveal.find("get_bounding_client_rect()").unwrap());
        assert!(dom.contains("navigation: NAVIGATION.get()") && dom.contains("chatting::role_transport_busy()") && dom.contains("event.is_trusted()") && dom.contains("event.stop_propagation()"));
        assert!(dom.contains("self.node.parent_element()") && dom.contains("self.node.get_attribute(\"hidden\")"));
        assert!(dom.contains(r#"attr(&self.node, "hidden", &self.hidden)"#));
        let reply=&dom[dom.find("let response = send(ROUTE").unwrap()..];
        assert!(reply.find("editor_dom::denied(expected.pairing, r.status())").unwrap()<reply.find("!current(&dialog").unwrap());
        assert!(!dom.contains("local_storage(") && !dom.contains("session_storage(") && !dom.contains("data-ticket"));
    }

    #[test]
    fn enrollment_knowledge_gate_uses_actual_shared_pending_state_not_removed_marker() {
        use std::{cell::RefCell,rc::Rc};
        use super::super::{knowledge_blocks_enrollment,KnowledgeState};
        let state=Rc::new(RefCell::new(KnowledgeState::default()));
        let request=Rc::clone(&state); // same object retained by the actual listener
        assert!(!knowledge_blocks_enrollment(Some(state.as_ref()),false));
        request.borrow_mut().pending=true;
        assert!(knowledge_blocks_enrollment(Some(state.as_ref()),false)); // aria marker lost/removed
        assert!(knowledge_blocks_enrollment(Some(state.as_ref()),true));
        assert!(knowledge_blocks_enrollment(None,false)); // missing/replaced/partial binding
        request.borrow_mut().pending=false;
        assert!(knowledge_blocks_enrollment(Some(state.as_ref()),true)); // optional UI defense
        assert!(!knowledge_blocks_enrollment(Some(state.as_ref()),false));
        let busy_borrow=request.borrow_mut(); // fail closed even during a reentrant state borrow
        assert!(knowledge_blocks_enrollment(Some(state.as_ref()),false));drop(busy_borrow);
        assert!(!knowledge_blocks_enrollment(Some(state.as_ref()),false));
    }
}
