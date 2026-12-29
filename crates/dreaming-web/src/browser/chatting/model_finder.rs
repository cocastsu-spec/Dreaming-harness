//! Bounded browsing of an already accepted Direct Codex model observation.
//! No fetch, launch, provider change, form submission or synthetic event.
use crate::choices::LocalCatalog;
use maud::{html, Html};

const PAGE: usize = 20;
const QUERY_BYTES: usize = 256;

fn display_safe(text: &str) -> bool {
    !text.is_empty() && text.len() <= 256 && !text.chars().any(|c| c.is_control()
        || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}' | '\u{feff}'))
}

fn valid_observation(catalog: &LocalCatalog) -> bool {
    use std::collections::BTreeSet;
    let mut ids = BTreeSet::new();
    catalog.observed_at_ms > 0 && (1..=256).contains(&catalog.models.len())
        && catalog.models.iter().all(|row| display_safe(&row.id)
            && display_safe(&row.display_name) && ids.insert(row.id.as_str()))
}

// Canonical raw IDs are always retained as the actual selection key. A
// second reversible visible spelling disambiguates *every* non-ASCII,
// ASCII space, or literal backslash. Internal ASCII spaces are valid Direct
// IDs but normal HTML whitespace collapses runs. Never collapse or trim
// the canonical ID, including a raw ASCII string resembling an escape.
fn escaped_id(id: &str) -> Option<String> {
    if id.chars().all(|ch| ch.is_ascii() && ch != '\\' && ch != ' ') { return None; }
    use std::fmt::Write;
    let mut out=String::new();
    for ch in id.chars() {
        if ch=='\\' { out.push_str("\\\\"); }
        else if ch.is_ascii() && ch != ' ' { out.push(ch); }
        else { write!(&mut out,"\\u{{{:04x}}}",ch as u32).ok()?; }
    }
    Some(out)
}

// The inexpensive closed-view path checks every retained member identity;
// the actual open/action path still performs full uniqueness/structure.
fn closed_members_match<T: PartialEq>(expected:&[T],observed:&[Option<T>])->bool {
    expected.len()==observed.len() && expected.iter().zip(observed).all(|(left,right)|
        right.as_ref().is_some_and(|value|value==left))
}

#[derive(Debug, PartialEq, Eq)]
enum SummaryIntent { Retire, Repair, Toggle }

// A genuine gesture on the exact current direct summary can repair a
// replaced retained title or another stale member, but cannot open that
// old mount. Only the fully current captured summary can grant a toggle.
fn summary_intent(trusted:bool,current_title:bool,captured_title:bool,owned:bool)->SummaryIntent {
    if !trusted || !current_title { SummaryIntent::Retire }
    else if !captured_title || !owned { SummaryIntent::Repair }
    else { SummaryIntent::Toggle }
}

#[derive(PartialEq, Eq)]
struct Page {
    total: usize,
    start: usize,
    indices: Vec<usize>,
}

fn page(catalog: &LocalCatalog, raw_query: &str, number: usize) -> Option<Page> {
    if raw_query.len() > QUERY_BYTES || !valid_observation(catalog) { return None; }
    let query = raw_query.to_lowercase();
    // Preserve literal query bytes and original catalog order. No fuzzy
    // fallback, trimming, ranking, default inference or automatic selection.
    let matches = catalog.models.iter().enumerate().filter(|(_, row)| {
        query.is_empty() || row.id.to_lowercase().contains(&query)
            || row.display_name.to_lowercase().contains(&query)
            || row.reasoning.iter().any(|level| level.to_lowercase().contains(&query))
    }).map(|(index, _)| index).collect::<Vec<_>>();
    let start = number.checked_mul(PAGE)?;
    if start > 0 && start >= matches.len() { return None; }
    Some(Page { total: matches.len(), start,
        indices: matches.iter().skip(start).take(PAGE).copied().collect() })
}

