//! Explicit owner-only note UI. A local ticket is an ephemeral accepted
//! readback, not a credential, durable Store witness or agent instruction.
use super::*;
use dreaming_ui_contract::project_notes::{
    valid_body, valid_note_id, valid_project_id, valid_ticket, parse_note_revision,
    parse_workspace_revision, Provenance, Query, Reply, Summary, MAX_BODY_BYTES,
    MAX_LIVE, MAX_PREVIEW_BYTES, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES,
};

pub(crate) fn available(s: &Session) -> bool {
    s.desktop && s.paired && s.ready && !s.start_stale && s.pending_revision.is_none()
        && s.data.as_ref().is_some_and(|w|
        w.project_notes_v1 && valid_project_id(&w.project_id))
}

pub(crate) fn section() -> Html {
    html! {
        section.workspace-help #project-notes aria-labelledby="project-notes-title" {
            h3 #project-notes-title { "Owner-saved project notes" }
            p { "Statements you save for this local project, not verified facts or agent instructions. They are never sent to agents automatically." }
            p { "Notes remain in the live list until withdrawn. Withdrawal does not erase backups or copies." }
            p { button type="button" #project-notes-list disabled { "List / refresh notes" } }
            p #project-notes-status role="status" { "Choose List notes to see the saved statements." }
            div #project-notes-results {}
            p { button type="button" #project-notes-view disabled { "View full note" } }
            div #project-notes-read hidden {
                label for="project-notes-body" { "Selected owner statement" }
                textarea #project-notes-body rows="6" readonly {}
                p { button type="button" #project-notes-review-copy disabled { "Review use in new chat draft…" } }
                p { button type="button" #project-notes-review-withdraw disabled { "Review withdrawal" } }
            }
            label for="project-notes-draft" { "New owner statement" }
            p #project-notes-draft-hint { "Up to 4096 UTF-8 bytes. Unsaved text stays only in this open panel; closing or a workspace replacement discards it. Nothing is saved until you confirm." }
            textarea #project-notes-draft rows="4" maxlength=(MAX_BODY_BYTES)
                aria-describedby="project-notes-draft-hint project-notes-count" disabled {}
            p #project-notes-count { "0 / 4096 UTF-8 bytes" }
            p { button type="button" #project-notes-review-save disabled { "Review save" } }
            div #project-notes-confirm role="group" aria-label="Confirm note action" hidden {
                p #project-notes-confirm-message {}
                button type="button" #project-notes-confirm-cancel { "Cancel review" }
                " " button type="button" #project-notes-confirm-action disabled { "Confirm" }
            }
            div #project-notes-discard role="group" aria-label="Unsaved note" hidden {
                p { "Discard the unsaved note or review? This will not save or withdraw anything." }
                button type="button" #project-notes-keep { "Keep editing" }
                " " button type="button" #project-notes-discard-action { "Discard unsaved note and review" }
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Context {
    pub(crate) project: String,
    pub(crate) revision: u64,
}

pub(crate) struct Listing {
    ticket: String,
    revision: i64,
    notes: Vec<Summary>,
}

fn ordinal(id: &str) -> Option<i64> {
    if !valid_note_id(id) { return None; }
    i64::from_str_radix(id.strip_prefix("pn-v1-")?.split_once('-')?.0,16).ok()
}

fn summary_valid(s: &Summary) -> bool {
    if !(1..=MAX_BODY_BYTES).contains(&s.body_bytes)
        || s.preview.is_empty() || s.preview.len() > MAX_PREVIEW_BYTES
        || s.preview.contains('\n') || s.preview.len() > s.body_bytes
    { return false; }
    // The first nonblank line may be clipped in a leading whitespace run.
    // An added sentinel tests the same permitted-character domain without
    // incorrectly requiring a truncated preview itself to be nonblank.
    if s.preview_truncated {
        s.preview.len() < s.body_bytes && valid_body(&format!("{}x",s.preview))
    } else {
        s.preview.len() == s.body_bytes && valid_body(&s.preview)
    }
}

fn listing(ticket: String, revision: &str, notes: Vec<Summary>) -> Option<Listing> {
    let revision = parse_note_revision(revision)?;
    if !valid_ticket(&ticket) || notes.len() > MAX_LIVE || notes.len() as i64 > revision {
        return None;
    }
    let mut last = 0i64;
    for s in &notes {
        let n=ordinal(&s.id)?;
        if n <= last || n > revision || !summary_valid(s) { return None; }
        last=n;
    }
    Some(Listing { ticket,revision,notes })
}

fn body_matches(body: &str, summary: &Summary) -> bool {
    if !valid_body(body) || body.len() != summary.body_bytes { return false; }
    let Some(line)=body.split('\n').find(|line| !line.trim().is_empty()) else { return false; };
    let mut end=line.len().min(MAX_PREVIEW_BYTES);
    while !line.is_char_boundary(end) { end-=1; }
    let sample=&line[..end];
    sample==summary.preview.as_str() && (sample!=body)==summary.preview_truncated
}

pub(crate) fn rows(list: &Listing, selected: Option<usize>) -> Html {
    html! {
        p { strong { "Notes revision " (list.revision) } " · " (list.notes.len()) " of " (MAX_LIVE) " saved" }
        @if list.notes.len() == MAX_LIVE {
            p { "This list shows all note slots occupied. Saving another note requires a confirmed withdrawal and then List / refresh notes." }
        }
        @if list.notes.is_empty() {
            p { "No owner-saved notes yet." }
        } @else {
            ul {
                @for (slot,note) in list.notes.iter().enumerate() {
                    li {
                        button type="button" data-note-slot=(slot) aria-pressed=(selected==Some(slot)) {
                            "Select note " (slot+1)
                        }
                        p { bdi { (note.preview) } @if note.preview_truncated { "…" } }
                        small { (note.body_bytes) " UTF-8 bytes" @if note.preview_truncated { " · Preview only" } }
                    }
                }
            }
        }
    }
}

pub(crate) fn parse_reply(body: &str) -> Option<Reply> {
    if body.len() > MAX_RESPONSE_BYTES
        || body.as_bytes().iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{')
    { return None; }
    // Deserialize the closed tagged object directly. Going through Value
    // first would silently collapse duplicate fields.
    serde_json::from_str(body).ok()
}

pub(crate) enum Review {
    Save { ticket: String, revision: i64, body: String },
    Withdraw { ticket: String, revision: i64, note_id: String, body: String },
    Copy { context: Context, read_sequence: u64, ticket: String, revision: i64, note_id: String, body: String },
}
impl Review {
    pub(crate) fn saving(&self) -> bool { matches!(self,Self::Save{..}) }
    pub(crate) fn copying(&self) -> bool { matches!(self,Self::Copy{..}) }
    pub(crate) fn body(&self) -> &str {
        match self { Self::Save{body,..} | Self::Withdraw{body,..} | Self::Copy{body,..} => body }
    }
}

enum Witness {
    List,
    Read { revision: i64, summary: Summary },
    CopyRead { revision: i64, summary: Summary, body: String },
    Save { revision: i64, old_ids: Vec<String> },
    Withdraw { revision: i64 },
}
pub(crate) struct Attempt {
    pub(crate) sequence: u64,
    query: Query,
    witness: Witness,
}
impl Attempt {
    pub(crate) fn wire(&self) -> Option<String> {
        if !self.query.valid() { return None; }
        let body=serde_json::to_string(&self.query).ok()?;
        (body.len()<=MAX_REQUEST_BYTES).then_some(body)
    }
    pub(crate) fn save_body(&self) -> Option<&str> {
        if let Query::Save {body,..}=&self.query {Some(body)} else {None}
    }
    pub(crate) fn mutation(&self) -> bool {
        matches!(&self.query,Query::Save{..}|Query::Withdraw{..})
    }
    pub(crate) fn copying(&self) -> bool { matches!(&self.witness,Witness::CopyRead{..}) }
    fn context(&self) -> Option<Context> {
        Some(Context{project:self.query.project_id().to_owned(),
            revision:parse_workspace_revision(self.query.expected_revision())?})
    }
    fn same_context(&self, project: &str, revision: &str) -> bool {
        project==self.query.project_id()
            && revision==self.query.expected_revision()
            && parse_workspace_revision(revision).is_some()
    }
    fn checked(&self, reply: Reply) -> Option<Accepted> {
        match (&self.query,&self.witness,reply) {
            (Query::List{..},Witness::List,Reply::List{project_id,revision,note_revision,ticket,notes})
                if self.same_context(&project_id,&revision) =>
                listing(ticket,&note_revision,notes).map(Accepted::Listed),
            (Query::Read{ticket,note_id,..},Witness::Read{revision:old,summary},
             Reply::Read{project_id,revision,note_revision,ticket:echo,note_id:id,body,provenance})
                if self.same_context(&project_id,&revision)
                    && echo==*ticket && id==*note_id && parse_note_revision(&note_revision)==Some(*old)
                    && provenance==Provenance::OwnerStatement && body_matches(&body,summary) =>
                Some(Accepted::Read {id,body}),
            (Query::Read{ticket,note_id,..},Witness::CopyRead{revision:old,summary,body:reviewed},
             Reply::Read{project_id,revision,note_revision,ticket:echo,note_id:id,body,provenance})
                if self.same_context(&project_id,&revision)
                    && echo==*ticket && id==*note_id && parse_note_revision(&note_revision)==Some(*old)
                    && provenance==Provenance::OwnerStatement && body_matches(&body,summary)
                    && body==*reviewed =>
                Some(Accepted::CopyRead {id,body}),
            (Query::Save{ticket,..},Witness::Save{revision:old,old_ids},
             Reply::Save{project_id,revision,note_revision,ticket:echo,note_id})
                if self.same_context(&project_id,&revision) && echo==*ticket
                    && old.checked_add(1).is_some_and(|n| parse_note_revision(&note_revision)==Some(n) && ordinal(&note_id)==Some(n))
                    && !old_ids.contains(&note_id) => Some(Accepted::Saved),
            (Query::Withdraw{ticket,note_id,..},Witness::Withdraw{revision:old},
             Reply::Withdraw{project_id,revision,note_revision,ticket:echo,note_id:id})
                if self.same_context(&project_id,&revision) && echo==*ticket && id==*note_id
                    && old.checked_add(1).is_some_and(|n| parse_note_revision(&note_revision)==Some(n)) =>
                Some(Accepted::Withdrawn),
            _=>None,
        }
    }
}

enum Accepted { Listed(Listing), Read {id:String,body:String}, CopyRead{id:String,body:String}, Saved, Withdrawn }
pub(crate) enum Outcome { Listed, Read(String), CopyRead(String), Saved, Withdrawn }

// One bounded exact body witness belongs only to the current visible Read.
// It is not a hidden cache: selection, List, new Read, mutation admission,
// rejection, retirement and detached/denied view cleanup all drop it.
struct Shown { id:String, body:String, context:Context, sequence:u64 }

#[derive(Default)]
pub(crate) struct Model {
    retired: bool,
    next: u64,
    pending: Option<u64>,
    listing: Option<Listing>,
    selected: Option<usize>,
    shown: Option<Shown>,
}
impl Model {
    pub(crate) fn pending(&self) -> bool { self.pending.is_some() }
    pub(crate) fn retired(&self) -> bool { self.retired }
    pub(crate) fn listing(&self) -> Option<&Listing> { self.listing.as_ref() }
    pub(crate) fn selected(&self) -> Option<usize> { self.selected }
    fn active(&self) -> bool { !self.retired && self.pending.is_none() }
    fn chosen(&self) -> Option<&Summary> {
        self.listing.as_ref()?.notes.get(self.selected?)
    }
    pub(crate) fn can_view(&self) -> bool { self.active() && self.chosen().is_some() }
    pub(crate) fn can_save(&self) -> bool {
        self.active() && self.listing.as_ref().is_some_and(|l|
            l.notes.len()<MAX_LIVE && l.revision.checked_add(1).is_some())
    }
    pub(crate) fn can_withdraw(&self) -> bool {
        self.active() && self.listing.as_ref().is_some_and(|l| l.revision.checked_add(1).is_some())
            && self.chosen().is_some_and(|n| self.shown.as_ref().is_some_and(|shown|shown.id==n.id))
    }
    pub(crate) fn can_copy(&self,body:&str) -> bool {
        self.active() && self.chosen().is_some_and(|n| body_matches(body,n)
            && self.shown.as_ref().is_some_and(|shown|shown.id==n.id && shown.body==body))
    }
    pub(crate) fn select(&mut self, slot: usize) -> Option<bool> {
        if !self.active() || self.listing.as_ref()?.notes.get(slot).is_none() { return None; }
        let changed=self.selected!=Some(slot);
        self.selected=Some(slot);
        if changed { self.shown=None; }
        Some(changed)
    }
    fn clear_listing(&mut self) { self.listing=None;self.selected=None;self.shown=None; }
    pub(crate) fn retire(&mut self) {
        self.clear_listing(); self.pending=None; self.retired=true;
    }
    fn begin(&mut self, query: Query, witness: Witness, clear: bool) -> Option<Attempt> {
        if !self.active() || !query.valid() { return None; }
        let sequence=self.next.checked_add(1)?;
        self.next=sequence; self.pending=Some(sequence);
        if clear { self.clear_listing(); } else { self.shown=None; }
        Some(Attempt{sequence,query,witness})
    }
    pub(crate) fn list(&mut self,c:&Context) -> Option<Attempt> {
        self.begin(Query::List {project_id:c.project.clone(),expected_revision:c.revision.to_string()},Witness::List,true)
    }
    pub(crate) fn read(&mut self,c:&Context) -> Option<Attempt> {
        if !self.can_view() { return None; }
        let l=self.listing.as_ref()?;
        let summary=self.chosen()?.clone();
        let q=Query::Read {project_id:c.project.clone(),expected_revision:c.revision.to_string(),
            ticket:l.ticket.clone(),note_id:summary.id.clone()};
        let witness=Witness::Read{revision:l.revision,summary};
        self.begin(q,witness,false)
    }
    pub(crate) fn review_save(&self,body:String) -> Option<Review> {
        if !self.can_save() || !valid_body(&body) { return None; }
        let l=self.listing.as_ref()?;
        Some(Review::Save{ticket:l.ticket.clone(),revision:l.revision,body})
    }
    pub(crate) fn review_withdraw(&self,body:String) -> Option<Review> {
        if !self.can_withdraw() || !body_matches(&body,self.chosen()?)
            || !self.shown.as_ref().is_some_and(|shown|shown.body==body)
        { return None; }
        let l=self.listing.as_ref()?;
        Some(Review::Withdraw{ticket:l.ticket.clone(),revision:l.revision,note_id:self.chosen()?.id.clone(),body})
    }
    // Explicit local preview of an already accepted, fully shown statement.
    // Confirmation still requires a second exact current read; the cached
    // body, listing ticket, or same-looking preview alone cannot be copied.
    pub(crate) fn review_copy(&self,c:&Context,body:String) -> Option<Review> {
        if !self.can_copy(&body){return None;}
        let shown=self.shown.as_ref().filter(|shown|shown.context==*c)?;
        let l=self.listing.as_ref()?;
        Some(Review::Copy{context:c.clone(),read_sequence:shown.sequence,
            ticket:l.ticket.clone(),revision:l.revision,note_id:shown.id.clone(),body})
    }
    pub(crate) fn confirm(&mut self,c:&Context,review:Review,current_body:&str) -> Option<Attempt> {
        if !self.active() || review.body()!=current_body { return None; }
        let copying=review.copying();
        let l=self.listing.as_ref()?;
        let (q,witness)=match review {
            Review::Save{ticket,revision,body} if self.can_save() && ticket==l.ticket && revision==l.revision =>
                (Query::Save{project_id:c.project.clone(),expected_revision:c.revision.to_string(),ticket,body},
                 Witness::Save{revision,old_ids:l.notes.iter().map(|n| n.id.clone()).collect()}),
            Review::Withdraw{ticket,revision,note_id,body} if self.can_withdraw() && ticket==l.ticket
                && revision==l.revision && self.chosen().is_some_and(|n| n.id==note_id)
                && self.shown.as_ref().is_some_and(|shown|shown.id==note_id
                    && shown.body==body && shown.body.as_str()==current_body) =>
                (Query::Withdraw{project_id:c.project.clone(),expected_revision:c.revision.to_string(),ticket,note_id},
                 Witness::Withdraw{revision}),
            Review::Copy{context,read_sequence,ticket,revision,note_id,body}
                if context==*c && ticket==l.ticket && revision==l.revision
                    && self.can_copy(&body)
                    && self.chosen().is_some_and(|n|n.id==note_id)
                    && self.shown.as_ref().is_some_and(|shown|shown.context==*c
                        && shown.sequence==read_sequence && shown.id==note_id && shown.body==body) =>
                (Query::Read{project_id:c.project.clone(),expected_revision:c.revision.to_string(),
                    ticket,note_id},Witness::CopyRead{revision,summary:self.chosen()?.clone(),body}),
            _=>return None,
        };
        // Mutations consume the listing locally before dispatch. Copy is
        // a new read, never a mutation, and retains only the listing.
        self.begin(q,witness,!copying)
    }
    // A completed exact CopyRead is only material for the still-current
    // empty destination. A refused adoption clears that projection, not
    // unrelated input (or a newer accepted List/Read).
    pub(crate) fn clear_copy_read(&mut self,sequence:u64)->bool {
        if !self.active() || !self.shown.as_ref().is_some_and(|s|s.sequence==sequence){return false;}
        self.clear_listing();true
    }
    pub(crate) fn owns(&self,sequence:u64) -> bool {
        !self.retired && self.pending==Some(sequence)
    }
    pub(crate) fn fail(&mut self,sequence:u64) -> bool {
        if !self.owns(sequence) { return false; }
        self.pending=None; self.clear_listing(); true
    }
    pub(crate) fn accept(&mut self,attempt:&Attempt,reply:Reply) -> Option<Outcome> {
        if !self.owns(attempt.sequence) { return None; }
        self.pending=None;
        let Some(accepted)=attempt.checked(reply) else {self.clear_listing();return None;};
        match accepted {
            Accepted::Listed(l)=>{self.listing=Some(l);Some(Outcome::Listed)}
            Accepted::Read{id,body}=>{
                if !self.chosen().is_some_and(|n| n.id==id) {self.clear_listing();return None;}
                let context=attempt.context()?;
                self.shown=Some(Shown{id,body:body.clone(),context,sequence:attempt.sequence});
                Some(Outcome::Read(body))
            }
            Accepted::CopyRead{id,body}=>{
                if !self.chosen().is_some_and(|n| n.id==id) {self.clear_listing();return None;}
                let context=attempt.context()?;
                self.shown=Some(Shown{id,body:body.clone(),context,sequence:attempt.sequence});
                Some(Outcome::CopyRead(body))
            }
            Accepted::Saved=>Some(Outcome::Saved),
            Accepted::Withdrawn=>Some(Outcome::Withdrawn),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context()->Context{Context{project:format!("sha256:{}","a".repeat(64)),revision:u64::MAX}}
    fn ticket(c:char)->String{c.to_string().repeat(64)}
    fn id(n:i64)->String{format!("pn-v1-{n:016x}-{}","b".repeat(64))}
    fn summary(n:i64,body:&str)->Summary{Summary{id:id(n),preview:body.into(),body_bytes:body.len(),preview_truncated:false}}
    fn list_reply(c:&Context,t:char,r:i64,notes:Vec<Summary>)->Reply{
        Reply::List{project_id:c.project.clone(),revision:c.revision.to_string(),note_revision:r.to_string(),ticket:ticket(t),notes}
    }
    fn accepted(c:&Context)->Model{
        let mut m=Model::default();let a=m.list(c).unwrap();
        assert!(matches!(m.accept(&a,list_reply(c,'c',1,vec![summary(1,"Owner <&>")])),Some(Outcome::Listed)));m
    }

    #[test]
    fn notes_menu_requires_the_real_private_capability_and_has_no_automatic_action() {
        let c=context();
        let mut s=Session::default();
        s.receive(Workspace{project_id:c.project.clone(),project_notes_v1:true,..Default::default()});
        assert!(!available(&s));
        assert!(!super::super::dialog(&s).unwrap().into_string().contains("id=\"project-notes\""));
        s.desktop=true;
        let mut old_wire=serde_json::to_value(s.data.as_ref().unwrap()).unwrap();
        old_wire.as_object_mut().unwrap().remove("projectNotesV1");
        let old:Workspace=serde_json::from_value(old_wire).unwrap();
        assert!(!old.project_notes_v1);
        s.data=Some(old);
        assert!(!available(&s));
        assert!(!super::super::dialog(&s).unwrap().into_string().contains("id=\"project-notes\""));
        s.data.as_mut().unwrap().project_notes_v1=true;
        assert!(available(&s));
        let html=section().into_string();
        assert!(html.contains("Owner-saved project notes") && html.contains("never sent to agents automatically"));
        assert!(html.contains("id=\"project-notes-draft\"") && html.contains("Nothing is saved until you confirm"));
        assert!(!html.contains("data-action") && !html.contains("<form") && !html.contains("autofocus"));
        let m=accepted(&c);
        let html=rows(m.listing().unwrap(),None).into_string();
        assert!(html.contains("Owner &lt;&amp;&gt;") && html.contains("data-note-slot=\"0\""));
        assert!(!html.contains(&ticket('c')) && !html.contains(&id(1)));
        s.deny_access("refresh",403);assert!(!available(&s));
    }

    #[test]
    fn notes_reply_checks_raw_object_exact_scope_bounded_rows_and_summary_consistency() {
        let c=context();let good=list_reply(&c,'c',1,vec![summary(1,"Owner <&>")]);
        let encoded=serde_json::to_string(&good).unwrap();
        assert!(parse_reply(&encoded).is_some());
        assert!(parse_reply(&format!("{{\"operation\":\"read\",{}", &encoded[1..])).is_none());
        assert!(parse_reply("[]").is_none());
        assert!(parse_reply(&format!("{}{}"," ".repeat(MAX_RESPONSE_BYTES),encoded)).is_none());
        let mut m=Model::default();
        for reply in [
            list_reply(&Context{project:format!("sha256:{}","d".repeat(64)),revision:c.revision},'c',1,vec![summary(1,"x")]),
            list_reply(&Context{project:c.project.clone(),revision:0},'c',1,vec![summary(1,"x")]),
            list_reply(&c,'C',1,vec![summary(1,"x")]),
            list_reply(&c,'c',2,vec![summary(1,"x"),summary(1,"y")]),
            list_reply(&c,'c',1,vec![summary(2,"x")]),
            list_reply(&c,'c',129,(1..=129).map(|n|summary(n,"x")).collect()),
            list_reply(&c,'c',1,vec![summary(1,&"x".repeat(MAX_PREVIEW_BYTES+1))])
        ] {
            let a=m.list(&c).unwrap();
            assert!(m.accept(&a,reply).is_none() && m.listing().is_none());
        }
        let mut partial=summary(1,"x");partial.body_bytes=2;
        let a=m.list(&c).unwrap();assert!(m.accept(&a,list_reply(&c,'c',1,vec![partial])).is_none());
        let raw=format!("{}x"," ".repeat(MAX_PREVIEW_BYTES));
        let clipped=Summary{id:id(1),preview:" ".repeat(MAX_PREVIEW_BYTES),body_bytes:raw.len(),preview_truncated:true};
        assert!(summary_valid(&clipped) && body_matches(&raw,&clipped));
    }

    #[test]
    fn notes_capacity_notice_follows_only_accepted_live_list() {
        let c=context();
        let cap=MAX_LIVE as i64;
        let notice="This list shows all note slots occupied.";
        let draft="Next owner statement";
        let mut m=Model::default();
        let first=m.list(&c).unwrap();
        let notes=(1..cap).map(|n|summary(n,"Owner")).collect();
        assert!(matches!(m.accept(&first,list_reply(&c,'c',cap-1,notes)),Some(Outcome::Listed)));
        assert!(!rows(m.listing().unwrap(),None).into_string().contains(notice));
        let review=m.review_save(draft.into()).unwrap();
        let save=m.confirm(&c,review,draft).unwrap();
        assert!(matches!(m.accept(&save,Reply::Save{project_id:c.project.clone(),
            revision:c.revision.to_string(),note_revision:cap.to_string(),ticket:ticket('c'),
            note_id:id(cap)}),Some(Outcome::Saved)));
        assert!(m.listing().is_none() && !m.can_save());

        let refresh=m.list(&c).unwrap();
        let notes=(1..=cap).map(|n|summary(n,"Owner")).collect();
        assert!(matches!(m.accept(&refresh,list_reply(&c,'d',cap,notes)),Some(Outcome::Listed)));
        assert!(rows(m.listing().unwrap(),None).into_string().contains(notice));
        assert!(m.review_save(draft.into()).is_none());
        assert_eq!(m.select(0),Some(true));
        let read=m.read(&c).unwrap();
        assert!(matches!(m.accept(&read,Reply::Read{project_id:c.project.clone(),
            revision:c.revision.to_string(),note_revision:cap.to_string(),ticket:ticket('d'),
            note_id:id(1),body:"Owner".into(),provenance:Provenance::OwnerStatement}),Some(Outcome::Read(_))));
        let review=m.review_withdraw("Owner".into()).unwrap();
        let withdraw=m.confirm(&c,review,"Owner").unwrap();
        assert!(matches!(m.accept(&withdraw,Reply::Withdraw{project_id:c.project.clone(),
            revision:c.revision.to_string(),note_revision:(cap+1).to_string(),ticket:ticket('d'),
            note_id:id(1)}),Some(Outcome::Withdrawn)));
        assert!(m.listing().is_none() && !m.can_save());

        let refresh=m.list(&c).unwrap();
        let notes=(2..=cap).map(|n|summary(n,"Owner")).collect();
        assert!(matches!(m.accept(&refresh,list_reply(&c,'e',cap+1,notes)),Some(Outcome::Listed)));
        assert!(!rows(m.listing().unwrap(),None).into_string().contains(notice));
        assert!(m.review_save(draft.into()).is_some());
        let refresh=m.list(&c).unwrap();
        assert!(m.fail(refresh.sequence) && m.listing().is_none() && !m.can_save());
    }

    #[test]
    fn explicit_read_and_review_require_current_ticket_exact_note_and_body() {
        let c=context();let mut m=accepted(&c);
        assert!(m.read(&c).is_none());
        assert_eq!(m.select(0),Some(true));
        assert!(!m.can_withdraw());
        let a=m.read(&c).unwrap();
        let good=Reply::Read{project_id:c.project.clone(),revision:c.revision.to_string(),note_revision:"1".into(),ticket:ticket('c'),
            note_id:id(1),body:"Owner <&>".into(),provenance:Provenance::OwnerStatement};
        let mut bad=good.clone();
        if let Reply::Read{ticket,..}=&mut bad{*ticket="d".repeat(64);}
        assert!(m.accept(&a,bad).is_none());assert!(!m.can_view() && !m.can_withdraw());
        m=accepted(&c);m.select(0);let a=m.read(&c).unwrap();
        assert!(matches!(m.accept(&a,good),Some(Outcome::Read(body)) if body=="Owner <&>"));
        assert!(m.review_withdraw("wrong".into()).is_none());
        let review=m.review_withdraw("Owner <&>".into()).unwrap();
        let refresh=m.list(&c).unwrap();
        assert!(matches!(m.accept(&refresh,list_reply(&c,'e',1,vec![summary(1,"Owner <&>")])),Some(Outcome::Listed)));
        assert!(m.confirm(&c,review,"Owner <&>").is_none());
    }
    #[test]
    fn withdrawal_review_and_confirm_reject_changed_suffix_even_with_same_preview_and_size() {
        let c=context();
        let mut m=Model::default();let a=m.list(&c).unwrap();
        let original="Owner\nA";
        let changed="Owner\nB";
        let preview=Summary{id:id(1),preview:"Owner".into(),body_bytes:original.len(),preview_truncated:true};
        assert!(body_matches(original,&preview) && body_matches(changed,&preview));
        assert!(matches!(m.accept(&a,list_reply(&c,'c',1,vec![preview])),Some(Outcome::Listed)));
        m.select(0);let read=m.read(&c).unwrap();
        assert!(matches!(m.accept(&read,Reply::Read{project_id:c.project.clone(),revision:c.revision.to_string(),
            note_revision:"1".into(),ticket:ticket('c'),note_id:id(1),body:original.into(),
            provenance:Provenance::OwnerStatement}),Some(Outcome::Read(body)) if body==original));
        assert!(m.review_withdraw(changed.into()).is_none());
        let review=m.review_withdraw(original.into()).unwrap();
        assert!(m.confirm(&c,review,changed).is_none() && m.can_withdraw());
        // Even a forged local review with the altered full text cannot
        // substitute it for the still-present exact accepted Read witness.
        let review=Review::Withdraw{ticket:ticket('c'),revision:1,note_id:id(1),body:changed.into()};
        assert!(m.confirm(&c,review,changed).is_none() && m.can_withdraw());
        let review=m.review_withdraw(original.into()).unwrap();
        let attempt=m.confirm(&c,review,original).unwrap();
        assert!(attempt.mutation() && m.shown.is_none() && m.listing().is_none());
        assert!(m.fail(attempt.sequence));
        let list=m.list(&c).unwrap();
        assert!(m.shown.is_none());
        m.retire();
        assert!(m.shown.is_none() && m.accept(&list,list_reply(&c,'d',0,vec![])).is_none());
    }

    #[test]
    fn withdrawal_exact_read_confirmation_consumes_ticket_and_lost_outcome_never_retries() {
        let c=context();let mut m=accepted(&c);
        m.select(0);let read=m.read(&c).unwrap();
        assert!(matches!(m.accept(&read,Reply::Read{project_id:c.project.clone(),revision:c.revision.to_string(),
            note_revision:"1".into(),ticket:ticket('c'),note_id:id(1),body:"Owner <&>".into(),
            provenance:Provenance::OwnerStatement}),Some(Outcome::Read(_))));
        let review=m.review_withdraw("Owner <&>".into()).unwrap();
        let req=m.confirm(&c,review,"Owner <&>").unwrap();
        assert!(req.mutation() && req.save_body().is_none() && m.listing().is_none());
        assert!(m.review_withdraw("Owner <&>".into()).is_none());
        let wrong=Reply::Withdraw{project_id:c.project.clone(),revision:c.revision.to_string(),
            note_revision:"2".into(),ticket:ticket('c'),note_id:id(2)};
        assert!(m.accept(&req,wrong).is_none() && m.listing().is_none());
        let fresh=m.list(&c).unwrap();
        assert!(matches!(m.accept(&fresh,list_reply(&c,'d',1,vec![summary(1,"Owner <&>")])),Some(Outcome::Listed)));
        m.select(0);let read=m.read(&c).unwrap();
        assert!(matches!(m.accept(&read,Reply::Read{project_id:c.project.clone(),revision:c.revision.to_string(),
            note_revision:"1".into(),ticket:ticket('d'),note_id:id(1),body:"Owner <&>".into(),
            provenance:Provenance::OwnerStatement}),Some(Outcome::Read(_))));
        let review=m.review_withdraw("Owner <&>".into()).unwrap();
        let req=m.confirm(&c,review,"Owner <&>").unwrap();
        assert!(m.fail(req.sequence)); // Lost/aborted transport is not proof of no commit.
        let refresh=m.list(&c).unwrap();
        let late=Reply::Withdraw{project_id:c.project.clone(),revision:c.revision.to_string(),
            note_revision:"2".into(),ticket:ticket('d'),note_id:id(1)};
        assert!(m.accept(&req,late.clone()).is_none() && m.owns(refresh.sequence));
        assert!(matches!(m.accept(&refresh,list_reply(&c,'e',1,vec![summary(1,"Owner <&>")])),Some(Outcome::Listed)));
        m.select(0);let read=m.read(&c).unwrap();
        assert!(matches!(m.accept(&read,Reply::Read{project_id:c.project.clone(),revision:c.revision.to_string(),
            note_revision:"1".into(),ticket:ticket('e'),note_id:id(1),body:"Owner <&>".into(),
            provenance:Provenance::OwnerStatement}),Some(Outcome::Read(_))));
        let review=m.review_withdraw("Owner <&>".into()).unwrap();
        let req=m.confirm(&c,review,"Owner <&>").unwrap();
        let mut receipt=late;
        if let Reply::Withdraw{ticket,..}=&mut receipt{*ticket="e".repeat(64);}
        assert!(matches!(m.accept(&req,receipt),Some(Outcome::Withdrawn)));
        assert!(m.listing().is_none() && !m.can_withdraw() && !m.can_save());
    }

    #[test]
    fn notes_source_pins_trusted_local_events_and_native_guards_before_discard() {
        // Source wiring oracle only, not a browser or Windows execution.
        let rebind=include_str!("../../browser/rebind.rs");
        for (start,end,label) in [("fn prepare()","fn release()", "data-provider-change"),
            ("fn before_switch()","fn cancel_switch()","data-project-change")]{
            let block=&rebind[rebind.find(start).unwrap()..rebind.find(end).unwrap()];
            assert!(block.find("workspace::notes_rebind_blocked()").unwrap() < block.find("workspace::close()").unwrap());
            assert!(block.contains(label) && block.contains("\"blocked\""));
        }
        let dom=include_str!("../../browser/workspace/project_notes.rs");
        assert!(dom.contains("!event.is_trusted() || !current(") && dom.contains("event.stop_propagation()"));
        let response=&dom[dom.find("let response=send(ROUTE").unwrap()..];
        assert!(response.find("editor_dom::denied(expected.pairing,r.status())").unwrap()
            < response.find("!current(&dialog").unwrap());
        assert!(dom.contains("nodes.draft.set_value(\"\")") && dom.contains("nodes.hide_read()"));
        assert!(!dom.contains("local_storage(") && !dom.contains("session_storage("));
    }

    #[test]
    fn note_mutations_consume_ticket_exact_receipt_required_and_late_response_cannot_reopen() {
        let c=context();let mut m=accepted(&c);
        let raw=format!("{}x","ệ".repeat(1365));
        assert_eq!(raw.len(),MAX_BODY_BYTES);
        assert!(m.review_save(format!("{raw}x")).is_none());
        let review=m.review_save(raw.clone()).unwrap();
        assert!(m.confirm(&c,review,"changed").is_none() && m.can_save());
        let review=m.review_save(raw.clone()).unwrap();
        let a=m.confirm(&c,review,&raw).unwrap();
        assert!(a.mutation() && a.save_body()==Some(raw.as_str()));
        assert!(!m.can_save() && m.list(&c).is_none() && m.listing().is_none());
        let mut bad=Reply::Save{project_id:c.project.clone(),revision:c.revision.to_string(),note_revision:"2".into(),ticket:ticket('c'),note_id:id(1)};
        assert!(m.accept(&a,bad.clone()).is_none() && !m.can_save());
        let refresh=m.list(&c).unwrap();
        if let Reply::Save{note_id,..}=&mut bad{*note_id=id(2);}
        assert!(m.accept(&a,bad).is_none() && m.owns(refresh.sequence));
        assert!(matches!(m.accept(&refresh,list_reply(&c,'e',2,vec![summary(1,"Owner <&>")])),Some(Outcome::Listed)));
        let review=m.review_save(raw.clone()).unwrap();let a=m.confirm(&c,review,&raw).unwrap();
        assert!(matches!(m.accept(&a,Reply::Save{project_id:c.project.clone(),revision:c.revision.to_string(),note_revision:"3".into(),ticket:ticket('e'),note_id:id(3)}),Some(Outcome::Saved)));
        assert!(m.listing().is_none() && !m.can_save());
        let read=m.list(&c).unwrap();assert!(m.fail(read.sequence));assert!(!m.can_save());
        let read=m.list(&c).unwrap();m.retire();
        assert!(m.accept(&read,list_reply(&c,'f',0,vec![])).is_none() && m.list(&c).is_none());
    }

    fn copy_fixture(c:&Context,raw:&str)->Model {
        let mut m=Model::default();
        let first=raw.split('\n').find(|l|!l.trim().is_empty()).unwrap();
        let preview=Summary{id:id(1),preview:first.into(),body_bytes:raw.len(),
            preview_truncated:first!=raw};
        let list=m.list(c).unwrap();
        assert!(matches!(m.accept(&list,list_reply(c,'c',1,vec![preview])),Some(Outcome::Listed)));
        m
    }
    fn copy_read(c:&Context,raw:&str)->Reply {
        Reply::Read{project_id:c.project.clone(),revision:c.revision.to_string(),
            note_revision:"1".into(),ticket:ticket('c'),note_id:id(1),body:raw.into(),
            provenance:Provenance::OwnerStatement}
    }
    fn show_copy_fixture(c:&Context,raw:&str)->Model {
        let mut m=copy_fixture(c,raw);
        m.select(0);
        let read=m.read(c).unwrap();
        assert!(matches!(m.accept(&read,copy_read(c,raw)),Some(Outcome::Read(body)) if body==raw));
        m
    }
    #[test]
    fn owner_note_copy_requires_full_read_and_confirmed_second_matching_read() {
        let c=context();let raw="Owner\n  Tiếng Việt 🦀\t\n";
        let mut m=copy_fixture(&c,raw);
        assert!(m.review_copy(&c,raw.into()).is_none());
        m.select(0);
        assert!(m.review_copy(&c,raw.into()).is_none());
        let read=m.read(&c).unwrap();
        assert!(matches!(m.accept(&read,copy_read(&c,raw)),Some(Outcome::Read(body)) if body==raw));
        assert!(m.review_copy(&c,"Owner".into()).is_none());
        let review=m.review_copy(&c,raw.into()).unwrap();
        let second=m.confirm(&c,review,raw).unwrap();
        assert!(second.copying() && !second.mutation() && !m.can_copy(raw));
        assert!(m.listing().is_some() && m.shown.is_none());
        let wire:serde_json::Value=serde_json::from_str(&second.wire().unwrap()).unwrap();
        assert_eq!(wire,serde_json::to_value(Query::Read{project_id:c.project.clone(),
            expected_revision:c.revision.to_string(),ticket:ticket('c'),note_id:id(1)}).unwrap());
        assert!(matches!(m.accept(&second,copy_read(&c,raw)),Some(Outcome::CopyRead(body)) if body==raw));
        assert!(m.accept(&second,copy_read(&c,raw)).is_none());
        assert!(!m.clear_copy_read(read.sequence)); // never clear another completed read
        assert!(m.clear_copy_read(second.sequence));
        assert!(m.listing().is_none() && !m.can_copy(raw));
    }
    #[test]
    fn owner_note_copy_rejects_stale_full_body_revision_ticket_id_and_context() {
        let c=context();let raw="Owner\nA";let altered="Owner\nB";
        let mut m=show_copy_fixture(&c,raw);
        assert!(m.review_copy(&c,altered.into()).is_none());
        let review=m.review_copy(&c,raw.into()).unwrap();
        assert!(m.confirm(&c,review,altered).is_none());
        let foreign=Context{project:"sha256:other".into(),revision:c.revision};
        assert!(m.review_copy(&foreign,raw.into()).is_none());
        let review=m.review_copy(&c,raw.into()).unwrap();
        assert!(m.confirm(&foreign,review,raw).is_none());
        for case in 0..5{
            let mut m=show_copy_fixture(&c,raw);
            let review=m.review_copy(&c,raw.into()).unwrap();
            let second=m.confirm(&c,review,raw).unwrap();
            let mut reply=copy_read(&c,raw);
            if let Reply::Read{body,note_revision,ticket,note_id,project_id,..}=&mut reply{
                match case{
                    0=>*body=altered.into(), // same first-line preview and byte count
                    1=>*note_revision="2".into(),
                    2=>*ticket="d".repeat(64),
                    3=>*note_id=id(2),
                    4=>*project_id=foreign.project.clone(),
                    _=>unreachable!(),
                }
            }
            assert!(m.accept(&second,reply).is_none() && !m.can_copy(raw),"case {case}");
        }
    }
    #[test]
    fn owner_note_copy_review_cannot_revive_after_selection_read_or_retirement() {
        let c=context();let raw="Owner\nA";
        let mut m=show_copy_fixture(&c,raw);
        let review=m.review_copy(&c,raw.into()).unwrap();
        let again=m.read(&c).unwrap();
        assert!(matches!(m.accept(&again,copy_read(&c,raw)),Some(Outcome::Read(_))));
        assert!(m.confirm(&c,review,raw).is_none()); // same note/body but a different accepted read
        let review=m.review_copy(&c,raw.into()).unwrap();
        let second=m.confirm(&c,review,raw).unwrap();
        m.retire();
        assert!(m.accept(&second,copy_read(&c,raw)).is_none());
        assert!(m.review_copy(&c,raw.into()).is_none());

        // A later, identical full Read in the same list cannot revive the
        // old review when selection went A -> B -> A.
        let mut m=Model::default();
        let list=m.list(&c).unwrap();
        let note=Summary{id:id(1),preview:"Owner".into(),body_bytes:raw.len(),preview_truncated:true};
        assert!(matches!(m.accept(&list,list_reply(&c,'c',2,vec![note,summary(2,"Other")])),Some(Outcome::Listed)));
        m.select(0);
        let mut reply=copy_read(&c,raw);
        if let Reply::Read{note_revision,..}=&mut reply{*note_revision="2".into();}
        let a=m.read(&c).unwrap();assert!(matches!(m.accept(&a,reply.clone()),Some(Outcome::Read(_))));
        let old=m.review_copy(&c,raw.into()).unwrap();
        m.select(1);m.select(0);
        let a=m.read(&c).unwrap();assert!(matches!(m.accept(&a,reply),Some(Outcome::Read(_))));
        assert!(m.confirm(&c,old,raw).is_none());
    }

    #[test]
    fn owner_note_copy_source_wiring_remains_local_trusted_and_never_dispatches_chat_send() {
        // Static source wiring only, not browser/runtime acceptance.
        let html=section().into_string();
        assert!(html.contains("id=\"project-notes-review-copy\"") && !html.contains("data-action"));
        let dom=include_str!("../../browser/workspace/project_notes.rs");
        assert!(dom.contains("!event.is_trusted() || !current("));
        let target=&dom[dom.find("fn copy_target(").unwrap()..dom.find("fn visible_note(").unwrap()];
        for fence in ["exact_unique(\"dialog[open]\"", "NAVIGATION.get()", "knowledge_pending(dialog)",
            "agent_enrollment::blocks_navigation(dialog)", "chatting::role_transport_busy()", "nodes.draft.value().is_empty()"] {
            assert!(target.contains(fence),"{fence}");
        }
        let choose=&dom[dom.find("Some(Outcome::CopyRead(body))").unwrap()..dom.find("Some(Outcome::Saved)").unwrap()];
        assert!(choose.find("copy_target(").unwrap() < choose.find("adopt_owner_note(").unwrap());
        assert!(choose.find("adopt_owner_note(").unwrap() < choose.find("chatting::action(\"chat.new\",None)").unwrap());
        assert!(choose.contains("agent_enrollment::guard_close(&dialog)") && !choose.contains("chatting::action(\"chat.send\""));
        let completion=&dom[dom.find("let result=match response.text()").unwrap()..dom.find("model.accept(&attempt,reply)").unwrap()];
        assert!(completion.contains("copy_target(&dialog,&nodes,&expected)") && completion.contains("failure(&dialog,&nodes,&state,&attempt,true)"));
        assert!(choose.contains("clear_copy_read(") && !choose.contains("nodes.body.set_value(&body)"));
        assert!(!dom.contains("local_storage(") && !dom.contains("session_storage("));
    }
}
