//! Explicit owner-authored saved statements for one checked active local
//! enrollment. Never a provider prompt, recall, recipient or permission.
use super::{Context,Session};
use maud::{html,Html};
use dreaming_ui_contract::{agent_enrollment::Identity,agent_memory::{
    self,Query,Reply,Summary,Provenance,MAX_BODY_BYTES,MAX_PREVIEW_BYTES,MAX_REQUEST_BYTES,MAX_RESPONSE_BYTES,
}};

pub(crate) fn available(s:&Session)->bool {
    super::available(s) && s.data.as_ref().is_some_and(|w|w.agent_memory_v1)
}
pub(crate) fn entry()->Html {
    html! {
        p { button type="button" #agent-memory-open disabled { "Manage saved statements" } }
        p #agent-memory-entry-status role="status" {}
    }
}
pub(crate) const UNSELECTED_READ_LABEL:&str="Selected owner statement";
pub(crate) fn panel()->Html {
    html! {
        section #agent-memory-panel aria-labelledby="agent-memory-title" {
            h3 #agent-memory-title { "Owner-saved agent statements" }
            p { "Statements explicitly saved for this checked enrollment lifetime. They are not verified facts, agent instructions or automatic memory recall. No provider or permission is enabled here." }
            p { button type="button" #agent-memory-back disabled { "Back to enrollment" } }
            p { button type="button" #agent-memory-list disabled { "List / refresh saved statements" } }
            p #agent-memory-status role="status" { "Choose List to read the current saved statements." }
            p #agent-memory-revision hidden {}
            p.meta { "Statement numbers are positions in this checked list, not permanent identifiers." }
            div #agent-memory-results {}
            p { button type="button" #agent-memory-view disabled { "View full statement" } }
            div #agent-memory-read hidden {
                label #agent-memory-read-label for="agent-memory-body" { (UNSELECTED_READ_LABEL) }
                textarea #agent-memory-body rows="5" readonly {}
                p { button type="button" #agent-memory-copy-draft disabled { "Copy into empty new statement draft" } }
                p.meta { "Copy makes an unsaved statement draft in this private panel. The original is unchanged. Review and confirm separately to save a new statement." }
                p { button type="button" #agent-memory-review-withdraw disabled { "Review withdrawal" } }
            }
            label for="agent-memory-draft" { "New owner statement" }
            p.meta { "Up to 4096 UTF-8 bytes. Nothing is saved until you confirm. Saving requires the checked eligible current conversation, not a previous turn identity." }
            textarea #agent-memory-draft rows="4" maxlength=(MAX_BODY_BYTES) disabled aria-describedby="agent-memory-count" {}
            p #agent-memory-count { "0 / 4096 UTF-8 bytes" }
            p { button type="button" #agent-memory-review-save disabled { "Review save" } }
            p.meta { "An enrollment with live saved statements must be retired together with those statements. Withdrawal removes the live record, not backups or copies." }
            p { button type="button" #agent-memory-prepare-revoke disabled { "Review withdrawal of all statements and enrollment" } }
            div #agent-memory-confirm role="group" aria-label="Confirm owner memory change" hidden {
                p #agent-memory-confirm-message {}
                button type="button" #agent-memory-confirm-cancel disabled { "Cancel review" }
                " " button type="button" #agent-memory-confirm-action disabled { "Confirm" }
            }
            div #agent-memory-discard role="group" aria-label="Unsaved statement" hidden {
                p { "Discard the unsaved statement? This does not save, withdraw or revoke anything." }
                button type="button" #agent-memory-keep disabled { "Keep editing" }
                " " button type="button" #agent-memory-discard-action disabled { "Discard unsaved statement" }
            }
        }
    }
}
pub(crate) fn rows(notes:&[Summary],selected:Option<usize>,locked:bool)->Html {
    html! {
        @if notes.is_empty() { p.meta { "No saved statements in this checked lifetime." } }
        @for (slot,n) in notes.iter().enumerate() {
            p {
                button type="button" data-memory-slot=(slot) aria-pressed=(selected==Some(slot)) disabled[locked] {
                    bdi dir="ltr" { "Statement " (slot + 1) " · " }
                    bdi { (n.preview) }
                    @if n.preview_truncated { " …" }
                    " · " (n.body_bytes) " bytes"
                }
            }
        }
    }
}

#[derive(Clone,PartialEq,Eq)]
pub(crate) struct Scope { pub(crate) context:Context,pub(crate) identity:Identity }
impl Scope {pub(crate) fn matches_context(&self,current:&Context)->bool{&self.context==current}}
#[derive(Clone,Copy,PartialEq,Eq)]
struct Meta { revision:i64,count:usize }
#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum Change { Save,Withdraw }
#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum Operation { List,Read,Save,Withdraw,Prepare,Revoke }
impl Operation {
    pub(crate) fn writes(self)->bool {matches!(self,Self::Save|Self::Withdraw|Self::Revoke)}
}
#[derive(Clone,PartialEq,Eq)]
pub(crate) struct Review { scope:Scope,meta:Meta,query:Query,shown:Option<String>,pub(crate) change:Change }
struct Listing { scope:Scope,meta:Meta,ticket:String,notes:Vec<Summary>,can_save:bool }
struct Shown { id:String,body:String }
struct Prepared { scope:Scope,meta:Meta,ticket:String }
struct Attempt { sequence:u64,scope:Scope,query:Query,prior:Option<Meta> }
pub(crate) enum Outcome { Listed,Viewed,Saved(String),Withdrawn,Prepared(usize),Revoked(usize) }
#[derive(Default)]
pub(crate) struct Model {
    sequence:u64,pending:Option<Attempt>,listing:Option<Listing>,selected:Option<usize>,shown:Option<Shown>,
    prepared:Option<Prepared>,retired:bool,ended:bool,
}

pub(crate) fn parse_reply(raw:&str)->Option<Reply> {
    if raw.len()>MAX_RESPONSE_BYTES || raw.bytes().find(|b|!b.is_ascii_whitespace())!=Some(b'{') {return None;}
    let value:Reply=serde_json::from_str(raw).ok()?;value.valid().then_some(value)
}
fn body_matches(body:&str,note:&Summary)->bool {
    if !agent_memory::valid_body(body) || body.len()!=note.body_bytes {return false;}
    let Some(line)=body.split('\n').find(|s|!s.trim().is_empty()) else {return false;};
    let mut end=line.len().min(MAX_PREVIEW_BYTES);while !line.is_char_boundary(end){end-=1;}
    let preview=&line[..end];preview==note.preview.as_str() && (preview!=body)==note.preview_truncated
}
fn meta(revision:&str,count:usize)->Option<Meta>{Some(Meta{revision:agent_memory::parse_memory_revision(revision)?,count})}
fn matched(scope:&Scope,p:&str,r:&str,id:&Identity,epoch:&str)->bool {
    p==scope.context.project && r==scope.context.revision.to_string() && id==&scope.identity
        && id.epoch()==agent_memory::parse_memory_revision(epoch)
}
fn mutation_meta(prior:Meta,next:Meta,add:bool)->bool {
    prior.revision.checked_add(1)==Some(next.revision)
        && (if add{prior.count.checked_add(1)}else{prior.count.checked_sub(1)})==Some(next.count)
}
impl Model {
    pub(crate) fn pending(&self)->bool {self.pending.is_some()}
    pub(crate) fn ended(&self)->bool {self.ended}
    pub(crate) fn retired(&self)->bool {self.retired}
    pub(crate) fn owns(&self,n:u64)->bool {!self.retired && self.pending.as_ref().is_some_and(|p|p.sequence==n)}
    pub(crate) fn clear(&mut self){self.pending=None;self.clear_listing();self.prepared=None;}
    fn clear_listing(&mut self){self.listing=None;self.selected=None;self.shown=None;}
    pub(crate) fn retire(&mut self){self.clear();self.retired=true;}
    pub(crate) fn selected(&self)->Option<usize>{self.selected}
    // For a browser-mounted row proof, the selected slot and exact current
    // listing count remain meaningful during Read only. Mutations consume
    // the listing before transport and must not depend on old row nodes.
    pub(crate) fn selected_row_slot(&self,c:&Scope)->Option<(usize,usize)>{
        let l=self.listing.as_ref().filter(|l|&l.scope==c&&!self.retired&&!self.ended)?;
        let slot=self.selected?;l.notes.get(slot)?;Some((slot,l.notes.len()))
    }
    pub(crate) fn listing(&self)->Option<(&[Summary],i64,usize,bool)>{let l=self.listing.as_ref()?;Some((&l.notes,l.meta.revision,l.meta.count,l.can_save))}
    pub(crate) fn shown(&self)->Option<&str>{self.shown.as_ref().map(|s|s.body.as_str())}
    // Presentation only: the checked slot is meaningful for just this accepted list.
    pub(crate) fn viewed_statement_label(&self,c:&Scope,slot:usize,count:usize)->Option<String>{
        let l=self.current_list(c)?;
        if count>agent_memory::MAX_LIVE||self.selected_row_slot(c)!=Some((slot,count)){return None;}
        let row=l.notes.get(slot)?;let shown=self.shown.as_ref()?;
        (shown.id==row.id).then(||format!("Owner statement {} in this checked list",slot+1))
    }
    pub(crate) fn prepared_count(&self)->Option<usize>{self.prepared.as_ref().map(|p|p.meta.count)}
    fn current_list(&self,c:&Scope)->Option<&Listing>{self.listing.as_ref().filter(|l|&l.scope==c && !self.pending() && !self.retired && !self.ended)}
    pub(crate) fn can_view(&self,c:&Scope)->bool{self.current_list(c).is_some_and(|l|self.selected.is_some_and(|i|i<l.notes.len()))}
    pub(crate) fn can_save(&self,c:&Scope)->bool{self.current_list(c).is_some_and(|l|l.can_save && c.context.selected.candidate.is_some())}
    pub(crate) fn can_prepare(&self,c:&Scope)->bool{self.current_list(c).is_some_and(|l|l.meta.count>0)}
    pub(crate) fn select(&mut self,c:&Scope,slot:usize)->bool{
        if !self.current_list(c).is_some_and(|l|slot<l.notes.len()){return false;}
        self.selected=Some(slot);self.shown=None;true
    }
    fn begin(&mut self,c:&Scope,query:Query,prior:Option<Meta>,clear:bool)->Option<u64>{
        if self.retired || self.ended || self.pending() || !query.valid(){return None;}
        let n=self.sequence.checked_add(1)?;self.sequence=n;
        if clear{self.clear_listing();self.prepared=None;}else{self.shown=None;}
        self.pending=Some(Attempt{sequence:n,scope:c.clone(),query,prior});Some(n)
    }
    pub(crate) fn list(&mut self,c:&Scope)->Option<u64>{if self.prepared.is_some(){return None;}self.begin(c,Query::List{
        project_id:c.context.project.clone(),expected_revision:c.context.revision.to_string(),enrollment:c.identity.clone(),
        selection:c.context.selected.candidate.clone()},None,true)}
    pub(crate) fn read(&mut self,c:&Scope)->Option<u64>{
        let l=self.current_list(c)?;let note_id=l.notes.get(self.selected?)?.id.clone();let prior=l.meta;
        let q=Query::Read{project_id:c.context.project.clone(),expected_revision:c.context.revision.to_string(),
            enrollment:c.identity.clone(),ticket:l.ticket.clone(),note_id};
        self.begin(c,q,Some(prior),false)
    }
    pub(crate) fn review_save(&self,c:&Scope,raw:&str)->Option<Review>{
        let l=self.current_list(c)?;if !l.can_save || !agent_memory::valid_body(raw){return None;}
        Some(Review{scope:c.clone(),meta:l.meta,change:Change::Save,shown:None,query:Query::Save{
            project_id:c.context.project.clone(),expected_revision:c.context.revision.to_string(),enrollment:c.identity.clone(),
            ticket:l.ticket.clone(),selection:c.context.selected.candidate.clone()?,body:raw.to_owned()}})
    }
    // Copy is only a last-checked, owner-local draft affordance. It creates
    // no query, ticket, review, or durable freshness assertion.
    pub(crate) fn copy_viewed_body(&self,c:&Scope,read_body:&str,draft:&str)->Option<&str>{
        if !draft.is_empty() || !self.can_save(c) || self.prepared.is_some(){return None;}
        let listing=self.current_list(c)?;let row=listing.notes.get(self.selected?)?;
        let shown=self.shown.as_ref()?;
        (shown.id==row.id && shown.body==read_body && body_matches(read_body,row)).then_some(shown.body.as_str())
    }
    pub(crate) fn review_withdraw(&self,c:&Scope,raw:&str)->Option<Review>{
        let l=self.current_list(c)?;let note=l.notes.get(self.selected?)?;let shown=self.shown.as_ref()?;
        if shown.id!=note.id || shown.body!=raw || !body_matches(raw,note){return None;}
        Some(Review{scope:c.clone(),meta:l.meta,change:Change::Withdraw,shown:Some(shown.body.clone()),query:Query::Withdraw{
            project_id:c.context.project.clone(),expected_revision:c.context.revision.to_string(),enrollment:c.identity.clone(),
            ticket:l.ticket.clone(),note_id:note.id.clone()}})
    }
    pub(crate) fn confirm(&mut self,c:&Scope,r:Review,raw:&str)->Option<u64>{
        let fresh=match r.change{Change::Save=>self.review_save(c,raw),Change::Withdraw=>self.review_withdraw(c,raw)};
        if fresh.as_ref()!=Some(&r){return None;}
        self.begin(c,r.query,Some(r.meta),true)
    }
    pub(crate) fn prepare(&mut self,c:&Scope)->Option<u64>{
        let l=self.current_list(c)?;if l.meta.count==0{return None;}let prior=l.meta;
        let q=Query::PrepareRevoke{project_id:c.context.project.clone(),expected_revision:c.context.revision.to_string(),
            enrollment:c.identity.clone(),ticket:l.ticket.clone()};self.begin(c,q,Some(prior),true)
    }
    pub(crate) fn cancel_prepared(&mut self){self.prepared=None;}
    pub(crate) fn revoke(&mut self,c:&Scope,count:usize)->Option<u64>{
        let p=self.prepared.as_ref().filter(|p|&p.scope==c && p.meta.count==count && count>0)?;let prior=p.meta;
        let q=Query::RevokeWithMemory{project_id:c.context.project.clone(),expected_revision:c.context.revision.to_string(),
            enrollment:c.identity.clone(),ticket:p.ticket.clone(),confirmed_live_count:count};self.begin(c,q,Some(prior),true)
    }
    pub(crate) fn wire(&self,c:&Scope,n:u64)->Option<String>{
        let p=self.pending.as_ref().filter(|p|self.owns(n)&&&p.scope==c)?;
        let value=serde_json::to_string(&p.query).ok()?;(value.len()<=MAX_REQUEST_BYTES).then_some(value)
    }
    pub(crate) fn fail(&mut self,n:u64)->bool{if !self.owns(n){return false;}self.clear();true}
    pub(crate) fn accept(&mut self,c:&Scope,n:u64,reply:Reply)->Option<Outcome>{
        if !self.owns(n){return None;}let attempt=self.pending.take()?;
        if &attempt.scope!=c || !reply.valid(){self.clear();return None;}
        let result=self.accept_exact(c,attempt,reply);
        if result.is_none(){self.clear();}result
    }
    fn accept_exact(&mut self,c:&Scope,attempt:Attempt,reply:Reply)->Option<Outcome>{
        let old=attempt.prior;
        match (attempt.query,reply){
            (Query::List{selection:prior,..},Reply::List{project_id,revision,enrollment,enrollment_epoch,memory_revision,live_count,
                selection,ticket,notes,can_save}) if matched(c,&project_id,&revision,&enrollment,&enrollment_epoch) && selection==prior=>{
                let stamp=meta(&memory_revision,live_count)?;
                self.listing=Some(Listing{scope:c.clone(),meta:stamp,ticket,notes,can_save});Some(Outcome::Listed)
            }
            (Query::Read{ticket:prior,note_id:expected,..},Reply::Read{project_id,revision,enrollment,enrollment_epoch,memory_revision,live_count,
                ticket,note_id,body,provenance:Provenance::OwnerStatement}) if matched(c,&project_id,&revision,&enrollment,&enrollment_epoch)
                && ticket==prior && note_id==expected && old==meta(&memory_revision,live_count)=>{
                let l=self.listing.as_ref()?;let row=l.notes.get(self.selected?)?;
                if &l.scope!=c || Some(l.meta)!=old || l.ticket!=ticket || row.id!=note_id || !body_matches(&body,row){return None;}
                self.shown=Some(Shown{id:note_id,body});Some(Outcome::Viewed)
            }
            (Query::Save{ticket:prior,selection:expected,body,..},Reply::Save{project_id,revision,enrollment,enrollment_epoch,memory_revision,
                live_count,ticket,note_id:_,selection}) if matched(c,&project_id,&revision,&enrollment,&enrollment_epoch)
                && ticket==prior && selection==expected && mutation_meta(old?,meta(&memory_revision,live_count)?,true)=>Some(Outcome::Saved(body)),
            (Query::Withdraw{ticket:prior,note_id:expected,..},Reply::Withdraw{project_id,revision,enrollment,enrollment_epoch,memory_revision,
                live_count,ticket,note_id}) if matched(c,&project_id,&revision,&enrollment,&enrollment_epoch)
                && ticket==prior && note_id==expected && mutation_meta(old?,meta(&memory_revision,live_count)?,false)=>Some(Outcome::Withdrawn),
            (Query::PrepareRevoke{ticket:prior,..},Reply::PrepareRevoke{project_id,revision,enrollment,enrollment_epoch,memory_revision,
                live_count,consumed_ticket,ticket}) if matched(c,&project_id,&revision,&enrollment,&enrollment_epoch)
                && consumed_ticket==prior && old==meta(&memory_revision,live_count) && live_count>0=>{
                self.prepared=Some(Prepared{scope:c.clone(),meta:old?,ticket});Some(Outcome::Prepared(live_count))
            }
            (Query::RevokeWithMemory{ticket:prior,confirmed_live_count,..},Reply::RevokeWithMemory{project_id,revision,enrollment,enrollment_epoch,
                memory_revision,live_count,ticket,withdrawn_count}) if project_id==c.context.project && revision==c.context.revision.to_string()
                && enrollment==c.identity && enrollment.epoch()?.checked_add(1)==agent_memory::parse_memory_revision(&enrollment_epoch)
                && memory_revision=="0" && live_count==0 && ticket==prior && old?.count==withdrawn_count && withdrawn_count==confirmed_live_count=>{
                self.ended=true;Some(Outcome::Revoked(withdrawn_count))
            }
            _=>None
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::view::workspace::agent_enrollment::{self,VisibleSelection};
    use dreaming_ui_contract::{Workspace,agent_enrollment::{Selection,Identity,Inspection,Relation,Reply as EnrollmentReply}};
    fn id(epoch:i64,ch:char)->Identity{Identity{agent_id:format!("ag-v1-{epoch:016x}-{}",ch.to_string().repeat(64)),lifetime_id:format!("al-v1-{epoch:016x}-{}",ch.to_string().repeat(64))}}
    fn tid(ch:char)->String{ch.to_string().repeat(64)}
    fn ticket(ch:char)->String{format!("amt-v1-m-{}",tid(ch))}
    fn revoke_ticket(ch:char)->String{format!("amt-v1-r-{}",tid(ch))}
    fn note(epoch:i64,n:i64,ch:char)->String{format!("am-v1-{epoch:016x}-{n:016x}-{}",tid(ch))}
    fn selected(ch:char)->Selection{Selection{thread_id:tid(ch),turn_id:tid('b'),archive_revision:4}}
    fn scope()->Scope{Scope{context:Context{project:format!("sha256:{}",tid('a')),revision:2,pairing:1,navigation:3,
        selected:VisibleSelection{chat_open:true,key:Some(tid('c')),row:Some((tid('b'),4,0)),candidate:Some(selected('c')),title:Some("Current only".into())}},identity:id(1,'d')}}
    fn summary(body:&str)->Summary{let line=body.split('\n').find(|v|!v.trim().is_empty()).unwrap();let mut end=line.len().min(MAX_PREVIEW_BYTES);while !line.is_char_boundary(end){end-=1;}
        Summary{id:note(1,1,'e'),preview:line[..end].to_owned(),body_bytes:body.len(),preview_truncated:&line[..end]!=body}}
    fn list(c:&Scope,rev:i64,notes:Vec<Summary>,can_save:bool)->Reply{Reply::List{project_id:c.context.project.clone(),revision:c.context.revision.to_string(),enrollment:c.identity.clone(),enrollment_epoch:"1".into(),memory_revision:rev.to_string(),live_count:notes.len(),selection:c.context.selected.candidate.clone(),ticket:ticket('f'),notes,can_save}}
    fn listed(c:&Scope,body:Option<&str>,can_save:bool)->Model{let mut m=Model::default();let n=m.list(c).unwrap();let (rev,notes)=body.map_or((0,vec![]),|s|(1,vec![summary(s)]));assert!(matches!(m.accept(c,n,list(c,rev,notes,can_save)),Some(Outcome::Listed)));m}
    fn read(c:&Scope,body:&str)->Reply{Reply::Read{project_id:c.context.project.clone(),revision:c.context.revision.to_string(),enrollment:c.identity.clone(),enrollment_epoch:"1".into(),memory_revision:"1".into(),live_count:1,ticket:ticket('f'),note_id:note(1,1,'e'),body:body.into(),provenance:Provenance::OwnerStatement}}
    fn viewed(c:&Scope,body:&str)->Model{let mut m=listed(c,Some(body),true);assert!(m.select(c,0));let n=m.read(c).unwrap();assert!(matches!(m.accept(c,n,read(c,body)),Some(Outcome::Viewed)));m}
    #[test]
    fn viewed_statement_label_is_exact_only_for_the_current_checked_slot(){
        let c=scope();let a="Same preview\nAlpha";let b="Same preview\nBravo";
        let first=summary(a);let mut second=summary(b);second.id=note(1,2,'f');
        assert_eq!(first.preview,second.preview);assert_eq!(first.body_bytes,second.body_bytes);
        let mut m=Model::default();let n=m.list(&c).unwrap();
        assert!(matches!(m.accept(&c,n,list(&c,2,vec![first,second],true)),Some(Outcome::Listed)));
        let readback=|body:&str,ordinal:i64,digest:char|{
            let mut r=read(&c,body);
            if let Reply::Read{memory_revision,live_count,note_id,..}=&mut r{
                *memory_revision="2".into();*live_count=2;*note_id=note(1,ordinal,digest);
            }
            r
        };
        for (slot,body,digest,label) in [(1,b,'f',"Owner statement 2 in this checked list"),(0,a,'e',"Owner statement 1 in this checked list")]{
            assert!(m.select(&c,slot));assert!(m.viewed_statement_label(&c,slot,2).is_none());
            let n=m.read(&c).unwrap();assert!(m.viewed_statement_label(&c,slot,2).is_none());
            assert!(matches!(m.accept(&c,n,readback(body,slot as i64+1,digest)),Some(Outcome::Viewed)));
            assert_eq!(m.shown(),Some(body));assert_eq!(m.viewed_statement_label(&c,slot,2).as_deref(),Some(label));
            assert!(m.viewed_statement_label(&c,1-slot,2).is_none());
            for count in [0,1,3,agent_memory::MAX_LIVE+1,usize::MAX]{assert!(m.viewed_statement_label(&c,slot,count).is_none());}
            let mut wrong=c.clone();wrong.context.navigation+=1;
            assert!(m.viewed_statement_label(&wrong,slot,2).is_none());
        }
        let n=m.list(&c).unwrap();assert!(m.viewed_statement_label(&c,0,2).is_none());
        assert!(m.fail(n));assert!(m.viewed_statement_label(&c,0,2).is_none());
        m.retire();assert!(m.viewed_statement_label(&c,0,2).is_none());
    }
    fn save(c:&Scope,rev:i64,count:usize)->Reply{Reply::Save{project_id:c.context.project.clone(),revision:c.context.revision.to_string(),enrollment:c.identity.clone(),enrollment_epoch:"1".into(),memory_revision:rev.to_string(),live_count:count,ticket:ticket('f'),note_id:note(1,rev,'e'),selection:c.context.selected.candidate.clone().unwrap()}}
    fn prepared(c:&Scope,t:String)->Reply{Reply::PrepareRevoke{project_id:c.context.project.clone(),revision:c.context.revision.to_string(),enrollment:c.identity.clone(),enrollment_epoch:"1".into(),memory_revision:"1".into(),live_count:1,consumed_ticket:t,ticket:revoke_ticket('a')}}
    fn retired(c:&Scope,withdrawn:usize)->Reply{Reply::RevokeWithMemory{project_id:c.context.project.clone(),revision:c.context.revision.to_string(),enrollment:c.identity.clone(),enrollment_epoch:"2".into(),memory_revision:"0".into(),live_count:0,ticket:revoke_ticket('a'),withdrawn_count:withdrawn}}

    #[test]
    fn owner_memory_marker_and_checked_active_identity_are_independent_of_enrollment_permission(){
        let c=scope();let mut s=Session::default();s.desktop=true;s.receive(Workspace{project_id:c.context.project.clone(),agent_enrollment_v1:true,..Default::default()});
        assert!(agent_enrollment::available(&s)&&!available(&s));
        let markup=agent_enrollment::panel().into_string();assert!(markup.contains("id=\"agent-memory-entry-slot\"")&&markup.contains("id=\"agent-memory-panel-slot\"")&&!markup.contains("id=\"agent-memory-open\"")&&!markup.contains("id=\"agent-memory-panel\""));
        s.data.as_mut().unwrap().agent_memory_v1=true;assert!(available(&s));s.desktop=false;assert!(!available(&s));s.desktop=true;s.start_stale=true;assert!(!available(&s));
        let mut m=agent_enrollment::Model::default();assert!(m.active_identity(&c.context).is_none());
        let n=m.inspect(&c.context).unwrap();let expected=c.identity.clone();
        let reply=EnrollmentReply::Inspect{project_id:c.context.project.clone(),revision:c.context.revision.to_string(),enrollment_epoch:"1".into(),selection:c.context.selected.candidate.clone(),inspection:Inspection::Enrolled{enrollment:expected.clone(),relation:Relation::OtherOrUnavailable,ticket:tid('f')}};
        assert!(m.accept(&c.context,n,reply).is_some());assert!(m.active_identity(&c.context)==Some(expected));
        let mut different=c.context.clone();different.navigation+=2;assert!(m.active_identity(&different).is_none());m.clear();assert!(m.active_identity(&c.context).is_none());
        let html=entry().into_string()+&panel().into_string();for absent in ["data-action","<form","autofocus","agentId","lifetimeId","data-ticket"]{assert!(!html.contains(absent));}
    }
    #[test]
    fn owner_memory_list_closed_shape_and_exact_scope_save_hint(){
        let c=scope();let good=list(&c,1,vec![summary("abc\nxyz")],true);let raw=serde_json::to_string(&good).unwrap();assert!(parse_reply(&raw).is_some());
        assert!(parse_reply("[]").is_none());assert!(parse_reply(&format!("{}{}"," ".repeat(MAX_RESPONSE_BYTES),raw)).is_none());
        assert!(parse_reply(&format!("{{\"operation\":\"list\",{}",&raw[1..])).is_none());
        let mut bad=serde_json::to_value(&good).unwrap();bad["notes"][0]=serde_json::json!([note(1,1,'e'),"abc",7,true]);assert!(parse_reply(&bad.to_string()).is_none());
        let mut m=Model::default();for wrong in [Scope{identity:id(1,'c'),..c.clone()},Scope{context:Context{revision:3,..c.context.clone()},..c.clone()},
            Scope{context:Context{selected:VisibleSelection{candidate:Some(selected('d')),..c.context.selected.clone()},..c.context.clone()},..c.clone()}]{
            let n=m.list(&c).unwrap();assert!(m.accept(&c,n,list(&wrong,0,vec![],true)).is_none());assert!(!m.can_save(&c));
        }
        let mut other=c.clone();other.context.selected.candidate=None;
        let mut m=listed(&other,Some("view only"),false);assert!(!m.can_save(&other)&&m.can_prepare(&other));assert!(m.select(&other,0)&&m.can_view(&other));
        assert!(m.review_save(&other,"no").is_none());
        let markup=rows(&[summary("<b>literal</b>\nprivate suffix")],Some(0),false).into_string();assert!(markup.contains("&lt;b&gt;literal&lt;/b&gt;")&&!markup.contains("private suffix")&&!markup.contains("am-v1-")&&markup.contains("data-memory-slot=\"0\""));
    }
    #[test]
    fn owner_memory_read_and_withdraw_require_exact_full_accepted_body_not_preview_size(){
        let c=scope();let mut m=viewed(&c,"Preview\nA");assert_eq!(m.shown(),Some("Preview\nA"));
        assert!(m.review_withdraw(&c,"Preview\nB").is_none());let review=m.review_withdraw(&c,"Preview\nA").unwrap();
        assert!(m.confirm(&c,review.clone(),"Preview\nB").is_none());let n=m.confirm(&c,review,"Preview\nA").unwrap();
        assert!(m.shown().is_none()&&m.listing().is_none());let q:Query=serde_json::from_str(&m.wire(&c,n).unwrap()).unwrap();
        assert!(matches!(q,Query::Withdraw{note_id,..} if note_id==note(1,1,'e')));
        let mut m=listed(&c,Some("Preview\nA"),true);assert!(m.select(&c,0));let n=m.read(&c).unwrap();
        // Same length alone is insufficient; a different preview rejects.
        assert!(m.accept(&c,n,read(&c,"Different")).is_none());assert!(m.shown().is_none()&&m.listing().is_none());
    }
    #[test]
    fn owner_memory_save_review_raw_utf8_scope_and_exact_receipt_no_automatic_retry(){
        let c=scope();let body="🧪".repeat(1024);let mut m=listed(&c,None,true);
        assert!(m.review_save(&c,&format!("{body}x")).is_none());assert!(m.review_save(&c,"x\u{202e}").is_none());
        let r=m.review_save(&c,&body).unwrap();assert!(m.confirm(&c,r.clone(),"other").is_none());let mut wrong=c.clone();wrong.context.pairing+=1;assert!(m.confirm(&wrong,r.clone(),&body).is_none());
        let n=m.confirm(&c,r,&body).unwrap();let q:Query=serde_json::from_str(&m.wire(&c,n).unwrap()).unwrap();assert!(matches!(q,Query::Save{body:actual,selection,..} if actual==body&&Some(&selection)==c.context.selected.candidate.as_ref()));
        assert!(matches!(m.accept(&c,n,save(&c,1,1)),Some(Outcome::Saved(v)) if v==body));assert!(m.listing().is_none()&&m.review_save(&c,&body).is_none());
        let mut m=listed(&c,None,true);let r=m.review_save(&c,"raw draft").unwrap();let n=m.confirm(&c,r,"raw draft").unwrap();assert!(m.accept(&c,n,save(&c,3,1)).is_none());assert!(m.wire(&c,n).is_none()&&!m.can_save(&c));
        let mut m=listed(&c,None,true);let r=m.review_save(&c,"raw draft").unwrap();let n=m.confirm(&c,r,"raw draft").unwrap();assert!(m.fail(n)&&m.wire(&c,n).is_none()&&!m.can_save(&c));
    }
    #[test]
    fn owner_memory_withdraw_exact_id_count_revision_and_consumed_ticket(){
        let c=scope();let body="accepted body";let mut m=viewed(&c,body);
        let r=m.review_withdraw(&c,body).unwrap();let n=m.confirm(&c,r,body).unwrap();
        let reply=Reply::Withdraw{project_id:c.context.project.clone(),revision:c.context.revision.to_string(),enrollment:c.identity.clone(),enrollment_epoch:"1".into(),memory_revision:"2".into(),live_count:0,ticket:ticket('f'),note_id:note(1,1,'d')};
        assert!(reply.valid());assert!(m.accept(&c,n,reply).is_none());assert!(m.shown().is_none()&&!m.can_view(&c));
        let mut m=viewed(&c,body);let r=m.review_withdraw(&c,body).unwrap();let n=m.confirm(&c,r,body).unwrap();
        let reply=Reply::Withdraw{project_id:c.context.project.clone(),revision:c.context.revision.to_string(),enrollment:c.identity.clone(),enrollment_epoch:"1".into(),memory_revision:"2".into(),live_count:0,ticket:ticket('f'),note_id:note(1,1,'e')};
        assert!(matches!(m.accept(&c,n,reply),Some(Outcome::Withdrawn)));assert!(m.listing().is_none());
    }
    #[test]
    fn owner_memory_prepare_requires_exact_positive_count_unchanged_stamp_and_distinct_purpose(){
        let c=scope();let mut empty=listed(&c,None,true);assert!(empty.prepare(&c).is_none());
        let mut m=listed(&c,Some("one"),false);let n=m.prepare(&c).unwrap();assert!(m.listing().is_none()&&m.prepared_count().is_none());
        assert!(m.accept(&c,n,prepared(&c,ticket('e'))).is_none());assert!(m.revoke(&c,1).is_none());
        let mut m=listed(&c,Some("one"),false);let n=m.prepare(&c).unwrap();assert!(matches!(m.accept(&c,n,prepared(&c,ticket('f'))),Some(Outcome::Prepared(1))));
        assert!(m.revoke(&c,2).is_none()&&m.list(&c).is_none());let mut stale=c.clone();stale.context.navigation+=2;assert!(m.revoke(&stale,1).is_none());
        let n=m.revoke(&c,1).unwrap();let q:Query=serde_json::from_str(&m.wire(&c,n).unwrap()).unwrap();assert!(matches!(q,Query::RevokeWithMemory{ticket,confirmed_live_count:1,..} if ticket==revoke_ticket('a')));
        assert!(m.accept(&c,n,retired(&c,2)).is_none());assert!(m.revoke(&c,1).is_none());
    }
    #[test]
    fn owner_memory_cancel_requires_explicit_list_and_exact_dual_retired_receipt(){
        let c=scope();let mut m=listed(&c,Some("one"),false);let n=m.prepare(&c).unwrap();assert!(matches!(m.accept(&c,n,prepared(&c,ticket('f'))),Some(Outcome::Prepared(1))));
        m.cancel_prepared();assert!(m.revoke(&c,1).is_none()&&!m.pending()&&m.listing().is_none());
        let n=m.list(&c).unwrap();assert!(matches!(m.accept(&c,n,list(&c,1,vec![summary("one")],false)),Some(Outcome::Listed)));
        let n=m.prepare(&c).unwrap();assert!(matches!(m.accept(&c,n,prepared(&c,ticket('f'))),Some(Outcome::Prepared(1))));let n=m.revoke(&c,1).unwrap();
        assert!(matches!(m.accept(&c,n,retired(&c,1)),Some(Outcome::Revoked(1))));assert!(m.ended()&&m.list(&c).is_none()&&m.revoke(&c,1).is_none());
    }
    #[test]
    fn owner_memory_stale_context_sequence_and_denial_retirement_do_not_adopt_old_body_or_ticket(){
        let c=scope();let mut m=Model::default();let old=m.list(&c).unwrap();m.clear();let next=m.list(&c).unwrap();assert_ne!(old,next);
        assert!(m.accept(&c,old,list(&c,0,vec![],true)).is_none()&&m.owns(next));
        let mut changed=c.clone();changed.context.navigation+=2;assert!(m.accept(&changed,next,list(&c,0,vec![],true)).is_none());assert!(m.listing().is_none());
        let mut m=viewed(&c,"private raw");m.retire();assert!(m.shown().is_none()&&m.listing().is_none()&&m.list(&c).is_none());
    }
    #[test]
    fn owner_memory_incremental_accepted_scope_only_retires_changed_witness(){
        let c=scope();let mut m=viewed(&c,"same accepted body");
        // Unrelated progress does not participate in this accepted scope; a
        // new observation of the identical typed Context retains the body,
        // list ticket, and independent raw draft. No timer/auto read here.
        let draft="  unsaved statement 🧪".to_owned();let equal=c.context.clone();
        assert!(c.matches_context(&equal)&&m.can_save(&c));assert_eq!(m.shown(),Some("same accepted body"));
        assert_eq!(draft,"  unsaved statement 🧪");
        let mut changed=c.context.clone();changed.selected.row.as_mut().unwrap().1+=1;
        assert!(!c.matches_context(&changed));m.retire();assert!(m.shown().is_none()&&m.listing().is_none());
        let root=include_str!("../../../browser.rs");let sync=&root[root.find("fn mission_approval_sync()").unwrap()..];
        assert!(sync.find("workspace::memory_scope_sync();").unwrap()<sync.find("MissionApprovalNavNodes::current()").unwrap());
        let chat=include_str!("../../../browser/chatting.rs");assert!(chat.contains("mission_approval_sync();\n        patch::retire_detached_result_browse();\n        mark(\"dreaming:chat-readback\");"));
        let parent=include_str!("../../../browser/workspace/agent_enrollment.rs");
        let accepted=&parent[parent.find("fn accepted_context()").unwrap()..parent.find("fn context()").unwrap()];
        assert!(!accepted.contains("role_transport_busy()")&&!accepted.contains("BUSY.get()")&&accepted.contains("visible_selection(s)")&&accepted.contains("PAIRING.get()"));
        let wrap=&parent[parent.find("pub(super) fn memory_scope_sync()").unwrap()..parent.find("pub(super) fn retire_dialog(").unwrap()];
        assert!(wrap.contains("m.active().then")&&wrap.contains("m.scope_sync(&dialog,&nodes,&state)")&&!wrap.contains("send("));
    }

    #[test]
    fn owner_memory_dom_wiring_is_local_guarded_and_never_automatically_replays(){
        let child=include_str!("../../../browser/workspace/agent_enrollment/memory.rs");
        let parent=include_str!("../../../browser/workspace/agent_enrollment.rs");
        let window=include_str!("../../../browser/workspace.rs");
        assert!(parent.contains("memory::Mount::bind(&dialog,&nodes)")&&parent.contains("if m.click(&dialog,&nodes,&state,&button){return;}")&&parent.contains("m.guard(dialog,&nodes,&state,switching)"));
        assert!(parent.contains("event.stop_immediate_propagation()")&&parent.contains("add_event_listener_with_callback_and_bool(\"click\"")&&parent.contains("m.retire()"));
        assert!(window.contains("project_notes::rebind_blocked() || agent_enrollment::rebind_blocked()")&&window.contains("agent_enrollment::blocks_navigation(&dialog)"));
        let enter=&child[child.find("fn enter(").unwrap()..child.find("fn back(").unwrap()];assert!(!enter.contains("send(")&&!enter.contains(".list(")&&enter.contains("p.model.clear()"));
        let async_part=&child[child.find("let response=send(ROUTE").unwrap()..];assert!(async_part.find("editor_dom::denied(pairing,r.status())").unwrap()<async_part.find("mount.current(").unwrap());
        assert!(child.contains("self.dom.draft.value()")&&child.contains("self.dom.body.value()")&&child.contains("if field.value()!=self.value{return;}")&&child.contains("self.draft.set_value(\"\")"));
        // Inspect the current confirmation path, not a historical local
        // variable name: exact owned Review and raw field, visible labels,
        // then one guarded confirmation and dispatch only of its Some result.
        let action=&child[child.find("fn action(").unwrap()..child.find("fn failed(").unwrap()];
        let confirm=&action[action.find("CONFIRM=>{").unwrap()..action.find("\n                _=>{}").unwrap()];
        let ordered=[
            "if withdrawing&&!self.guard_selected_row(dialog,scope){return;}",
            "let review=self.state.borrow_mut().review.take();",
            "let raw=if r.change==Change::Save{self.dom.draft.value()}else{self.dom.body.value()};",
            "let (message,label)=review_copy(r.change);",
            "let valid=self.dom.get(REVIEW_MESSAGE).and_then(|e|e.text_content()).as_deref()==Some(message)",
            "&&self.dom.get(CONFIRM).and_then(|e|e.text_content()).as_deref()==Some(label);",
            "let n=if valid{self.state.borrow_mut().model.confirm(scope,r,&raw)}else{None};(n,op)",
            "if let Some(n)=n{self.dispatch(dialog,parent,state,scope,n,op);}",
        ].map(|marker|confirm.find(marker).unwrap());
        assert!(ordered.windows(2).all(|pair|pair[0]<pair[1]));
        assert_eq!(confirm.matches(".model.confirm(scope,r,&raw)").count(),1);
        assert_eq!(child.matches("send(ROUTE").count(),1);
        assert!(!child.contains("local_storage(")&&!child.contains("session_storage(")&&!child.contains("data-ticket")&&!child.contains("/api/v1/chat/send"));
    }
    #[test]
    fn owner_memory_equal_previews_have_distinct_visible_row_names(){
        // These are current-list ordinals, not persistent identifiers.
        let first=summary("Same line\nAAAonly");let mut second=summary("Same line\nBBBonly");second.id=note(1,2,'f');
        assert_eq!(first.preview,second.preview);assert_eq!(first.body_bytes,second.body_bytes);
        let html=rows(&[first,second],None,false).into_string();
        assert!(html.contains("Statement 1 · ")&&html.contains("Statement 2 · "));
        assert_eq!(html.matches("<bdi>Same line</bdi>").count(),2);
        assert!(html.contains("data-memory-slot=\"0\"")&&html.contains("data-memory-slot=\"1\""));
        assert!(!html.contains("AAAonly")&&!html.contains("BBBonly")&&!html.contains("am-v1-")&&!html.contains("aria-label"));
    }

    #[test]
    fn owner_memory_row_registry_scrubs_owned_text_before_replacement_and_rejects_old_identity(){
        // Native source wiring only; the detached-node browser journey is
        // a separate real DOM acceptance case, not executed by this test.
        let child=include_str!("../../../browser/workspace/agent_enrollment/memory.rs");
        let scrub=&child[child.find("impl OwnedRow{").unwrap()..child.find("#[derive(Clone)]\nstruct Dom{").unwrap()];
        assert!(scrub.contains("Node::TEXT_NODE")&&scrub.contains("text_nodes.push")&&scrub.contains("for node in &self.text_nodes{node.set_node_value(Some(\"\"));}"));
        assert!(scrub.contains("self.preview.set_text_content(None)")&&scrub.contains("self.control.set_attribute(\"disabled\",\"\")")&&scrub.contains("self.control.remove_attribute(\"data-memory-slot\")"));
        let clear=&child[child.find("fn clear_rows(").unwrap()..child.find("fn clear_list(").unwrap()];
        assert!(clear.find("row.scrub()").unwrap()<clear.find("self.results.set_text_content(None)").unwrap());
        let install=&child[child.find("fn install_rows(").unwrap()..child.find("fn enabled(").unwrap()];
        assert!(install.find("self.clear_rows();").unwrap()<install.find("stage.set_inner_html").unwrap());
        assert!(install.find("OwnedRow::capture").unwrap()<install.find("self.results.append_child(&stage)").unwrap());
        let exact=&child[child.find("fn exact_slot(").unwrap()..child.find("struct CoveredInner").unwrap()];
        assert!(exact.contains("owned.get(i)?")&&exact.contains("row.control!=*el")&&exact.contains("row.current(&self.results)")&&exact.contains("n.is_same_node(Some(el))"));
        assert!(child.contains("fn clear_list(&self){self.clear_rows();")&&child.contains("fn scrub(&self){self.clear_list();")&&child.contains("else if let Some(slot)=self.dom.exact_slot(el)"));
    }

    #[test]
    fn owner_memory_selected_row_scope_survives_only_the_unconsumed_read_listing(){
        let c=scope();let mut m=listed(&c,Some("Owner\nstatement"),true);
        assert!(m.selected_row_slot(&c).is_none()&&m.can_save(&c)&&m.can_prepare(&c));
        assert!(m.select(&c,0));assert_eq!(m.selected_row_slot(&c),Some((0,1)));
        let mut foreign=c.clone();foreign.context.navigation+=1;assert!(m.selected_row_slot(&foreign).is_none());
        let n=m.read(&c).unwrap();assert!(m.pending()&&m.selected_row_slot(&c)==Some((0,1)));
        assert!(m.fail(n)&&m.selected_row_slot(&c).is_none()&&m.listing().is_none()&&m.shown().is_none());
        let mut m=viewed(&c,"Owner\nstatement");let r=m.review_withdraw(&c,"Owner\nstatement").unwrap();
        let n=m.confirm(&c,r,"Owner\nstatement").unwrap();
        assert!(m.selected_row_slot(&c).is_none()&&m.wire(&c,n).is_some()); // exact consume, not stale row
        let mut m=listed(&c,Some("Owner\nstatement"),true);let n=m.prepare(&c).unwrap();
        assert!(m.selected_row_slot(&c).is_none()&&m.wire(&c,n).is_some()); // no selected-row requirement for Prepare
        let mut m=listed(&c,None,true);let r=m.review_save(&c,"Owner only").unwrap();
        assert!(m.confirm(&c,r,"Owner only").is_some());
    }

    #[test]
    fn owner_memory_static_row_actions_and_pending_read_require_current_owned_selection_before_use(){
        // Native source-wiring oracle, not a real detached/moved DOM test.
        let child=include_str!("../../../browser/workspace/agent_enrollment/memory.rs");
        let witness=&child[child.find("fn selected_row(&self,slot:").unwrap()..child.find("struct CoveredInner").unwrap()];
        assert!(witness.contains("owned.len()!=count")&&witness.contains("row.current(&self.results)")&&witness.contains("n.is_same_node(Some(&row.control))")
            &&witness.contains("aria-pressed")&&witness.contains("row_visible(&control)")&&!witness.contains("has_attribute(\"disabled\")"));
        let action=&child[child.find("fn action(").unwrap()..child.find("fn failed(").unwrap()];
        assert!(action.find("if withdrawing&&!self.guard_selected_row(dialog,scope)").unwrap()<action.find("model.confirm(scope,r,&raw)").unwrap());
        assert!(action.find("if id==VIEW&&!self.guard_selected_row(dialog,scope)").unwrap()<action.find("c.model.read(scope)").unwrap());
        assert!(action.find("if id==WITHDRAW&&!self.guard_selected_row(dialog,scope)").unwrap()<action.find("c.model.review_withdraw(scope,&self.dom.body.value())").unwrap());
        let reject=&child[child.find("fn guard_selected_row(").unwrap()..child.find("fn action(").unwrap()];
        assert!(reject.contains("c.model.clear()")&&reject.contains("c.review=None")&&reject.contains("self.dom.clear_list()")&&reject.contains("c.restore(&self.dom.draft)")&&!reject.contains("self.dom.draft.set_value"));
        let send=&child[child.find("fn dispatch(").unwrap()..child.find("fn review_copy(").unwrap()];
        assert!(send.contains("if op==Operation::Read")&&send.contains("else{if !self.render_list()")&&send.matches("!mount.current_read_row(&scope,w)").count()==3);
        assert!(send.find("!mount.current_read_row(&scope,w)").unwrap()<send.find("model.wire(&scope,n)").unwrap());
        let reply=&send[send.find("let response=send(ROUTE").unwrap()..];
        assert!(reply.find("editor_dom::denied(pairing,r.status())").unwrap()<reply.find("!mount.current_read_row(&scope,w)").unwrap());
        assert!(reply.rfind("!mount.current_read_row(&scope,w)").unwrap()<reply.find("parse_reply").unwrap());
        assert!(reply.contains("read_row.as_ref().zip(mount.checked_row(&scope))")
            &&reply.contains("expected.slot!=current.slot||expected.count!=current.count")
            &&reply.contains("viewed_statement_label(&scope,current.slot,current.count)")
            &&reply.contains("matches!(&result,Some(Outcome::Viewed))||read_label.is_some()"));
        assert!(child.contains("self.text(READ_LABEL,view_memory::UNSELECTED_READ_LABEL)")
            &&reply.contains("mount.dom.text(READ_LABEL,label);"));
    }

    #[test]
    fn owner_memory_copy_viewed_is_exact_positive_and_only_into_an_empty_private_draft(){
        let c=scope();let body="Preview\n  Tiếng Việt 🧪\t";
        let mut m=viewed(&c,body);
        let accepted_ticket=m.listing.as_ref().unwrap().ticket.clone();
        let accepted_meta=m.listing.as_ref().unwrap().meta;
        assert_eq!(m.copy_viewed_body(&c,body,""),Some(body));
        assert!(m.copy_viewed_body(&c,"Preview\n  Tiếng Việt 🧫\t","").is_none());
        for nonempty in [" ","\n","another draft"]{assert!(m.copy_viewed_body(&c,body,nonempty).is_none());}
        let mut wrong=c.clone();wrong.context.navigation+=1;
        assert!(m.copy_viewed_body(&wrong,body,"").is_none());
        let mut wrong=c.clone();wrong.identity=id(3,'d');
        assert!(m.copy_viewed_body(&wrong,body,"").is_none());
        assert!(!m.pending()&&m.shown()==Some(body)&&m.selected()==Some(0));
        assert_eq!(m.listing.as_ref().unwrap().ticket,accepted_ticket);
        assert!(m.listing.as_ref().unwrap().meta==accepted_meta);
        // The copy did not create a save query: a separate explicit review
        // and confirmation is still required to create a pending request.
        assert!(m.review_save(&c,body).is_some()&&!m.pending());
        let mut other=c.clone();other.context.selected.candidate=None;
        let mut unavailable=listed(&other,Some(body),false);
        assert!(unavailable.select(&other,0));let n=unavailable.read(&other).unwrap();
        assert!(unavailable.copy_viewed_body(&other,body,"").is_none());
        assert!(matches!(unavailable.accept(&other,n,read(&other,body)),Some(Outcome::Viewed)));
        assert!(unavailable.copy_viewed_body(&other,body,"").is_none());
        let mut denied=listed(&c,Some(body),false);assert!(denied.select(&c,0));let n=denied.read(&c).unwrap();
        assert!(matches!(denied.accept(&c,n,read(&c,body)),Some(Outcome::Viewed)));
        assert!(denied.copy_viewed_body(&c,body,"").is_none());
        assert!(m.select(&c,0));assert!(m.copy_viewed_body(&c,body,"").is_none());
        let n=m.read(&c).unwrap();assert!(m.copy_viewed_body(&c,body,"").is_none());
        assert!(matches!(m.accept(&c,n,read(&c,body)),Some(Outcome::Viewed)));
        m.shown.as_mut().unwrap().id=note(1,2,'f');assert!(m.copy_viewed_body(&c,body,"").is_none());
        m.retire();assert!(m.copy_viewed_body(&c,body,"").is_none()&&m.shown().is_none());
    }

    #[test]
    fn owner_memory_copy_draft_is_owned_inert_without_an_explicit_current_click(){
        // Native source-wiring oracle only; real mounted DOM is NOT_RUN.
        let markup=panel().into_string();
        let read=markup.find("id=\"agent-memory-read\"").unwrap();
        let draft=markup.find("id=\"agent-memory-draft\"").unwrap();
        let copy=markup.find("id=\"agent-memory-copy-draft\"").unwrap();
        assert!(read<copy&&copy<draft);
        // Maud orders shorthand IDs before named attributes; initial
        // disabled state must be a real standalone attribute on this button,
        // independent of whether type appears before or after it.
        let copy_id="id=\"agent-memory-copy-draft\"";
        assert_eq!(markup.matches(copy_id).count(),1);
        let tag=&markup[markup[..copy].rfind('<').unwrap()..];
        let opening=tag.split_once('>').unwrap().0;
        let mut attrs=opening.split_ascii_whitespace();
        assert_eq!(attrs.next(),Some("<button"));
        let attrs=attrs.collect::<Vec<_>>();
        assert!(attrs.contains(&copy_id)&&attrs.contains(&"type=\"button\"")&&attrs.contains(&"disabled"));
        assert!(markup.contains("The original is unchanged."));
        assert!(!markup.contains("data-action")&&!markup.contains("autofocus"));
        let child=include_str!("../../../browser/workspace/agent_enrollment/memory.rs");
        let parent=include_str!("../../../browser/workspace/agent_enrollment.rs");
        assert!(parent.contains("!event.is_trusted() || !nodes.live(&dialog)")&&parent.contains("m.click(&dialog,&nodes,&state,&button)"));
        let click=&child[child.find("pub(super) fn click(").unwrap()..child.find("pub(super) fn input(").unwrap()];
        assert!(click.find("self.current(dialog,parent,state)").unwrap()<click.find("self.action(dialog,parent,state").unwrap());
        assert!(click.contains("self.dom.get(&el.id())==Some(el)"));
        let ready=&child[child.find("fn copy_ready(").unwrap()..child.find("fn draft_controls(").unwrap()];
        for expected in ["BUSY.get()","chatting::role_transport_busy()","rebind::preparing()","c.review.is_some()","c.discard","c.model.prepared_count()","self.checked_row(scope)","self.dom.body.read_only()","self.dom.draft.read_only()","copy_viewed_body"]{assert!(ready.contains(expected));}
        let apply=&child[child.find("fn copy_to_draft(").unwrap()..child.find("fn guard_selected_row(").unwrap()];
        assert!(apply.find("self.guard_selected_row(dialog,scope)").unwrap()<apply.find("self.dom.draft.set_value(body)").unwrap());
        assert!(apply.contains("self.copy_ready(scope)")&&apply.contains("copy_viewed_body")&&apply.contains("self.draft_controls(scope)")&&apply.contains("encode_utf16()"));
        for forbidden in ["dispatch(","send(","Query::","wire(","clipboard","local_storage","session_storage","spawn_local","chatting::input","chat.drafts"]{assert!(!apply.contains(forbidden));}
        assert!(child.contains("self.dom.enabled(COPY,self.copy_ready(scope))")&&child.contains("COPY=>self.copy_to_draft(dialog,scope)")&&child.contains("fn scrub(&self){self.clear_list();self.clear_review();self.draft.set_value(\"\")"));
    }

    #[test]
    fn owner_memory_copy_button_rechecks_on_existing_accepted_scope_sync(){
        // Native source-wiring oracle only. Busy/idle browser behavior is
        // NOT_RUN. Equal accepted scope updates only the local button.
        let child=include_str!("../../../browser/workspace/agent_enrollment/memory.rs");
        let sync=&child[child.find("pub(super) fn scope_sync(").unwrap()..child.find("pub(super) fn covers(").unwrap()];
        assert!(sync.contains("if self.active()")&&sync.contains("if let Some(scope)=self.current(dialog,parent,state)"));
        assert!(sync.find("self.current(dialog,parent,state)").unwrap()<sync.find("self.dom.enabled(COPY,self.copy_ready(&scope))").unwrap());
        assert_eq!(sync.matches("self.dom.enabled(").count(),1);
        for absent in ["set_value(","focus(",".dispatch(","send(","wire(","spawn_local","set_timeout",".controls(",".model."]{assert!(!sync.contains(absent));}
        let parent=include_str!("../../../browser/workspace/agent_enrollment.rs");
        let wrap=&parent[parent.find("pub(super) fn memory_scope_sync()").unwrap()..parent.find("pub(super) fn retire_dialog(").unwrap()];
        assert!(wrap.contains("m.active().then")&&wrap.contains("m.scope_sync(&dialog,&nodes,&state)"));
        let root=include_str!("../../../browser.rs");
        let hook=&root[root.find("fn mission_approval_sync()").unwrap()..];assert!(hook.contains("workspace::memory_scope_sync();"));
        let chat=include_str!("../../../browser/chatting.rs");
        assert!(chat.contains("relay_dom::sync_role_controls();\n    mission_approval_sync();")&&chat.contains("mission_approval_sync();\n        patch::retire_detached_result_browse();\n        mark(\"dreaming:chat-readback\");"));
    }

}
