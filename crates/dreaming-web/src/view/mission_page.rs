//! Read-only owner paging presentation. Every response is bound to the
//! current accepted *full* Workspace; a page is never a workspace, grant,
//! command receipt, or current permission to Stop/Start/approve.
use super::*;
use dreaming_ui_contract::{ExecutionRow, ReviewRow, RunProfileView, TaskRow};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(crate) const ROUTE: &str = "/api/v1/mission-page";
pub(crate) const LIMIT: usize = 64;
const LARGE: usize = 128;

pub(crate) fn offered(s: &Session) -> bool {
    s.desktop && s.paired && s.ready && s.data.as_ref()
        .is_some_and(|w| w.mission_page_v1 && w.missions.len() > LARGE)
}

fn fresh(s: &Session) -> bool {
    s.paired && s.ready && s.desktop && !s.start_stale && s.pending_revision.is_none()
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 4096 && !id.contains('\0')
}

fn unique(w: &Workspace) -> bool {
    let mut ids=BTreeSet::new();
    valid_id(&w.project_id) && w.missions.iter().all(|m| valid_id(&m.id) && ids.insert(m.id.as_str()))
}

pub(crate) fn opener(s: &Session) -> Html {
    html! {
        @if offered(s) {
            button.find #mission-page-open type="button" aria-haspopup="dialog" disabled[!fresh(s)] {
                "Browse missions"
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scope {
    pub(crate) project: String,
    pub(crate) revision: u64,
    pub(crate) selected: Option<String>,
    pub(crate) pairing: u32,
    pub(crate) navigation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RefreshError { Changed, Unavailable }

impl Scope {
    pub(crate) fn capture(s: &Session, pairing: u32, navigation: u32) -> Option<Self> {
        let w=s.data.as_ref()?;
        if !offered(s) || !fresh(s) || !unique(w)
            || s.selected.as_ref().is_some_and(|id| !w.missions.iter().any(|m| &m.id==id))
        {return None;}
        Some(Self {project:w.project_id.clone(), revision:w.revision, selected:s.selected.clone(), pairing,navigation})
    }

    pub(crate) fn same_host(&self, s: &Session, pairing: u32, navigation: u32) -> bool {
        s.desktop && s.ready && s.paired && pairing==self.pairing && navigation==self.navigation
            && s.data.as_ref().is_some_and(|w| w.mission_page_v1 && w.project_id==self.project)
    }

    // O(1) hot-path lifecycle check; full uniqueness is checked only at
    // explicit request, response and selection. Never scan all rows on a hint.
    pub(crate) fn current(&self, s: &Session, pairing: u32, navigation: u32) -> bool {
        self.same_host(s,pairing,navigation) && fresh(s) && s.selected==self.selected
            && s.data.as_ref().is_some_and(|w| w.revision==self.revision)
    }

    fn workspace<'a>(&self, s: &'a Session, pairing: u32, navigation: u32) -> Option<&'a Workspace> {
        self.current(s,pairing,navigation).then_some(s.data.as_ref()?)
            .filter(|w| unique(w))
    }

    pub(crate) fn refreshed(&self,s:&Session,pairing:u32,navigation:u32)->Result<Self,RefreshError> {
        let w=s.data.as_ref().ok_or(RefreshError::Changed)?;
        if !self.same_host(s,pairing,navigation) || !fresh(s) || !unique(w) {
            return Err(RefreshError::Changed);
        }
        if self.selected.as_ref().is_some_and(|id| !w.missions.iter().any(|m| &m.id==id)) {
            return Err(RefreshError::Unavailable);
        }
        if s.selected!=self.selected {return Err(RefreshError::Changed);}
        Ok(Self {revision:w.revision,..self.clone()})
    }

    pub(crate) fn selected_start(&self,s:&Session,pairing:u32,navigation:u32)->Option<usize> {
        let id=self.selected.as_ref()?;
        let w=self.workspace(s,pairing,navigation)?;
        Some(w.missions.iter().position(|m| &m.id==id)? / LIMIT * LIMIT)
    }
}

// Only the ordinary full Workspace refresh owns Session::receive. The page
// Refresh witness may suppress the legacy fallback if the previous ID has
// disappeared (or the owner had no selected Mission). Never assign a new ID.
pub(crate) fn preserve_refresh_selection(s:&mut Session,expected:&Option<String>) {
    if !expected.as_ref().is_some_and(|id|
        s.selected.as_ref()==Some(id)
            && s.data.as_ref().is_some_and(|w| w.missions.iter().filter(|m| &m.id==id).take(2).count()==1))
    {
        s.selected=None;
        s.sync_task_status_filter();
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
struct Cursor {
    project_id:String,
    revision:String,
    before_mission_id:String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all="camelCase")]
struct Request {
    project_id:String,
    expected_revision:String,
    limit:usize,
    cursor:Option<Cursor>,
}

// Preserve duplicate keys, reject positional representations at object
// boundaries, and never pass through JS number-valued JSON objects.
struct Object<T>(T);
impl<'de,T:Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D:serde::Deserializer<'de>>(de:D)->Result<Self,D::Error> {
        struct Visitor<T>(std::marker::PhantomData<T>);
        impl<'de,T:Deserialize<'de>> serde::de::Visitor<'de> for Visitor<T> {
            type Value=Object<T>;
            fn expecting(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {f.write_str("a JSON object")}
            fn visit_map<M:serde::de::MapAccess<'de>>(self,map:M)->Result<Self::Value,M::Error>{
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        de.deserialize_map(Visitor(std::marker::PhantomData))
    }
}

// A terminal next:null is required. Unlike Option, a missing field cannot
// deserialize to None via serde's MissingFieldDeserializer.
struct Next(Option<Cursor>);
impl<'de> Deserialize<'de> for Next {
    fn deserialize<D:serde::Deserializer<'de>>(de:D)->Result<Self,D::Error>{
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value=Next;
            fn expecting(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {f.write_str("a cursor object or null")}
            fn visit_unit<E:serde::de::Error>(self)->Result<Next,E>{Ok(Next(None))}
            fn visit_map<M:serde::de::MapAccess<'de>>(self,map:M)->Result<Next,M::Error>{
                Cursor::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(|v|Next(Some(v)))
            }
        }
        de.deserialize_any(Visitor)
    }
}

#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
struct WireRow {
    id:String,
    // Only the execution phase is shown from this dynamic projection.
    // A real wire object is required; positional struct sequences are not
    // the private page contract. Keep ExecutionRow's own Budget decoding.
    execution:Option<Object<ExecutionRow>>,
    objective:String,
    lead:String,
    lead_profile:Option<RunProfileView>,
    supervisor:Option<Value>,
    status:String,
    generation:u64,
    revision:u64,
    tasks:Vec<TaskRow>,
    #[serde(default)]
    reviews:Vec<ReviewRow>,
}

impl From<WireRow> for MissionRow {
    fn from(row:WireRow)->Self {
        Self {id:row.id,execution:row.execution.map(|Object(value)|value),objective:row.objective,lead:row.lead,
            lead_profile:row.lead_profile,supervisor:row.supervisor,status:row.status,
            generation:row.generation,revision:row.revision,tasks:row.tasks,reviews:row.reviews}
    }
}

#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
struct Reply {
    project_id:String,
    revision:String,
    total_missions:usize,
    rows:Vec<Object<WireRow>>,
    next:Next,
}

fn cursor(w:&Workspace,start:usize)->Option<Cursor>{
    let before=w.missions.get(start.checked_sub(1)?)?;
    Some(Cursor {project_id:w.project_id.clone(),revision:w.revision.to_string(),before_mission_id:before.id.clone()})
}

#[derive(Clone)]
pub(crate) struct Plan {
    scope:Scope,
    start:usize,
    total:usize,
    request:Request,
}
impl Plan {
    pub(crate) fn new(s:&Session,scope:&Scope,pairing:u32,navigation:u32,start:usize)->Option<Self>{
        let w=scope.workspace(s,pairing,navigation)?;
        let total=w.missions.len();
        if start%LIMIT!=0 || (start>=total && !(start==0 && total==0)){return None;}
        Some(Self {scope:scope.clone(),start,total,request:Request {
            project_id:w.project_id.clone(),expected_revision:w.revision.to_string(),
            limit:LIMIT,cursor:cursor(w,start),
        }})
    }

    pub(crate) fn request_text(&self)->Option<String>{serde_json::to_string(&self.request).ok()}

    pub(crate) fn accept(&self,s:&Session,pairing:u32,navigation:u32,text:&str)->Option<Page>{
        let w=self.scope.workspace(s,pairing,navigation)?;
        if w.missions.len()!=self.total{return None;}
        let Object(reply)=serde_json::from_str::<Object<Reply>>(text).ok()?;
        let end=self.start.checked_add(LIMIT)?.min(self.total);
        let expected=w.missions.get(self.start..end)?;
        if reply.project_id!=self.scope.project || reply.revision!=self.scope.revision.to_string()
            || reply.total_missions!=self.total || reply.rows.len()!=expected.len()
        {return None;}
        let next=(end<self.total).then(||cursor(w,end)).flatten();
        if reply.next.0!=next{return None;}
        let mut rows=Vec::with_capacity(expected.len());
        for (Object(row),prior) in reply.rows.into_iter().zip(expected) {
            let row:MissionRow=row.into();
            // Durable identity and display fields must match the current
            // authoritative full slice. Claims, execution and Supervisor can
            // genuinely change without a Workspace revision; never adopt
            // them as authority or overwrite the original full readback.
            if row.id!=prior.id || row.objective!=prior.objective || row.lead!=prior.lead
                || row.status!=prior.status || row.generation!=prior.generation || row.revision!=prior.revision
            {return None;}
            rows.push(DisplayRow {id:row.id,objective:row.objective,status:row.status,
                phase:row.execution.map(|r|r.phase),generation:row.generation,revision:row.revision});
        }
        Some(Page {start:self.start,total:self.total,rows,has_next:next.is_some()})
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DisplayRow {
    id:String,
    objective:String,
    status:String,
    phase:Option<String>,
    generation:u64,
    revision:u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Page {start:usize,total:usize,rows:Vec<DisplayRow>,has_next:bool}

impl Page {
    pub(crate) fn previous(&self)->Option<usize>{self.start.checked_sub(LIMIT)}
    pub(crate) fn next(&self)->Option<usize>{self.has_next.then(||self.start+LIMIT)}
    pub(crate) fn count_label(&self)->String{
        if self.rows.is_empty(){"No missions".into()}else{format!("Showing {}–{} of {}",self.start+1,self.start+self.rows.len(),self.total)}
    }
    pub(crate) fn selection(&self,s:&Session,scope:&Scope,pairing:u32,navigation:u32,slot:usize)->Option<String>{
        let w=scope.workspace(s,pairing,navigation)?;
        let row=self.rows.get(slot)?;
        let prior=w.missions.get(self.start.checked_add(slot)?)?;
        (self.total==w.missions.len() && prior.id==row.id && prior.objective==row.objective
            && prior.status==row.status && prior.generation==row.generation && prior.revision==row.revision)
            .then(||prior.id.clone())
    }
}

pub(crate) fn dialog()->Html{
    html! {
        dialog #mission-page-dialog aria-labelledby="mission-page-title" aria-describedby="mission-page-help" {
            div.title {
                h2 #mission-page-title { "Browse missions" }
                button #mission-page-close type="button" aria-label="Close Browse missions" { "Close" }
            }
            p.meta #mission-page-help { "Read-only pages. Open a Mission to use the existing workspace controls." }
            p #mission-page-status role="status" aria-live="polite" {}
            div #mission-page-rows role="group" aria-label="Missions in this page" {}
            div.search-bar {
                button #mission-page-newest type="button" autofocus { "Load newest" }
                button #mission-page-selected type="button" { "Load selected" }
            }
            div.search-bar {
                button #mission-page-previous type="button" disabled { "Previous" }
                button #mission-page-next type="button" disabled { "Older" }
                button #mission-page-refresh type="button" { "Refresh workspace" }
            }
        }
    }
}

pub(crate) fn rows(page:&Page,selected:Option<&str>)->Html{
    html! {
        @for (i,row) in page.rows.iter().enumerate() {
            button.row id=(format!("mission-page-slot-{i}")) type="button" data-page-slot=(i)
                aria-current=(selected==Some(row.id.as_str())) aria-description=(row.status) {
                i data-state=(row.status) aria-hidden="true" {}
                span dir="auto" { (row.objective) }
                small { (row.status) }
                @if let Some(phase)=row.phase.as_deref().filter(|s|!s.is_empty()) {
                    small.meta { (phase) }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_ui_contract::{MissionBudgetReadback,MissionBudgetPolicy,MissionBudgetCost};

    fn fixture(n:usize)->Session {
        let mut s=Session {desktop:true,..Default::default()};
        assert!(s.receive(Workspace {
            project_id:"sha256:fixture".into(),revision:9007199254740993,mission_page_v1:true,
            missions:(0..n).map(|i|MissionRow {id:format!("mission-{i:03}"),
                objective:format!("Objective {i} <&> β"),status:"planning".into(),
                generation:1,revision:2,..Default::default()}).collect(),..Default::default()}));
        s.selected=s.data.as_ref().unwrap().missions.last().map(|m|m.id.clone());s
    }

    fn wire(s:&Session,start:usize)->Value{
        let w=s.data.as_ref().unwrap();let end=(start+LIMIT).min(w.missions.len());
        json!({"projectId":w.project_id,"revision":w.revision.to_string(),"totalMissions":w.missions.len(),
            "rows":&w.missions[start..end],"next":if end<w.missions.len(){serde_json::to_value(cursor(w,end)).unwrap()}else{Value::Null}})
    }

    #[test]
    fn mission_page_offer_requires_private_marker_and_large_accepted_list(){
        let mut s=fixture(128);assert!(!offered(&s));
        s=fixture(129);assert!(offered(&s));
        assert!(opener(&s).into_string().contains("Browse missions"));
        s.desktop=false;assert!(!offered(&s));
        s.desktop=true;s.data.as_mut().unwrap().mission_page_v1=false;assert!(!offered(&s));
        s.data.as_mut().unwrap().mission_page_v1=true;s.start_stale=true;
        assert!(offered(&s));assert!(Scope::capture(&s,4,5).is_none());
        assert!(opener(&s).into_string().contains("disabled"));
        s.start_stale=false;s.paired=false;assert!(!offered(&s));
    }

    #[test]
    fn mission_page_strict_wire_requires_maps_next_and_exact_decimal_preserves_u64_budget(){
        let mut s=fixture(129);let scope=Scope::capture(&s,4,5).unwrap();
        s.data.as_mut().unwrap().missions[0].execution=Some(ExecutionRow {
            phase:"lead.plan".into(),mission_budget_readback:Some(MissionBudgetReadback::Configured {
                limits:MissionBudgetPolicy {version:1,max_elapsed_ms:7,max_turns:9,max_depth:1,
                    parallel_missions:false,cost:Some(MissionBudgetCost {max_units:u64::MAX,lead:1,engineer:2,reviewer:3})}
            }),..Default::default()});
        let p=Plan::new(&s,&scope,4,5,0).unwrap();let body=p.request_text().unwrap();
        assert!(body.contains(r#""expectedRevision":"9007199254740993""#));
        let valid=wire(&s,0);let raw=valid.to_string();
        let Object(reply)=serde_json::from_str::<Object<Reply>>(&raw).unwrap();
        let row:MissionRow=reply.rows.into_iter().next().unwrap().0.into();
        assert_eq!(serde_json::to_value(row.execution.unwrap()).unwrap()["missionBudgetReadback"]["limits"]["cost"]["maxUnits"].as_u64(),Some(u64::MAX));
        assert!(p.accept(&s,4,5,&raw).is_some());
        let positional=json!([valid["projectId"],valid["revision"],valid["totalMissions"],valid["rows"],valid["next"]]);
        assert!(p.accept(&s,4,5,&positional.to_string()).is_none());
        let mut wrong=valid.clone();wrong["next"]=json!([valid["projectId"],valid["revision"],valid["next"]["beforeMissionId"]]);
        assert!(p.accept(&s,4,5,&wrong.to_string()).is_none());
        let mut wrong=valid.clone();wrong["rows"][0]=json!([]);
        assert!(p.accept(&s,4,5,&wrong.to_string()).is_none());
        // All six ExecutionRow fields are valid as a bare serde struct
        // sequence. The visible dynamic page field must require a map.
        let positional_execution=json!([null,"lead.plan",null,null,null,null]);
        assert_eq!(serde_json::from_value::<ExecutionRow>(positional_execution.clone()).unwrap().phase,"lead.plan");
        let mut wrong=valid.clone();wrong["rows"][0]["execution"]=positional_execution;
        assert!(p.accept(&s,4,5,&wrong.to_string()).is_none());
        // The wrapper changes shape only: valid phase and the existing
        // lenient optional Budget compatibility remain exactly intact.
        let mut malformed=valid.clone();
        malformed["rows"][0]["execution"]["missionBudgetReadback"]=json!({"state":"configured","limits":{"unknown":true}});
        let Object(reply)=serde_json::from_str::<Object<Reply>>(&malformed.to_string()).unwrap();
        let execution=reply.rows.into_iter().next().unwrap().0.execution.unwrap().0;
        assert_eq!(execution.phase,"lead.plan");
        assert_eq!(execution.mission_budget_readback,Some(MissionBudgetReadback::Unavailable {}));
        assert!(p.accept(&s,4,5,&malformed.to_string()).is_some());
        let mut legacy=valid.clone();legacy["rows"][0]["execution"].as_object_mut().unwrap().remove("missionBudgetReadback");
        for absent in [true,false] {
            if !absent {legacy["rows"][0]["execution"]["missionBudgetReadback"]=Value::Null;}
            let Object(reply)=serde_json::from_str::<Object<Reply>>(&legacy.to_string()).unwrap();
            let execution=reply.rows.into_iter().next().unwrap().0.execution.unwrap().0;
            assert_eq!(execution.phase,"lead.plan");
            assert!(execution.mission_budget_readback.is_none());
            assert!(p.accept(&s,4,5,&legacy.to_string()).is_some());
        }
        let mut wrong=valid.clone();wrong["rows"][0]["actor"]=json!("forged");
        assert!(p.accept(&s,4,5,&wrong.to_string()).is_none());
        let mut wrong=valid.clone();wrong["unknown"]=json!(true);assert!(p.accept(&s,4,5,&wrong.to_string()).is_none());
        let mut wrong=valid.clone();wrong["revision"]=json!(9007199254740993u64);assert!(p.accept(&s,4,5,&wrong.to_string()).is_none());
        let mut missing=valid.clone();missing.as_object_mut().unwrap().remove("next");
        assert!(p.accept(&s,4,5,&missing.to_string()).is_none());
        let terminal=Plan::new(&s,&scope,4,5,128).unwrap();let end=wire(&s,128);
        assert!(terminal.accept(&s,4,5,&end.to_string()).is_some());
        let mut terminal_missing=end.clone();terminal_missing.as_object_mut().unwrap().remove("next");
        assert!(terminal.accept(&s,4,5,&terminal_missing.to_string()).is_none());
        let dup=end.to_string().replacen(r#""next":null"#,r#""next":null,"next":null"#,1);
        assert!(terminal.accept(&s,4,5,&dup).is_none());
    }

    #[test]
    fn mission_page_exact_slice_and_selection_never_accepts_foreign_or_stale_rows(){
        let mut s=fixture(130);let scope=Scope::capture(&s,5,6).unwrap();
        let p=Plan::new(&s,&scope,5,6,0).unwrap();let valid=wire(&s,0);
        let page=p.accept(&s,5,6,&valid.to_string()).unwrap();
        assert_eq!(page.count_label(),"Showing 1–64 of 130");
        assert_eq!(page.previous(),None);assert_eq!(page.next(),Some(64));
        assert_eq!(page.selection(&s,&scope,5,6,0).as_deref(),Some("mission-000"));
        assert_eq!(page.selection(&s,&scope,5,6,64),None);
        for mutation in 0..5 {
            let mut bad=valid.clone();
            match mutation {
                0=>{bad["rows"][0]=bad["rows"][1].clone();}
                1=>{bad["rows"].as_array_mut().unwrap().swap(0,1);}
                2=>{bad["next"]["beforeMissionId"]=json!("other");}
                3=>{bad["totalMissions"]=json!(131);}
                _=>{bad["rows"].as_array_mut().unwrap().pop();}
            }
            assert!(p.accept(&s,5,6,&bad.to_string()).is_none());
        }
        assert!(p.accept(&s,6,6,&valid.to_string()).is_none());
        assert!(p.accept(&s,5,7,&valid.to_string()).is_none());
        s.pending_revision=Some(scope.revision+1);assert!(p.accept(&s,5,6,&valid.to_string()).is_none());
        assert!(page.selection(&s,&scope,5,6,0).is_none());
        s.pending_revision=None;s.data.as_mut().unwrap().mission_page_v1=false;
        assert!(page.selection(&s,&scope,5,6,0).is_none());
    }

    #[test]
    fn mission_page_refresh_keeps_older_selection_or_reports_unavailable_without_fallback(){
        let mut s=fixture(130);let scope=Scope::capture(&s,1,2).unwrap();
        let old=scope.selected.clone();let first=Plan::new(&s,&scope,1,2,0).unwrap();
        let old_reply=wire(&s,0).to_string();assert!(first.accept(&s,1,2,&old_reply).is_some());
        let mut next=s.data.clone().unwrap();next.revision+=1;
        next.missions.insert(0,MissionRow {id:"newest".into(),..Default::default()});
        assert!(s.receive(next));assert_eq!(s.selected,old);
        assert!(first.accept(&s,1,2,&old_reply).is_none());
        preserve_refresh_selection(&mut s,&old);
        let refreshed=scope.refreshed(&s,1,2).unwrap();
        assert_eq!(refreshed.selected,old);assert_eq!(refreshed.selected_start(&s,1,2),Some(128));
        let selected=Plan::new(&s,&refreshed,1,2,128).unwrap();
        let page=selected.accept(&s,1,2,&wire(&s,128).to_string()).unwrap();
        assert!(page.rows.iter().any(|r|Some(&r.id)==old.as_ref()));
        let mut missing=s.data.clone().unwrap();missing.revision+=1;
        missing.missions.retain(|m|Some(&m.id)!=old.as_ref());
        assert!(s.receive(missing));assert_ne!(s.selected,old); // legacy fallback
        preserve_refresh_selection(&mut s,&old);
        assert!(s.selected.is_none());
        assert_eq!(refreshed.refreshed(&s,1,2),Err(RefreshError::Unavailable));
    }

    #[test]
    fn mission_page_markup_has_explicit_controls_escaped_rows_and_no_generic_action_ids(){
        let s=fixture(129);let scope=Scope::capture(&s,1,2).unwrap();
        let plan=Plan::new(&s,&scope,1,2,0).unwrap();
        let page=plan.accept(&s,1,2,&wire(&s,0).to_string()).unwrap();
        let markup=dialog().into_string();assert!(markup.contains("Load newest") && markup.contains("Load selected"));
        assert!(markup.contains("Refresh workspace") && markup.contains("Previous") && markup.contains("Older"));
        assert!(!markup.contains("data-action="));
        let list=rows(&page,scope.selected.as_deref()).into_string();
        assert_eq!(list.matches("data-page-slot=").count(),64);
        assert!(list.contains("&lt;&amp;&gt;") && !list.contains("data-id=") && !list.contains("data-action="));
    }
}