fn rows(catalog: &LocalCatalog, current: &str, page: &Page) -> Html {
    html! {
        @if page.indices.is_empty() {
            p { "No literal matches in this observation." }
        } @else {
            ul {
                @for index in &page.indices {
                    @if let Some(row)=catalog.models.get(*index) {
                        li {
                            strong { bdi { (row.display_name) } }
                            p { "Model ID: " code { bdi { (row.id) } } }
                            @if let Some(escaped)=escaped_id(&row.id) {
                                p { "Exact escaped ID: " code dir="ltr" { (escaped) } }
                            }
                            p {
                                "Reasoning: "
                                @if row.reasoning.is_empty() { "None listed." }
                                @else {
                                    @for (slot,level) in row.reasoning.iter().enumerate() {
                                        @if slot>0 { ", " } (level)
                                    }
                                }
                                " · Default: "
                                @if let Some(level)= &row.default_reasoning { (level) }
                                @else { "not reported" }
                            }
                            button type="button" data-model-finder-slot=(index) {
                                @if row.id==current { "Keep current model" }
                                @else { "Choose this model" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
use super::*;
#[cfg(target_arch = "wasm32")]
use std::rc::Rc;
#[cfg(target_arch = "wasm32")]
use web_sys::EventTarget;

#[cfg(target_arch = "wasm32")]
const ROOT: &str = "chat-model-finder";
#[cfg(target_arch = "wasm32")]
const TITLE: &str = "chat-model-finder-title";
#[cfg(target_arch = "wasm32")]
const QUERY: &str = "chat-model-finder-query";
#[cfg(target_arch = "wasm32")]
const RESULTS: &str = "chat-model-finder-results";
#[cfg(target_arch = "wasm32")]
const STATUS: &str = "chat-model-finder-status";
#[cfg(target_arch = "wasm32")]
const PREVIOUS: &str = "chat-model-finder-previous";
#[cfg(target_arch = "wasm32")]
const NEXT: &str = "chat-model-finder-next";

#[cfg(target_arch = "wasm32")]
#[derive(Clone, PartialEq, Eq)]
struct Scope {
    project: String, revision: u64, pairing: u32, navigation: u32, choice_serial: u32,
    generation: u32, mode: chat::Choice, model: String, effort: String, review_settings: bool,
}

#[cfg(target_arch = "wasm32")]
struct Observation { scope: Scope, catalog: LocalCatalog }

#[cfg(target_arch = "wasm32")]
fn allowed_state(s: &Session) -> Option<(&Workspace, u32, &LocalCatalog)> {
    if !s.paired || !s.ready || s.menu || s.nav || s.waiting_only
        || s.start_stale || s.pending_revision.is_some() || s.notice.is_some() { return None; }
    let w=s.data.as_ref().filter(|w| w.notice.is_none())?;
    let (generation,catalog)=s.chat.local_finder_catalog(w)?;
    Some((w,generation,catalog))
}

#[cfg(target_arch = "wasm32")]
fn scope(s:&Session,w:&Workspace,generation:u32)->Scope {
    Scope { project:w.project_id.clone(), revision:w.revision, pairing:PAIRING.get(),
        navigation:NAVIGATION.get(), choice_serial:DIRECT_CHOICE.get(), generation,
        mode:s.chat.choice, model:s.chat.model.clone(), effort:s.chat.effort.clone(),
        review_settings:s.chat.review_settings }
}

#[cfg(target_arch = "wasm32")]
fn capture()->Option<Observation> {
    SESSION.with_borrow(|s| {
        let (w,generation,catalog)=allowed_state(s)?;
        valid_observation(catalog).then(|| Observation {
            scope:scope(s,w,generation),catalog:catalog.clone()
        })
    })
}

#[cfg(target_arch = "wasm32")]
fn matches_observation(s:&Session,old:&Observation)->bool {
    allowed_state(s).is_some_and(|(w,generation,catalog)|
        scope(s,w,generation)==old.scope && catalog==&old.catalog)
}

#[cfg(target_arch = "wasm32")]
fn unique(id:&str)->Option<Element> {
    let list=document().query_selector_all(&format!("#{id}")).ok()?;
    if list.length()!=1 {return None;}
    list.item(0)?.dyn_into::<Element>().ok().filter(|e|e.is_connected())
}

#[cfg(target_arch = "wasm32")]
fn same(current:&Element,id:&str)->bool {
    unique(id).is_some_and(|e|e.is_same_node(Some(current)))
}

#[cfg(target_arch = "wasm32")]
fn outside_form(el:&Element)->bool {
    !el.has_attribute("form") && el.closest("form").is_ok_and(|form|form.is_none())
}

#[cfg(target_arch = "wasm32")]
fn button(el:&Element)->bool {
    // HtmlButtonElement is not an enabled web-sys feature. Check the actual
    // native form owner property strictly (null, not undefined/falsy), *and*
    // the structural form boundary; no additional manifest/JS bridge.
    el.tag_name()=="BUTTON" && el.get_attribute("type").as_deref()==Some("button")
        && !el.has_attribute("data-action") && !el.has_attribute("name")
        && outside_form(el)
        && js_sys::Reflect::get(el.as_ref(),&JsValue::from_str("form"))
            .is_ok_and(|value|value.is_null())
}

#[cfg(target_arch = "wasm32")]
fn visible(el:&Element)->bool {
    el.is_connected() && el.closest("[hidden], [inert], [aria-hidden=true]").is_ok_and(|v|v.is_none())
        && el.dyn_ref::<HtmlElement>().is_some_and(|e|e.offset_width()>0 && e.offset_height()>0)
}

#[cfg(target_arch = "wasm32")]
fn may_interact()->bool {
    !BUSY.get() && !DIRTY.get() && !rebind::preparing() && !insert::pending()
        && !patch::reviewing() && !drawer::covering()
        && document().query_selector("dialog[open], [aria-modal=true]").is_ok_and(|v|v.is_none())
}

#[cfg(target_arch = "wasm32")]
struct Listener {
    target: EventTarget, name:&'static str, callback:Closure<dyn FnMut(Event)>,
}
#[cfg(target_arch = "wasm32")]
impl Drop for Listener {
    fn drop(&mut self) {
        let _=self.target.remove_event_listener_with_callback(self.name,
            self.callback.as_ref().unchecked_ref());
    }
}

#[cfg(target_arch = "wasm32")]
struct Active { observation:Observation, query:Option<String>, number:usize }
#[cfg(target_arch = "wasm32")]
struct Emitted { index:usize, button:Element, row:Element, text:String }

// Keep an oversize paste visible in the actual input, but do not allocate
// or retain its unbounded Rust copy. UTF-16 length >256 necessarily exceeds
// the UTF-8 byte cap; the short remainder is checked by exact UTF-8 length.
#[cfg(target_arch = "wasm32")]
fn bounded_query(input:&HtmlInputElement)->Option<String> {
    let value=js_sys::Reflect::get(input.as_ref(),&JsValue::from_str("value")).ok()?;
    if !value.is_string(){return None;}
    let js=value.clone().unchecked_into::<js_sys::JsString>();
    if js.length() as usize>QUERY_BYTES{return None;}
    let text=value.as_string()?;
    (text.len()<=QUERY_BYTES).then_some(text)
}

#[cfg(target_arch = "wasm32")]
struct Mount {
    root:Element, title:Element, query:HtmlInputElement,
    results:Element, status:Element, previous:Element, next:Element,
    controls:Element, form:Element,
    active:RefCell<Option<Active>>, serial:Cell<u64>, composing:Cell<bool>, live:Cell<bool>,
    listeners:RefCell<Vec<Listener>>, emitted:RefCell<Vec<Emitted>>,
}

#[cfg(target_arch = "wasm32")]
thread_local! { static MOUNT:RefCell<Option<Rc<Mount>>>=const{RefCell::new(None)}; }

#[cfg(target_arch = "wasm32")]
impl Mount {
    fn find()->Option<Rc<Self>> {
        let root=unique(ROOT)?; let title=unique(TITLE)?;
        let query=unique(QUERY)?.dyn_into::<HtmlInputElement>().ok()?;
        let results=unique(RESULTS)?;let status=unique(STATUS)?;
        let previous=unique(PREVIOUS)?;let next=unique(NEXT)?;
        let controls=unique("chat-controls")?;
        let forms=controls.query_selector_all(":scope > form.composer.chat-composer[data-action='chat.send']").ok()?;
        if forms.length()!=1{return None;}
        let form=forms.item(0)?.dyn_into::<Element>().ok()?;
        let mount=Rc::new(Self {root,title,query,results,status,previous,next,controls,form,
            active:RefCell::new(None),serial:Cell::new(0),composing:Cell::new(false),live:Cell::new(true),
            listeners:RefCell::new(Vec::new()),emitted:RefCell::new(Vec::new())});
        mount.same_nodes().then_some(mount)
    }

    fn retained_closed_nodes(&self)->bool {
        if !self.live.get() || !self.form.is_connected()
            || self.root.parent_element().as_ref()!=Some(&self.controls)
            || self.form.parent_element().as_ref()!=Some(&self.controls)
        {return false;}
        let expected=[
            self.root.clone(),self.title.clone(),self.query.unchecked_ref::<Element>().clone(),
            self.results.clone(),self.status.clone(),self.previous.clone(),self.next.clone(),
            self.controls.clone(),
        ];
        let observed=[ROOT,TITLE,QUERY,RESULTS,STATUS,PREVIOUS,NEXT,"chat-controls"].map(element);
        expected.iter().all(|node|node.is_connected()) && closed_members_match(&expected,&observed)
    }

    fn same_nodes(&self)->bool {
        if !self.live.get() || !same(&self.root,ROOT) || !same(&self.title,TITLE)
            || !same(self.query.unchecked_ref(),QUERY) || !same(&self.results,RESULTS)
            || !same(&self.status,STATUS) || !same(&self.previous,PREVIOUS) || !same(&self.next,NEXT)
            || !same(&self.controls,"chat-controls") || self.root.tag_name()!="DETAILS"
            || self.title.tag_name()!="SUMMARY" || self.root.parent_element().as_ref()!=Some(&self.controls)
            || self.title.parent_element().as_ref()!=Some(&self.root)
            || !outside_form(&self.root) || !outside_form(self.query.unchecked_ref())
            || self.query.has_attribute("name") || self.query.has_attribute("data-action")
            || self.query.get_attribute("type").as_deref()!=Some("search")
            || self.query.form().is_some() || !button(&self.previous) || !button(&self.next)
            || self.form.parent_element().as_ref()!=Some(&self.controls)
            || !self.form.matches("form.composer.chat-composer[data-action='chat.send']").unwrap_or(false)
        {return false;}
        if ![self.query.unchecked_ref::<Element>(),&self.results,&self.status,&self.previous,&self.next]
            .iter().all(|e|self.root.contains(Some(e)))
        {return false;}
        let Ok(forms)=self.controls.query_selector_all(":scope > form.composer.chat-composer[data-action='chat.send']") else{return false;};
        if forms.length()!=1 || !forms.item(0).is_some_and(|node|node.is_same_node(Some(&self.form))){
            return false;
        }
        // The finder must follow the exact Send form among direct siblings.
        let mut sibling=self.root.previous_element_sibling();
        for _ in 0..32 {
            let Some(el)=sibling else {return false;};
            if el==self.form {return true;}
            sibling=el.previous_element_sibling();
        }
        false
    }

    fn owns(self:&Rc<Self>)->bool {
        self.live.get() && MOUNT.with_borrow(|m|m.as_ref().is_some_and(|current|Rc::ptr_eq(current,self)))
            && self.same_nodes()
    }

    fn select_current(&self,id:&str)->Option<HtmlSelectElement> {
        let select=unique(id)?.dyn_into::<HtmlSelectElement>().ok()?;
        (!select.disabled() && select.form().is_some_and(|owner|owner.is_same_node(Some(&self.form)))
            && self.form.contains(Some(select.unchecked_ref()))).then_some(select)
    }

    fn optional_select_matches(&self,id:&str,expected:&str)->bool {
        let Ok(nodes)=document().query_selector_all(&format!("#{id}")) else{return false;};
        nodes.length()==0 || self.select_current(id).is_some_and(|v|v.value()==expected)
    }

    fn displayed_matches(&self,o:&Observation)->bool {
        let Some(provider)=self.select_current("chat-provider") else{return false;};
        let Some(model)=self.select_current("chat-model") else{return false;};
        let Some(effort)=self.select_current("chat-effort") else{return false;};
        let row=o.catalog.models.iter().find(|m|m.id==o.scope.model);
        // The old select intentionally keeps a disabled, unlisted choice
        // as display text. The finder may repair it by an explicit selection.
        let expected_model=if o.scope.model.is_empty() || row.is_some() {o.scope.model.clone()}
            else{format!("{} · Not listed",o.scope.model)};
        let expected_effort=if o.scope.effort.is_empty() || row.is_some_and(|m|m.reasoning.contains(&o.scope.effort)) {
            o.scope.effort.clone()
        }else{format!("{} · Not listed",o.scope.effort)};
        let mode=match o.scope.mode {chat::Choice::Read=>"read-only",
            chat::Choice::Edit=>"workspace-write",chat::Choice::Confirm=>return false};
        provider.value()=="codex" && model.value()==expected_model && effort.value()==expected_effort
            && self.optional_select_matches("chat-mode",mode)
            && self.optional_select_matches("chat-profile","")
    }

    fn current_active(self:&Rc<Self>)->bool {
        self.owns() && self.root.has_attribute("open") && visible(&self.title)
            && self.active.borrow().as_ref().is_some_and(|a|
                self.displayed_matches(&a.observation)
                && SESSION.with_borrow(|s|matches_observation(s,&a.observation)))
    }

    fn bump(&self)->Option<u64>{
        let next=self.serial.get().checked_add(1)?;self.serial.set(next);Some(next)
    }
    fn disable(&self,el:&Element,disabled:bool){let _=el.toggle_attribute_with_force("disabled",disabled);}

    fn retire(&self) {
        // Revoke synchronously even if a deferred choice or listener is
        // still on the JS stack. Retire only these exact owned nodes.
        let had_active=self.active.replace(None).is_some();
        let was_composing=self.composing.replace(false);
        if !had_active && !was_composing && !self.root.has_attribute("open")
            && self.emitted.borrow().is_empty(){return;}
        self.serial.set(self.serial.get().saturating_add(1));
        self.scrub();
    }

    fn scrub(&self) {
        // Initial/remounted or partial-attached markup is never trusted to
        // have clean input/results. Scrub it unconditionally before offering
        // the next fresh explicit disclosure, not on every closed poll.
        self.emitted.borrow_mut().clear();
        let _=self.root.remove_attribute("open");
        self.query.set_value("");self.query.set_disabled(true);
        self.results.set_text_content(None);
        self.disable(&self.previous,true);self.disable(&self.next,true);
        self.status.set_text_content(Some("Open to browse the last accepted local catalog."));
    }

    fn repair(self:&Rc<Self>) {
        // A retained summary click can be genuine but refer to a stale
        // partially replaced disclosure. Revoke now, detach/rebind after
        // this callback only if this exact old mount is still installed.
        // It never opens; a new explicit gesture is required afterward.
        self.retire();
        let old=Rc::clone(self);
        spawn_local(async move{
            let still_owned=MOUNT.with_borrow(|m|m.as_ref().is_some_and(|current|Rc::ptr_eq(current,&old)));
            if still_owned {detach();sync();}
        });
    }

    fn paint(&self){
        let active=self.active.borrow();
        let Some(a)=active.as_ref() else{return;};
        self.emitted.borrow_mut().clear();
        if self.composing.get(){
            self.results.set_text_content(None);
            self.disable(&self.previous,true);self.disable(&self.next,true);
            self.status.set_text_content(Some("Composing search text…"));return;
        }
        let Some(p)=a.query.as_deref().and_then(|q|page(&a.observation.catalog,q,a.number)) else{
            self.results.set_text_content(None);self.disable(&self.previous,true);self.disable(&self.next,true);
            self.status.set_text_content(Some("Search is limited to 256 UTF-8 bytes. Nothing was truncated or selected."));
            return;
        };
        self.results.set_inner_html(&rows(&a.observation.catalog,&a.observation.scope.model,&p).into_string());
        let Some(emitted)=self.capture_rows(&p) else{
            self.results.set_text_content(None);self.disable(&self.previous,true);self.disable(&self.next,true);
            self.status.set_text_content(Some("Model result view changed. Close and open it again."));
            return;
        };
        self.emitted.replace(emitted);
        let end=p.start+p.indices.len();
        self.status.set_text_content(Some(&format!(
            "{} matching models in the last accepted local Codex observation; page {}–{}. ObservedAtMs: {} (UTC epoch milliseconds, not a live availability check).",
            p.total, if p.total==0 {0}else{p.start+1},end,a.observation.catalog.observed_at_ms)));
        self.disable(&self.previous,a.number==0);self.disable(&self.next,end>=p.total);
    }

    fn open(self:&Rc<Self>) {
        if !self.owns() || !visible(&self.title) || !may_interact() { self.retire();return; }
        let Some(observation)=capture().filter(|o|self.displayed_matches(o)) else {self.retire();return;};
        if self.bump().is_none(){self.retire();return;}
        self.query.set_value("");self.query.set_disabled(false);
        if self.root.set_attribute("open","").is_err(){self.retire();return;}
        self.active.replace(Some(Active{observation,query:Some(String::new()),number:0}));
        self.paint();
        // The disclosure keeps summary focus; the actual Tab order remains
        // native. Do not force focus into a replaced field on a poll.
    }

    fn input(self:&Rc<Self>,event:&Event) {
        event.stop_propagation();
        if !event.is_trusted() || !event.target().is_some_and(|node|
            node.dyn_into::<Element>().ok().is_some_and(|e|e.is_same_node(Some(&self.query))))
            || !self.current_active() || !may_interact()
        {self.retire();return;}
        if self.composing.get(){self.paint();return;}
        let value=bounded_query(&self.query);
        let mut active=self.active.borrow_mut();let Some(a)=active.as_mut() else{return;};
        if a.query==value{return;}
        if self.bump().is_none(){drop(active);self.retire();return;}
        a.query=value;a.number=0;drop(active);self.paint();
    }

    fn composition(self:&Rc<Self>,event:&Event,start:bool) {
        event.stop_propagation();
        if !event.is_trusted() || !event.target().is_some_and(|node|
            node.dyn_into::<Element>().ok().is_some_and(|e|e.is_same_node(Some(&self.query))))
            || !self.current_active() || !may_interact()
        {self.retire();return;}
        self.composing.set(start);
        if self.bump().is_none(){self.retire();return;}
        if start {self.paint();}
        else {
            if let Some(a)=self.active.borrow_mut().as_mut(){
                a.query=bounded_query(&self.query);a.number=0;
            }
            self.paint();
        }
    }

    fn capture_rows(&self,p:&Page)->Option<Vec<Emitted>>{
        let nodes=self.results.query_selector_all("button[data-model-finder-slot]").ok()?;
        if nodes.length() as usize!=p.indices.len(){return None;}
        let mut emitted=Vec::with_capacity(p.indices.len());
        for (at,index) in p.indices.iter().copied().enumerate(){
            let candidate=nodes.item(u32::try_from(at).ok()?)?.dyn_into::<Element>().ok()?;
            if !button(&candidate)||candidate.get_attribute("data-model-finder-slot").as_deref()!=Some(index.to_string().as_str()){return None;}
            let row=candidate.parent_element().filter(|el|el.tag_name()=="LI")?;
            let list=row.parent_element().filter(|el|el.tag_name()=="UL")?;
            if list.parent_element().as_ref()!=Some(&self.results){return None;}
            let text=row.text_content()?;
            emitted.push(Emitted{index,button:candidate,row,text});
        }
        Some(emitted)
    }

    fn exact_result(&self,clicked:&Element)->Option<usize>{
        if !button(clicked) || clicked.has_attribute("disabled") || !visible(clicked) {return None;}
        let text=clicked.get_attribute("data-model-finder-slot")?;
        let index=text.parse::<usize>().ok()?;if index.to_string()!=text{return None;}
        let active=self.active.borrow();let a=active.as_ref()?;
        if self.composing.get() || a.query!=bounded_query(&self.query){return None;}
        let p=page(&a.observation.catalog,a.query.as_deref()?,a.number)?;
        let at=p.indices.iter().position(|i|*i==index)?;
        let nodes=self.results.query_selector_all("button[data-model-finder-slot]").ok()?;
        let emitted=self.emitted.borrow();
        if nodes.length() as usize!=p.indices.len() || emitted.len()!=p.indices.len(){return None;}
        let exact=emitted.get(at)?;
        let current=nodes.item(u32::try_from(at).ok()?)?.dyn_into::<Element>().ok()?;
        (exact.index==index && current.is_same_node(Some(clicked))
            && exact.button.is_same_node(Some(clicked)) && clicked.parent_element().as_ref()==Some(&exact.row)
            && exact.row.text_content().as_deref()==Some(exact.text.as_str())).then_some(index)
    }

    fn choose(self:&Rc<Self>,clicked:Element) {
        let Some(index)=self.exact_result(&clicked) else{
            if clicked.has_attribute("data-model-finder-slot"){self.retire();}return;
        };
        let Some(serial)=self.bump() else{self.retire();return;};
        let m=Rc::clone(self);
        let focus_at_click=document().active_element();
        // Never replace an editing/composing ordinary chat field in
        // response to a deferred finder action. Actual button activation
        // or focus retained inside this same disclosure is sufficient.
        if !focus_at_click.as_ref().is_some_and(|el|self.root.contains(Some(el))){return;}
        // No DOM redraw/drop or setting change until the trusted listener
        // returns. A later click, edit, navigation or generation supersedes.
        spawn_local(async move{
            if m.serial.get()!=serial || !m.current_active() || !may_interact()
                || m.exact_result(&clicked)!=Some(index)
                || document().active_element()!=focus_at_click{return;}
            let active=m.active.borrow();let Some(a)=active.as_ref() else{return;};
            let Some(row)=a.observation.catalog.models.get(index) else{return;};
            let restore=document().active_element().as_ref()==Some(&clicked);
            let accepted_scope=a.observation.scope.clone();let accepted_id=row.id.clone();
            let result=SESSION.with_borrow_mut(|s|{
                if !matches_observation(s,&a.observation){return None;}
                let w=s.data.as_ref()?;
                s.chat.choose_local_finder(w,a.observation.scope.generation,&a.observation.catalog,&row.id)
            });
            drop(active);
            match result {
                Some(false)=>{
                    m.status.set_text_content(Some("Already selected. Model and effort are unchanged."));
                }
                Some(true)=>{
                    // Same existing Direct model semantics; repaint only
                    // after the exact different choice commits.
                    super::render_controls();
                    let same_choice=SESSION.with_borrow(|s|{
                        allowed_state(s).is_some_and(|(w,generation,_)|{
                            let mut expected=accepted_scope.clone();
                            expected.model=accepted_id.clone();expected.effort.clear();
                            scope(s,w,generation)==expected
                        })
                    });
                    if restore && same_choice && document().active_element().is_some_and(|e|e.tag_name()=="BODY")
                        && may_interact() {
                        if let Some(control)=unique("chat-model").and_then(|e|e.dyn_into::<HtmlSelectElement>().ok())
                            .filter(|e| !e.disabled() && e.value()==accepted_id
                                && e.form().is_some_and(|form|form.matches("#chat-controls > form.composer.chat-composer[data-action='chat.send']").unwrap_or(false))
                                && visible(e.unchecked_ref())) {
                            let options=web_sys::FocusOptions::new();options.set_prevent_scroll(true);
                            let _=control.focus_with_options(&options);
                        }
                    }
                }
                None=>m.retire(),
            }
        });
    }

    fn click(self:&Rc<Self>,event:&Event){
        event.stop_propagation();
        let Some(target)=event.target().and_then(|v|v.dyn_into::<Element>().ok()) else{return;};
        if let Some(summary)=target.closest("summary").ok().flatten()
            .filter(|node|self.root.contains(Some(node)))
        {
            // Prevent native details toggle even when the old captured
            // title was replaced while closed, before the next sync.
            event.prevent_default();
            let captured=summary.is_same_node(Some(&self.title));
            let current=event.is_trusted() && same(&self.root,ROOT)
                && self.root.tag_name()=="DETAILS" && same(&summary,TITLE)
                && summary.parent_element().as_ref()==Some(&self.root)
                && visible(&summary);
            match summary_intent(event.is_trusted(),current,captured,
                current && captured && self.owns())
            {
                SummaryIntent::Retire=>self.retire(),
                SummaryIntent::Repair=>self.repair(),
                SummaryIntent::Toggle=>{
                    if self.root.has_attribute("open"){self.retire();}else{self.open();}
                }
            }
            return;
        }
        let Some(clicked)=target.closest("button").ok().flatten() else{return;};
        event.prevent_default();
        if !event.is_trusted() || !self.current_active() || !may_interact() || !button(&clicked)
            || clicked.has_attribute("disabled") || !visible(&clicked) || self.composing.get()
        {return;}
        if clicked==self.previous || clicked==self.next {
            let mut active=self.active.borrow_mut();let Some(a)=active.as_mut() else{return;};
            if a.query!=bounded_query(&self.query){drop(active);self.retire();return;}
            let Some(query)=a.query.as_deref() else{return;};
            let next=if clicked==self.previous {a.number.checked_sub(1)}else{a.number.checked_add(1)};
            let Some(number)=next.filter(|n|page(&a.observation.catalog,query,*n).is_some()) else{return;};
            if self.bump().is_none(){drop(active);self.retire();return;}
            a.number=number;drop(active);self.paint();
        }else{
            self.choose(clicked);
        }
    }

    fn bind<F>(self:&Rc<Self>,target:EventTarget,name:&'static str,f:F)->bool
        where F:Fn(&Rc<Self>,&Event)+'static
    {
        let weak=Rc::downgrade(self);
        let callback=Closure::wrap(Box::new(move|ev:Event|{
            if let Some(m)=weak.upgrade(){f(&m,&ev);}
        })as Box<dyn FnMut(Event)>);
        if target.add_event_listener_with_callback(name,callback.as_ref().unchecked_ref()).is_err(){return false;}
        self.listeners.borrow_mut().push(Listener{target,name,callback});true
    }

    fn attach(self:&Rc<Self>)->bool{
        let root=self.root.clone().unchecked_into::<EventTarget>();
        let Some(window)=web_sys::window() else{return false;};
        if !self.bind(root.clone(),"click",|m,e|m.click(e))
            || !self.bind(root.clone(),"input",|m,e|m.input(e))
            || !self.bind(root.clone(),"change",|m,e|m.input(e))
            || !self.bind(root.clone(),"submit",|_,e|{e.stop_propagation();e.prevent_default();})
            || !self.bind(root.clone(),"compositionstart",|m,e|m.composition(e,true))
            || !self.bind(root.clone(),"compositionend",|m,e|m.composition(e,false))
            || !self.bind(root.clone(),"keydown",|_,e|{
                // Never enter the document global chat shortcut handler.
                // Preserve native editing, Tab and IME default actions
                // including isComposing/229; buttons activate natively.
                e.stop_propagation();
            })
            || !self.bind(root,"toggle",|m,_|{
                // Programmatic details.open changes can produce trusted
                // toggle events. They can only retire, never grant a view.
                if !m.root.has_attribute("open") || m.active.borrow().is_none(){m.retire();}
            })
        {return false;}
        let window=window.unchecked_into::<EventTarget>();
        for name in ["dreaming:provider-preflight","dreaming:provider-cancel","dreaming:provider-committed",
            "dreaming:project-preflight","dreaming:project-cancel"]{
            if !self.bind(window.clone(),name,|m,_|m.retire()){return false;}
        }
        true
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) fn retire() {
    // Unopened finder does not allocate a catalog or scan the DOM here.
    if let Some(m)=MOUNT.with_borrow(|m|m.clone()){m.retire();}
}

#[cfg(target_arch = "wasm32")]
pub(super) fn detach() {
    if let Some(m)=MOUNT.with_borrow_mut(Option::take){
        m.retire();m.live.set(false);
        // Exact listener RAII, including removal after an in-flight callback.
        spawn_local(async move{drop(m);});
    }
}

#[cfg(target_arch = "wasm32")]
pub(super) fn sync() {
    let old=MOUNT.with_borrow(Clone::clone);
    if let Some(m)=old {
        let open=m.active.borrow().is_some();
        // Closed/disused disclosure checks every retained member by cheap
        // fixed-ID identity. Replaced children must detach/rebind rather
        // than leave a permanently inert old mount. Full uniqueness is
        // rechecked before trusted open and every active action/read.
        if !open && !m.root.has_attribute("open") && m.retained_closed_nodes(){return;}
        if m.same_nodes(){
            let query_current=m.active.borrow().as_ref().is_none_or(|a|
                m.composing.get() || a.query==bounded_query(&m.query));
            if !open || !m.current_active() || !query_current{m.retire();}
            // A matching accepted poll never repaints the existing query,
            // selection, caret, page or mounted results.
            return;
        }
        detach();
    }
    if element(ROOT).is_none(){return;}
    let Some(m)=Mount::find() else{return;};
    if !m.attach(){
        // Drop removes every already attached listener on partial failure.
        m.scrub();m.live.set(false);return;
    }
    m.scrub();MOUNT.replace(Some(m));
}

#[cfg(test)]
mod tests{
    use super::*;
    use serde_json::json;
    fn catalog(count:usize)->LocalCatalog{
        let rows=(0..count).map(|i|json!({"id":format!("model-{i:03}"),
            "displayName":if i%2==0{"Shared label"}else{"Other 🦀"},
            "reasoning":if i%2==0{vec!["low","high"]}else{vec!["medium"]},
            "defaultReasoning":if i%2==0{Some("high")}else{None}})).collect::<Vec<_>>();
        LocalCatalog::from_reply(&json!({"projectId":"p","revision":3,"localCodex":{
            "source":"codex-app-server","status":"available","observedAtMs":10,"models":rows}}),"p",3).unwrap()
    }
    #[test]
    fn finder_literal_duplicate_names_efforts_and_full_ids(){
        let c=catalog(8);
        assert!(page(&c,"shared LABEL",0).unwrap().indices==vec![0,2,4,6]);
        assert!(page(&c,"HIGH",0).unwrap().indices==vec![0,2,4,6]);
        assert!(page(&c,"🦀",0).unwrap().indices==vec![1,3,5,7]);
        assert!(page(&c,"model-003",0).unwrap().indices==vec![3]);
        for query in [".*","[model]","model-00 "," Shared label"]{
            assert!(page(&c,query,0).unwrap().indices.is_empty());
        }
        let p=page(&c,"Shared",0).unwrap();let html=rows(&c,"model-000",&p).into_string();
        assert!(html.contains("model-000")&&html.contains("model-002"));
        assert!(html.contains("Keep current model")&&html.contains("Choose this model"));
        assert!(html.contains("low, high")&&html.contains("Default: high"));
        assert!(!html.contains("data-action")&&!html.contains("data-model-finder-slot=\"model-"));
    }
    #[test]
    fn finder_byte_budget_and_stable_pages_do_not_wrap_or_truncate(){
        let c=catalog(256);
        assert!(page(&c,&"🦀".repeat(64),0).is_some());
        assert!(page(&c,&"🦀".repeat(65),0).is_none());
        for n in 0..13{
            let p=page(&c,"",n).unwrap();assert_eq!(p.total,256);assert_eq!(p.start,n*20);
            assert_eq!(p.indices,(n*20..(n*20+20).min(256)).collect::<Vec<_>>());
        }
        assert!(page(&c,"",13).is_none()&&page(&c,"none",1).is_none());
        assert!(page(&c,"none",0).unwrap().indices.is_empty());
        assert!(page(&c,"",usize::MAX).is_none());
    }
    #[test]
    fn finder_invalid_observation_or_visual_ambiguity_never_offers_candidate(){
        let mut c=catalog(2);c.models[1].id=c.models[0].id.clone();
        assert!(page(&c,"",0).is_none());
        let mut c=catalog(2);c.models[1].display_name="hidden\u{202e}label".into();
        assert!(page(&c,"",0).is_none());
        let mut c=catalog(2);c.observed_at_ms=0;assert!(page(&c,"",0).is_none());
        let mut c=catalog(2);c.models.clear();assert!(page(&c,"",0).is_none());
    }

    #[test]
    fn finder_visible_exact_escape_disambiguates_invisible_and_literal_ids(){
        let mut c=catalog(5);
        c.models[0].id="model-a".into();
        c.models[1].id="model-\u{200b}a".into();
        c.models[2].id="model-\u{2060}a".into();
        c.models[3].id=r"model-\u{200b}a".into();
        c.models[4].id="model-\u{00ad}\u{034f}a".into();
        for row in &mut c.models {row.display_name="Same label".into();}
        assert!(page(&c,"model-",0).unwrap().indices==vec![0,1,2,3,4]);
        assert!(escaped_id(&c.models[0].id).is_none());
        assert_eq!(escaped_id(&c.models[1].id).as_deref(),Some(r"model-\u{200b}a"));
        assert_eq!(escaped_id(&c.models[2].id).as_deref(),Some(r"model-\u{2060}a"));
        assert_eq!(escaped_id(&c.models[3].id).as_deref(),Some(r"model-\\u{200b}a"));
        assert_eq!(escaped_id(&c.models[4].id).as_deref(),Some(r"model-\u{00ad}\u{034f}a"));
        let p=page(&c,"",0).unwrap();
        let html=rows(&c,&c.models[1].id,&p).into_string();
        for exact in [r"model-\u{200b}a",r"model-\u{2060}a",r"model-\\u{200b}a",r"model-\u{00ad}\u{034f}a"]{
            assert!(html.contains(exact),"{exact}");
        }
        assert_eq!(html.matches("Keep current model").count(),1);
        assert_eq!(html.matches("Exact escaped ID: ").count(),4);
    }
    #[test]
    fn finder_closed_members_require_all_actual_identity_tokens(){
        // Pure identity model only; real DOM replacement/RAII still NOT_RUN.
        let expected=[1u64,2,3,4,5,6,7,8];
        let actual=expected.map(Some);
        assert!(closed_members_match(&expected,&actual));
        for index in 0..expected.len(){
            let mut replaced=actual;replaced[index]=Some(99);
            assert!(!closed_members_match(&expected,&replaced));
            let mut missing=actual;missing[index]=None;
            assert!(!closed_members_match(&expected,&missing));
        }
        assert!(!closed_members_match(&expected,&actual[..1]));
        // Replacement of slot 1 (the captured title) before any poll:
        // the new exact direct title can repair only, never toggle/open.
        // A second explicit event on the newly captured current title can.
        let mut replaced_title=actual;replaced_title[1]=Some(99);
        assert!(!closed_members_match(&expected,&replaced_title));
        assert_eq!(summary_intent(true,true,false,false),SummaryIntent::Repair);
        assert_eq!(summary_intent(true,true,true,false),SummaryIntent::Repair);
        assert_eq!(summary_intent(true,true,true,true),SummaryIntent::Toggle);
        // Exhaust all model combinations: an untrusted or non-current
        // title (wrong root, duplicate, nested, detached/hidden) is inert
        // even if a caller claimed capture or mount ownership.
        for trusted in [false,true]{for current in [false,true]{
            for captured in [false,true]{for owned in [false,true]{
                let expected=if !trusted||!current{SummaryIntent::Retire}
                    else if !captured||!owned{SummaryIntent::Repair}
                    else{SummaryIntent::Toggle};
                assert_eq!(summary_intent(trusted,current,captured,owned),expected);
            }}
        }}
    }

    // Use the same accepted catalog boundary as production, not only a
    // mutated already-valid fixture. Every model has an identical display label.
    fn ids_catalog(ids:&[&str])->LocalCatalog{
        let rows=ids.iter().map(|id|json!({"id":id,"displayName":"Same label",
            "reasoning":["low","high"],"defaultReasoning":"high"})).collect::<Vec<_>>();
        LocalCatalog::from_reply(&json!({"projectId":"p","revision":3,"localCodex":{
            "source":"codex-app-server","status":"available","observedAtMs":10,"models":rows}}),"p",3).unwrap()
    }

    #[test]
    fn finder_visible_ascii_spaces_are_exact_and_literal_escape_distinct(){
        let ids=["model a","model  a",r"model\u{0020}a","model-a"];
        let c=ids_catalog(&ids);
        assert_eq!(c.models.iter().map(|m|m.id.as_str()).collect::<Vec<_>>(),ids);
        assert_eq!(escaped_id(ids[0]).as_deref(),Some(r"model\u{0020}a"));
        assert_eq!(escaped_id(ids[1]).as_deref(),Some(r"model\u{0020}\u{0020}a"));
        assert_eq!(escaped_id(ids[2]).as_deref(),Some(r"model\\u{0020}a"));
        assert!(escaped_id(ids[3]).is_none());
        let p=page(&c,"",0).unwrap();
        assert_eq!(p.indices,vec![0,1,2,3]);
        assert_eq!(page(&c,"model  a",0).unwrap().indices,vec![1]);
        assert_eq!(page(&c,r"model\u{0020}a",0).unwrap().indices,vec![2]);
        let html=rows(&c,ids[1],&p).into_string();
        for exact in [r"model\u{0020}a",r"model\u{0020}\u{0020}a",r"model\\u{0020}a"] {
            assert!(html.contains(&format!("Exact escaped ID: <code dir=\"ltr\">{exact}</code>")),"{exact}");
        }
        assert_eq!(html.matches("Exact escaped ID: ").count(),3);
        assert_eq!(html.matches("Keep current model").count(),1);
        assert!(html.contains("data-model-finder-slot=\"1\">Keep current model"));
        assert!(!html.contains("data-action"));
        assert_eq!(c.models.iter().map(|m|m.id.as_str()).collect::<Vec<_>>(),ids);
    }

    #[test]
    fn finder_mixed_invisible_and_ascii_spaces_never_rewrite_raw_selection(){
        let ids=["model \u{200b} a","model \u{200b}  a","model\u{00a0}a",
            r"model\u{0020}\u{200b}\u{0020}a","model-\u{200b}a","model-a"];
        let c=ids_catalog(&ids);
        let exact=[r"model\u{0020}\u{200b}\u{0020}a",
            r"model\u{0020}\u{200b}\u{0020}\u{0020}a",
            r"model\u{00a0}a",r"model\\u{0020}\\u{200b}\\u{0020}a",r"model-\u{200b}a"];
        for (raw,visible) in ids[..5].iter().zip(exact) {
            assert_eq!(escaped_id(raw).as_deref(),Some(visible));
        }
        assert!(escaped_id(ids[5]).is_none());
        let all=page(&c,"",0).unwrap();
        assert_eq!(all.indices,vec![0,1,2,3,4,5]);
        // Every distinct canonical current ID has exactly its own selected
        // slot. This only proves pure markup, not an actual DOM gesture.
        for (i,current) in ids.iter().enumerate() {
            let html=rows(&c,current,&all).into_string();
            assert_eq!(html.matches("Keep current model").count(),1);
            assert!(html.contains(&format!("data-model-finder-slot=\"{i}\">Keep current model")));
            assert_eq!(html.matches("Exact escaped ID: ").count(),5);
            for visible in exact {
                assert!(html.contains(&format!("Exact escaped ID: <code dir=\"ltr\">{visible}</code>")),"{visible}");
            }
        }
        assert_eq!(c.models.iter().map(|m|m.id.as_str()).collect::<Vec<_>>(),ids);
    }
}
