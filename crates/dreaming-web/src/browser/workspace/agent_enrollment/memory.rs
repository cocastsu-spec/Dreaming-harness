//! Explicit nested owner-memory subview. Only exact attached controls and
//! the accepted current C1c enrollment may stage a typed host request.
use super::*;
use crate::view::workspace::agent_enrollment::memory::{self as view_memory,Change,Model,Operation,Outcome,Review,Scope};
use dreaming_ui_contract::agent_memory::{ROUTE,MAX_BODY_BYTES,MAX_LIVE,Summary};
use web_sys::Node;
const ENTRY_SLOT:&str="agent-memory-entry-slot";
const PANEL_SLOT:&str="agent-memory-panel-slot";
const PANEL:&str="agent-memory-panel";
const OPEN:&str="agent-memory-open";
const ENTRY_STATUS:&str="agent-memory-entry-status";
const BACK:&str="agent-memory-back";
const LIST:&str="agent-memory-list";
const VIEW:&str="agent-memory-view";
const COPY:&str="agent-memory-copy-draft";
const SAVE:&str="agent-memory-review-save";
const WITHDRAW:&str="agent-memory-review-withdraw";
const PREPARE:&str="agent-memory-prepare-revoke";
const CONFIRM:&str="agent-memory-confirm-action";
const CANCEL:&str="agent-memory-confirm-cancel";
const KEEP:&str="agent-memory-keep";
const DISCARD:&str="agent-memory-discard-action";
const STATUS:&str="agent-memory-status";
const REVISION:&str="agent-memory-revision";
const COUNT:&str="agent-memory-count";
const READ:&str="agent-memory-read";
const READ_LABEL:&str="agent-memory-read-label";
const REVIEW:&str="agent-memory-confirm";
const REVIEW_MESSAGE:&str="agent-memory-confirm-message";
const DISCARD_GROUP:&str="agent-memory-discard";
const BUTTONS:[&str;12]=[OPEN,BACK,LIST,VIEW,COPY,SAVE,WITHDRAW,PREPARE,CONFIRM,CANCEL,KEEP,DISCARD];
const CHANGED:&str="Project, conversation or enrollment changed. Close and reopen Project actions before checking again.";
const UNCONFIRMED:&str="Statement or enrollment change not confirmed. It may have been committed. Refresh the list before deciding whether to try again.";

fn available()->bool{SESSION.with_borrow(view_memory::available)}
pub(super) fn supported()->bool{available()}
// A selected row remains visible while intentionally disabled by a
// pending Read or withdrawal confirmation. Action buttons still require
// the separate enabled visibility predicate.
fn row_visible(el:&Element)->bool{
    el.is_connected() && matches!(el.closest("[hidden], [inert], [aria-hidden=true]"),Ok(None))
        && el.dyn_ref::<HtmlElement>().is_some_and(|e|e.offset_width()>0 && e.offset_height()>0)
}
fn visible(el:&Element)->bool{!el.has_attribute("disabled")&&row_visible(el)}
fn button(el:&Element)->bool{el.tag_name()=="BUTTON" && el.get_attribute("type").as_deref()==Some("button") && !el.has_attribute("data-action")}

// Each accepted render owns only its bounded static row shape and exact
// original Text node handles. Even a separately retained detached preview
// descendant is scrubbed before replacing the list; no old row is cached.
struct OwnedRow{
    stage:Element,row:Element,control:Element,ordinal:Element,preview:Element,text_nodes:Vec<Node>,
}
impl OwnedRow{
    fn capture(stage:&Element,row:Element,slot:usize)->Option<Self>{
        if row.parent_element().as_ref()!=Some(stage)||row.tag_name()!="P"||row.children().length()!=1{return None;}
        let control=row.first_element_child()?;
        if !button(&control)||control.get_attribute("data-memory-slot").as_deref()!=Some(slot.to_string().as_str())||control.children().length()!=2{return None;}
        let ordinal=control.children().item(0)?;let preview=control.children().item(1)?;
        if ordinal.tag_name()!="BDI"||ordinal.get_attribute("dir").as_deref()!=Some("ltr")||preview.tag_name()!="BDI"
            ||ordinal.children().length()!=0||preview.children().length()!=0{return None;}
        let mut text_nodes=Vec::new();
        // The static shape has only these four element containers. Bound
        // every child scan; retain text handles, never duplicate raw text.
        for parent in [&row,&control,&ordinal,&preview]{
            let nodes=parent.child_nodes();if nodes.length()>8{return None;}
            for i in 0..nodes.length(){let node=nodes.item(i)?;if node.node_type()==Node::TEXT_NODE{text_nodes.push(node);}}
        }
        Some(Self{stage:stage.clone(),row,control,ordinal,preview,text_nodes})
    }
    fn current(&self,results:&Element)->bool{
        results.children().length()==1&&results.first_element_child().as_ref()==Some(&self.stage)
            &&self.stage.parent_element().as_ref()==Some(results)&&self.row.parent_element().as_ref()==Some(&self.stage)
            &&self.control.parent_element().as_ref()==Some(&self.row)&&self.row.children().length()==1
            &&self.control.children().length()==2&&self.control.children().item(0).as_ref()==Some(&self.ordinal)
            &&self.control.children().item(1).as_ref()==Some(&self.preview)
            &&self.control.is_connected()&&self.ordinal.children().length()==0&&self.preview.children().length()==0
    }
    fn scrub(self){
        // Wipe original Text values first, including nodes reparented or
        // retained independently from the old row and preview elements.
        for node in &self.text_nodes{node.set_node_value(Some(""));}
        self.ordinal.set_text_content(None);self.preview.set_text_content(None);
        let _=self.control.set_attribute("disabled","");
        let _=self.control.remove_attribute("data-memory-slot");
        let _=self.control.remove_attribute("aria-pressed");
        self.control.set_text_content(None);self.row.set_text_content(None);
    }
}

#[derive(Clone)]
struct Dom{
    entry:Element,slot:Element,panel:Element,fields:Vec<(&'static str,Element)>,draft:HtmlTextAreaElement,body:HtmlTextAreaElement,results:Element,
    rows:Rc<RefCell<Vec<OwnedRow>>>,
}
impl Dom{
    fn capture(dialog:&HtmlDialogElement,parent:&Nodes)->Option<Self>{
        let entry=unique(dialog,ENTRY_SLOT)?;let slot=unique(dialog,PANEL_SLOT)?;
        let direct=|e:&Element|e.parent_element().is_some_and(|p|p==parent.panel);
        if !direct(&entry)||!direct(&slot)||!entry.has_attribute("hidden")||!entry.has_attribute("inert")
            ||!slot.has_attribute("hidden")||!slot.has_attribute("inert")||entry.first_child().is_some()||slot.first_child().is_some(){return None;}
        // Only static independently reviewed markup. No raw identity or body.
        entry.set_inner_html(&view_memory::entry().into_string());slot.set_inner_html(&view_memory::panel().into_string());
        let result=(||{
            let panel=unique(dialog,PANEL)?;if panel.parent_element().as_ref()!=Some(&slot){return None;}
            let mut fields=Vec::new();
            for id in BUTTONS.into_iter().chain([ENTRY_STATUS,STATUS,REVISION,COUNT,READ,READ_LABEL,REVIEW,REVIEW_MESSAGE,DISCARD_GROUP]){
                let el=unique(dialog,id)?;let group=if matches!(id,OPEN|ENTRY_STATUS){&entry}else{&panel};
                if !group.contains(Some(&el)) || (BUTTONS.contains(&id)&&!button(&el)){return None;}fields.push((id,el));
            }
            let draft=unique(dialog,"agent-memory-draft")?.dyn_into::<HtmlTextAreaElement>().ok()?;
            let body=unique(dialog,"agent-memory-body")?.dyn_into::<HtmlTextAreaElement>().ok()?;
            let results=unique(dialog,"agent-memory-results")?;
            if !panel.contains(Some(&draft))||!panel.contains(Some(&body))||!panel.contains(Some(&results))||!body.read_only(){return None;}
            Some(Self{entry:entry.clone(),slot:slot.clone(),panel,fields,draft,body,results,rows:Rc::new(RefCell::new(Vec::new()))})
        })();
        if result.is_none(){entry.set_text_content(None);slot.set_text_content(None);}result
    }
    fn get(&self,id:&str)->Option<&Element>{self.fields.iter().find(|(key,_)|*key==id).map(|(_,e)|e)}
    fn live(&self,dialog:&HtmlDialogElement,parent:&Nodes)->bool{
        parent.live(dialog)&&unique(dialog,ENTRY_SLOT).as_ref()==Some(&self.entry)&&unique(dialog,PANEL_SLOT).as_ref()==Some(&self.slot)
            && self.entry.parent_element().as_ref()==Some(&parent.panel)&&self.slot.parent_element().as_ref()==Some(&parent.panel)
            && unique(dialog,PANEL).as_ref()==Some(&self.panel)&&self.panel.parent_element().as_ref()==Some(&self.slot)
            && self.fields.iter().all(|(id,e)|e.is_connected()&&unique(dialog,id).as_ref()==Some(e)
                && (if matches!(*id,OPEN|ENTRY_STATUS){&self.entry}else{&self.panel}).contains(Some(e))&&(!BUTTONS.contains(id)||button(e)))
            && unique(dialog,"agent-memory-draft").and_then(|e|e.dyn_into::<HtmlTextAreaElement>().ok()).as_ref()==Some(&self.draft)&&self.panel.contains(Some(&self.draft))
            && unique(dialog,"agent-memory-body").and_then(|e|e.dyn_into::<HtmlTextAreaElement>().ok()).as_ref()==Some(&self.body)&&self.panel.contains(Some(&self.body))&&self.body.read_only()
            && unique(dialog,"agent-memory-results").as_ref()==Some(&self.results)&&self.panel.contains(Some(&self.results))
    }
    fn install_rows(&self,notes:&[Summary],selected:Option<usize>,locked:bool)->bool{
        self.clear_rows();
        if notes.len()>MAX_LIVE{return false;}
        // Validate the finite static output in an unattached staging
        // container before exposing any private preview in the live DOM.
        let Ok(stage)=document().create_element("div") else{return false;};
        stage.set_inner_html(&view_memory::rows(notes,selected,locked).into_string());
        if stage.children().length() as usize!=notes.len().max(1){return false;}
        let mut owned=Vec::with_capacity(notes.len());
        for i in 0..notes.len(){
            let Some(node)=u32::try_from(i).ok().and_then(|i|stage.children().item(i)) else{return false;};
            let Some(row)=OwnedRow::capture(&stage,node,i) else{return false;};owned.push(row);
        }
        // Publish the exact identity registry before attaching its root.
        *self.rows.borrow_mut()=owned;
        if self.results.append_child(&stage).is_err(){self.clear_rows();return false;}
        true
    }
    fn enabled(&self,id:&str,value:bool){if let Some(e)=self.get(id){let _=e.toggle_attribute_with_force("disabled",!value);}}
    fn show(&self,id:&str,value:bool){if let Some(e)=self.get(id){let _=e.toggle_attribute_with_force("hidden",!value);}}
    fn text(&self,id:&str,value:&str){if let Some(e)=self.get(id){e.set_text_content(Some(value));}}
    fn focus(&self,id:&str){if let Some(e)=self.get(id).and_then(|e|e.dyn_ref::<HtmlElement>()){let o=web_sys::FocusOptions::new();o.set_prevent_scroll(true);let _=e.focus_with_options(&o);}}
    fn feedback(&self,dialog:&HtmlDialogElement,id:&str,value:&str){self.text(id,value);if let Some(e)=self.get(id).filter(|e|matches!(e.closest("[hidden], [inert], [aria-hidden=true]"),Ok(None))){reveal_knowledge(dialog,e);}}
    fn entry_visible(&self,value:bool){let _=self.entry.toggle_attribute_with_force("hidden",!value);let _=self.entry.toggle_attribute_with_force("inert",!value);self.enabled(OPEN,value);}
    fn clear_read(&self){self.body.set_value("");self.text(READ_LABEL,view_memory::UNSELECTED_READ_LABEL);self.show(READ,false);}
    fn clear_review(&self){self.text(REVIEW_MESSAGE,"");self.text(CONFIRM,"Confirm");self.show(REVIEW,false);}
    fn clear_rows(&self){
        let old=std::mem::take(&mut *self.rows.borrow_mut());
        for row in old{row.scrub();}
        self.results.set_text_content(None);
    }
    fn clear_list(&self){self.clear_rows();self.text(REVISION,"");self.show(REVISION,false);self.clear_read();}
    fn scrub(&self){self.clear_list();self.clear_review();self.draft.set_value("");self.draft.set_read_only(true);self.draft.set_disabled(true);self.text(COUNT,"");self.text(STATUS,"");self.text(ENTRY_STATUS,"");self.show(DISCARD_GROUP,false);let _=self.panel.remove_attribute("aria-busy");for id in BUTTONS{self.enabled(id,false);}self.entry_visible(false);}
    fn focus_row(&self,dialog:&HtmlDialogElement,slot:usize){
        let row=self.rows.borrow().get(slot).map(|r|r.control.clone());
        if let Some(row)=row.filter(|e|self.exact_slot(e)==Some(slot)&&visible(e)){
            if let Some(e)=row.dyn_ref::<HtmlElement>(){let o=web_sys::FocusOptions::new();o.set_prevent_scroll(true);let _=e.focus_with_options(&o);}
            reveal_knowledge(dialog,&row);
        }
    }
    fn focus_body(&self,dialog:&HtmlDialogElement){
        let o=web_sys::FocusOptions::new();o.set_prevent_scroll(true);let _=self.body.focus_with_options(&o);reveal_knowledge(dialog,&self.body);
    }
    fn exact_slot(&self,el:&Element)->Option<usize>{
        if !button(el)||!self.results.contains(Some(el)){return None;}
        let value=el.get_attribute("data-memory-slot")?;let i=value.parse::<usize>().ok()?;
        if value!=i.to_string(){return None;}
        let owned=self.rows.borrow();let row=owned.get(i)?;
        if row.control!=*el||!row.current(&self.results){return None;}
        let mounted=self.results.query_selector_all("button[data-memory-slot]").ok()?;
        if mounted.length() as usize!=owned.len(){return None;}
        let n=mounted.item(u32::try_from(i).ok()?)?;
        n.is_same_node(Some(el)).then_some(i)
    }
    fn selected_row(&self,slot:usize,count:usize)->Option<Element>{
        if count==0||count>MAX_LIVE||slot>=count{return None;}
        let owned=self.rows.borrow();if owned.len()!=count{return None;}
        let mounted=self.results.query_selector_all("button[data-memory-slot]").ok()?;
        if mounted.length() as usize!=count{return None;}
        // Verify exact accepted row order, identity and one pressed row,
        // not DOM-discovered slot text alone. Bounded by MAX_LIVE.
        for (i,row) in owned.iter().enumerate(){
            if !button(&row.control)||!row.current(&self.results)
                ||row.control.get_attribute("data-memory-slot").as_deref()!=Some(i.to_string().as_str())
                ||row.control.get_attribute("aria-pressed").as_deref()!=Some(if i==slot{"true"}else{"false"}){return None;}
            let n=mounted.item(u32::try_from(i).ok()?)?;
            if !n.is_same_node(Some(&row.control)){return None;}
        }
        let control=owned.get(slot)?.control.clone();row_visible(&control).then_some(control)
    }
}
#[derive(PartialEq)]
struct ReadRow{slot:usize,count:usize,control:Element}
struct CoveredInner{node:Element,hidden:Option<String>,inert:Option<String>}
impl CoveredInner{
    fn same(&self,parent:&Nodes)->bool{self.node.is_connected()&&self.node.parent_element().as_ref()==Some(&parent.panel)}
    fn exact_hidden(&self,parent:&Nodes)->bool{self.same(parent)&&self.node.get_attribute("hidden").as_deref()==Some("")&&self.node.get_attribute("inert").as_deref()==Some("")}
    fn restore(&self,parent:&Nodes)->bool{self.same(parent)&&attr(&self.node,"hidden",&self.hidden)&&attr(&self.node,"inert",&self.inert)}
}
fn cover(dialog:&HtmlDialogElement,parent:&Nodes,dom:&Dom)->Option<Vec<CoveredInner>>{
    if !dom.live(dialog,parent)||!dom.slot.has_attribute("hidden")||!dom.slot.has_attribute("inert"){return None;}
    let children=parent.panel.children();if children.length()>24{return None;}
    let mut out=Vec::new();for i in 0..children.length(){let node=children.item(i)?;if node==dom.slot{continue;}
        out.push(CoveredInner{hidden:node.get_attribute("hidden"),inert:node.get_attribute("inert"),node});}
    if out.is_empty()||!out.iter().any(|c|c.node==dom.entry){return None;}
    for (i,c) in out.iter().enumerate(){if c.node.set_attribute("hidden","").is_err()||c.node.set_attribute("inert","").is_err(){for old in &out[..=i]{old.restore(parent);}return None;}}
    if dom.slot.remove_attribute("hidden").is_err()||dom.slot.remove_attribute("inert").is_err(){let _=dom.slot.set_attribute("hidden","");let _=dom.slot.set_attribute("inert","");for c in &out{c.restore(parent);}return None;}
    Some(out)
}
struct Caret{start:u32,end:u32,direction:String,value:String}
impl Caret{
    fn capture(field:&HtmlTextAreaElement)->Option<Self>{let value=field.value();if value.len()>MAX_BODY_BYTES*4{return None;}
        Some(Self{start:field.selection_start().ok()??,end:field.selection_end().ok()??,direction:field.selection_direction().ok()??,value})}
    fn restore(self,field:&HtmlTextAreaElement){if field.value()!=self.value{return;}let o=web_sys::FocusOptions::new();o.set_prevent_scroll(true);let _=field.focus_with_options(&o);let _=field.set_selection_range_with_direction(self.start,self.end,&self.direction);}
}
#[derive(Default)]
struct Child{
    active:bool,scope:Option<Scope>,covered:Vec<CoveredInner>,scroll:i32,model:Model,review:Option<Review>,caret:Option<Caret>,discard:bool,discard_caret:Option<Caret>,mutation:bool,
}
#[derive(Clone)]
pub(super) struct Mount{dom:Dom,state:Rc<RefCell<Child>>}
impl Mount{
    pub(super) fn bind(dialog:&HtmlDialogElement,parent:&Nodes)->Option<Self>{
        if !available(){return None;}let dom=Dom::capture(dialog,parent)?;
        Some(Self{dom,state:Rc::new(RefCell::new(Child::default()))})
    }
    pub(super) fn active(&self)->bool{self.state.borrow().active}
    pub(super) fn live(&self,dialog:&HtmlDialogElement,parent:&Nodes)->bool{self.dom.live(dialog,parent)}
    pub(super) fn sync_entry(&self,parent:&State){
        if self.active(){return;}
        let eligible=available()&&parent.active&&!parent.model.retired()&&!parent.model.pending()&&parent.review.is_none()
            &&parent.context.as_ref().and_then(|c|parent.model.active_identity(c)).is_some();
        self.dom.entry_visible(eligible);
    }
    pub(super) fn retire(&self){
        {let mut c=self.state.borrow_mut();c.model.retire();c.review=None;c.caret=None;c.discard_caret=None;c.discard=false;c.scope=None;c.mutation=false;c.covered.clear();c.active=false;}
        self.dom.scrub();
    }
    // The exact outer+inner owners and current native marker are required
    // before every gesture and on both sides of every async await.
    fn current(&self,dialog:&HtmlDialogElement,parent:&Nodes,state:&Rc<RefCell<State>>)->Option<Scope>{
        let (scope,ok,uncertain)={let c=self.state.borrow();(c.scope.clone(),c.active&&!c.model.retired()&&self.dom.live(dialog,parent)
            &&!self.dom.slot.has_attribute("hidden")&&!self.dom.slot.has_attribute("inert")
            &&c.covered.len()+1==parent.panel.children().length() as usize&&c.covered.iter().all(|n|n.exact_hidden(parent)),c.mutation)};
        let Some(scope)=scope else{return None;};
        if !ok||!available()||!super::current_accepted(dialog,parent,&scope,state){
            super::retire(parent,state);self.dom.feedback(dialog,STATUS,if uncertain{UNCONFIRMED}else{CHANGED});return None;
        }
        Some(scope)
    }
    pub(super) fn scope_sync(&self,dialog:&HtmlDialogElement,parent:&Nodes,state:&Rc<RefCell<State>>){
        if self.active(){if let Some(scope)=self.current(dialog,parent,state){self.dom.enabled(COPY,self.copy_ready(&scope));}}
    }
    pub(super) fn covers(&self,element:&Element)->bool{self.active()&&self.state.borrow().covered.iter().any(|n|n.node.contains(Some(element)))}
    pub(super) fn click(&self,dialog:&HtmlDialogElement,parent:&Nodes,state:&Rc<RefCell<State>>,el:&Element)->bool{
        if !self.active(){
            if self.dom.get(OPEN)!=Some(el){return false;}
            if visible(el){self.enter(dialog,parent,state);}return true;
        }
        // No C1c or covered sibling action may run while child is active,
        // even if an old node's hidden/inert attributes are disturbed.
        if !self.dom.panel.contains(Some(el)){return true;}
        let Some(scope)=self.current(dialog,parent,state) else{return true;};
        if !visible(el){return true;}
        if BUTTONS.contains(&el.id().as_str())&&self.dom.get(&el.id())==Some(el){self.action(dialog,parent,state,&scope,&el.id());}
        else if let Some(slot)=self.dom.exact_slot(el){
            let accepted={let mut c=self.state.borrow_mut();if c.review.is_some()||c.discard||c.model.prepared_count().is_some(){false}else{c.model.select(&scope,slot)}};
            if accepted{
                self.dom.clear_read();
                if self.render_list()&&self.checked_row(&scope).is_some(){self.controls(&scope);self.dom.text(STATUS,"Choose View full statement to read the selected owner statement.");self.dom.focus_row(dialog,slot);}
                else{self.state.borrow_mut().model.clear();self.dom.clear_list();self.controls(&scope);self.dom.feedback(dialog,STATUS,"Could not present the current statement list. Refresh the list.");}
            }
        }
        true
    }
    pub(super) fn input(&self,dialog:&HtmlDialogElement,parent:&Nodes,state:&Rc<RefCell<State>>,field:&HtmlTextAreaElement){
        if !self.active()||*field!=self.dom.draft{return;}
        if let Some(scope)=self.current(dialog,parent,state){self.draft_controls(&scope);}
    }
    fn enter(&self,dialog:&HtmlDialogElement,parent:&Nodes,state:&Rc<RefCell<State>>){
        if !available()||!self.dom.live(dialog,parent){return;}
        // C1c's transient masked hint is not an accepted C2 scope. Wait
        // without altering raw draft, tickets or mounted sibling states.
        if chatting::role_transport_busy(){self.dom.feedback(dialog,ENTRY_STATUS,"Wait for the current chat readback, then open saved statements.");return;}
        let expected=state.borrow().context.clone();let Some(expected)=expected else{return;};
        if !super::current(dialog,parent,&expected,state){return;}
        let identity={let s=state.borrow();if s.review.is_some()||s.model.pending(){None}else{s.model.active_identity(&expected)}};
        let Some(identity)=identity else{return;};
        let Some(covered)=cover(dialog,parent,&self.dom) else{self.dom.feedback(dialog,ENTRY_STATUS,"Could not open saved statements. Close and reopen Project actions.");return;};
        {let mut p=state.borrow_mut();p.model.clear();p.review=None;p.mutation=false;}
        super::clear_review(parent);super::clear_display(parent);
        let scope=Scope{context:expected,identity};
        {let mut c=self.state.borrow_mut();*c=Child{active:true,scope:Some(scope.clone()),covered,scroll:dialog.scroll_top(),..Default::default()};}
        self.dom.clear_list();self.dom.clear_review();self.dom.draft.set_value("");self.dom.show(DISCARD_GROUP,false);
        self.dom.text(STATUS,"Choose List to read the current saved statements.");self.controls(&scope);dialog.set_scroll_top(0);self.dom.focus(LIST);
    }
    fn back(&self,dialog:&HtmlDialogElement,parent:&Nodes,state:&Rc<RefCell<State>>){
        if self.guard(dialog,parent,state,false){return;}
        let Some(_)=self.current(dialog,parent,state) else{return;};
        let (covered,scroll)={let mut c=self.state.borrow_mut();c.model.clear();c.scope=None;c.review=None;c.caret=None;c.discard_caret=None;(std::mem::take(&mut c.covered),c.scroll)};
        let mut restored=self.dom.slot.set_attribute("hidden","").is_ok()&&self.dom.slot.set_attribute("inert","").is_ok();
        for old in &covered{restored=old.restore(parent)&&restored;}
        if !restored{for old in &covered{if old.same(parent){let _=old.node.set_attribute("hidden","");let _=old.node.set_attribute("inert","");}}
            super::retire(parent,state);return;}
        self.dom.scrub();self.state.borrow_mut().active=false;
        {let mut p=state.borrow_mut();p.model.clear();p.review=None;p.mutation=false;}
        super::clear_review(parent);super::clear_display(parent);parent.text(STATUS,"Choose Check enrollment to read the current local record.");
        super::controls(parent,&state.borrow());dialog.set_scroll_top(scroll);parent.focus(CHECK);
    }
    pub(super) fn guard(&self,dialog:&HtmlDialogElement,parent:&Nodes,state:&Rc<RefCell<State>>,_switching:bool)->bool{
        if !self.active(){return false;}
        let Some(scope)=self.current(dialog,parent,state) else{return false;};
        let (pending,review,discard)={let c=self.state.borrow();(c.model.pending(),c.review.is_some()||c.model.prepared_count().is_some(),c.discard)};
        if pending{self.dom.feedback(dialog,STATUS,"Wait for the statement action to settle. Leaving is not cancellation.");return true;}
        if review{self.dom.feedback(dialog,STATUS,"Cancel the statement or enrollment review before leaving.");self.dom.focus(CANCEL);return true;}
        if discard||!self.dom.draft.value().is_empty(){self.offer_discard(dialog,&scope);return true;}
        false
    }
    fn offer_discard(&self,dialog:&HtmlDialogElement,scope:&Scope){
        {let mut c=self.state.borrow_mut();if !c.discard{c.discard_caret=Caret::capture(&self.dom.draft);c.discard=true;}}
        self.controls(scope);self.dom.feedback(dialog,STATUS,"Keep editing or explicitly discard the unsaved statement before continuing.");self.dom.focus(KEEP);
    }
    // Advisory enablement is also rechecked on the exact trusted action.
    // Only the existing private panel owns the source and destination.
    fn copy_ready(&self,scope:&Scope)->bool{
        if BUSY.get()||chatting::role_transport_busy()||rebind::preparing()
            ||!self.dom.body.read_only()||!row_visible(&self.dom.body)
            ||self.dom.draft.disabled()||self.dom.draft.read_only()||!row_visible(&self.dom.draft)
            ||self.checked_row(scope).is_none(){return false;}
        let c=self.state.borrow();
        if !c.active||c.scope.as_ref()!=Some(scope)||c.review.is_some()||c.discard||c.model.prepared_count().is_some(){return false;}
        c.model.copy_viewed_body(scope,&self.dom.body.value(),&self.dom.draft.value()).is_some()
    }
    fn draft_controls(&self,scope:&Scope){
        let c=self.state.borrow();let raw=self.dom.draft.value();let locked=c.model.pending()||c.review.is_some()||c.model.prepared_count().is_some()||c.discard||c.model.ended()||c.model.retired();
        self.dom.draft.set_disabled(c.model.ended()||c.model.retired()||(!c.model.can_save(scope)&&raw.is_empty()&&!c.model.pending()));
        self.dom.draft.set_read_only(locked);self.dom.enabled(SAVE,!locked&&c.model.can_save(scope)&&dreaming_ui_contract::agent_memory::valid_body(&raw));
        self.dom.text(COUNT,&format!("{} / {MAX_BODY_BYTES} UTF-8 bytes{}",raw.len(),if !raw.is_empty()&&!dreaming_ui_contract::agent_memory::valid_body(&raw){" · Unsupported or blank text"}else{""}));
        drop(c);self.dom.enabled(COPY,self.copy_ready(scope));
    }
    fn render_list(&self)->bool{
        let c=self.state.borrow();if let Some((notes,revision,count,_))=c.model.listing(){
            if !self.dom.install_rows(notes,c.model.selected(),c.model.pending()||c.review.is_some()||c.discard){return false;}
            if let Some(epoch)=c.scope.as_ref().and_then(|s|s.identity.epoch()){
                self.dom.text(REVISION,&format!("Enrollment revision {epoch} · memory revision {revision} · {count} live statements"));self.dom.show(REVISION,true);
            }else{self.dom.text(REVISION,"");self.dom.show(REVISION,false);}
        }else{self.dom.clear_list();}
        true
    }
    fn controls(&self,scope:&Scope){
        {let c=self.state.borrow();let active=c.active&&!c.model.retired();let pending=c.model.pending();let review=c.review.is_some()||c.model.prepared_count().is_some();let locked=pending||review||c.discard;
            let _=self.dom.panel.toggle_attribute_with_force("aria-busy",pending);
            // A real pending marker is supplementary; guard uses the model.
            if pending{let _=self.dom.panel.set_attribute("aria-busy","true");}
            self.dom.enabled(BACK,active&&!locked);self.dom.enabled(LIST,active&&!locked&&!c.model.ended());
            self.dom.enabled(VIEW,active&&!locked&&c.model.can_view(scope));self.dom.enabled(WITHDRAW,active&&!locked&&c.model.review_withdraw(scope,&self.dom.body.value()).is_some());
            self.dom.enabled(PREPARE,active&&!locked&&c.model.can_prepare(scope));
            self.dom.show(REVIEW,active&&review&&!c.discard);self.dom.enabled(CONFIRM,active&&review&&!pending&&!c.discard);self.dom.enabled(CANCEL,active&&review&&!pending&&!c.discard);
            self.dom.show(DISCARD_GROUP,active&&c.discard);self.dom.enabled(KEEP,active&&c.discard);self.dom.enabled(DISCARD,active&&c.discard);
            for row in self.dom.rows.borrow().iter(){let _=row.control.toggle_attribute_with_force("disabled",!active||locked||!row.current(&self.dom.results));}
        }
        self.draft_controls(scope);
    }
    fn checked_row(&self,scope:&Scope)->Option<ReadRow>{
        let (slot,count)=self.state.borrow().model.selected_row_slot(scope)?;
        let control=self.dom.selected_row(slot,count)?;Some(ReadRow{slot,count,control})
    }
    fn current_read_row(&self,scope:&Scope,witness:&ReadRow)->bool{
        self.checked_row(scope).as_ref()==Some(witness)
    }
    fn copy_to_draft(&self,dialog:&HtmlDialogElement,scope:&Scope){
        if !self.guard_selected_row(dialog,scope){return;}
        if !self.copy_ready(scope){
            self.draft_controls(scope);
            self.dom.feedback(dialog,STATUS,"Current statement or empty draft could not be verified. Nothing copied or saved.");
            return;
        }
        // No await and no second owner. The exact accepted body is borrowed
        // from the same panel model, then written only to its empty editor.
        let end={
            let c=self.state.borrow();
            let Some(body)=c.model.copy_viewed_body(scope,&self.dom.body.value(),&self.dom.draft.value()) else{return;};
            self.dom.draft.set_value(body);
            if self.dom.draft.value()!=body{
                self.dom.draft.set_value("");
                drop(c);self.draft_controls(scope);
                self.dom.feedback(dialog,STATUS,"Could not copy the exact statement. Nothing copied or saved.");
                return;
            }
            body.encode_utf16().count() as u32
        };
        self.draft_controls(scope);
        let o=web_sys::FocusOptions::new();o.set_prevent_scroll(true);
        let _=self.dom.draft.focus_with_options(&o);
        let _=self.dom.draft.set_selection_range_with_direction(end,end,"none");
        self.dom.feedback(dialog,STATUS,"Copied into the unsaved new statement draft. Not saved. Original unchanged; review and confirm separately to save.");
    }
    fn guard_selected_row(&self,dialog:&HtmlDialogElement,scope:&Scope)->bool{
        if self.checked_row(scope).is_some(){return true;}
        // The exact list/selection/review no longer owns its displayed row.
        // Keep only the unsaved current draft and its exact bounded caret;
        // no token, body, old row, retry or change crosses this failure.
        let draft=self.dom.draft.value();
        let caret={let mut c=self.state.borrow_mut();c.model.clear();c.review=None;c.mutation=false;c.caret.take()};
        let caret=caret.filter(|c|c.value==draft).or_else(||if draft.is_empty(){None}else{Caret::capture(&self.dom.draft)});
        self.dom.clear_list();self.dom.clear_review();self.controls(scope);
        if let Some(c)=caret{c.restore(&self.dom.draft);}else{self.dom.focus(LIST);}
        self.dom.feedback(dialog,STATUS,"Statement selection changed. No request was sent. Refresh the list before reviewing or reading again.");
        false
    }
    fn action(&self,dialog:&HtmlDialogElement,parent:&Nodes,state:&Rc<RefCell<State>>,scope:&Scope,id:&str){
        if self.state.borrow().model.pending(){return;}
        if id==BACK{self.back(dialog,parent,state);return;}
        if (BUSY.get()||chatting::role_transport_busy())&&matches!(id,LIST|VIEW|COPY|SAVE|WITHDRAW|PREPARE|CONFIRM){
            self.dom.feedback(dialog,STATUS,"Wait for the current chat readback. Your statement remains unchanged.");return;
        }
        if self.state.borrow().discard{
            if matches!(id,KEEP|DISCARD){let caret={let mut c=self.state.borrow_mut();c.discard=false;c.discard_caret.take()};
                if id==DISCARD{self.dom.draft.set_value("");}self.controls(scope);
                if id==KEEP{if let Some(c)=caret{c.restore(&self.dom.draft);}}else{self.dom.focus(LIST);}
                self.dom.feedback(dialog,STATUS,if id==KEEP{"Unsaved statement kept."}else{"Unsaved statement discarded. No change was sent."});}
            return;
        }
        if self.state.borrow().review.is_some()||self.state.borrow().model.prepared_count().is_some(){
            match id{
                CANCEL=>{let caret={let mut c=self.state.borrow_mut();c.review=None;c.model.cancel_prepared();c.caret.take()};
                    self.dom.clear_review();self.controls(scope);if let Some(c)=caret{c.restore(&self.dom.draft);}else{self.dom.focus(LIST);}
                    self.dom.feedback(dialog,STATUS,"Review canceled. No change was sent. Refresh if you need a new check.");}
                CONFIRM=>{
                    let withdrawing=self.state.borrow().review.as_ref().is_some_and(|r|r.change==Change::Withdraw);
                    if withdrawing&&!self.guard_selected_row(dialog,scope){return;}
                    let review=self.state.borrow_mut().review.take();let (n,op)=if let Some(r)=review{
                        let raw=if r.change==Change::Save{self.dom.draft.value()}else{self.dom.body.value()};
                        let op=if r.change==Change::Save{Operation::Save}else{Operation::Withdraw};
                        let (message,label)=review_copy(r.change);
                        let valid=self.dom.get(REVIEW_MESSAGE).and_then(|e|e.text_content()).as_deref()==Some(message)
                            &&self.dom.get(CONFIRM).and_then(|e|e.text_content()).as_deref()==Some(label);
                        let n=if valid{self.state.borrow_mut().model.confirm(scope,r,&raw)}else{None};(n,op)
                    }else{
                        let count=self.state.borrow().model.prepared_count();
                        let valid=count.is_some_and(|n|self.dom.get(REVIEW_MESSAGE).and_then(|e|e.text_content()).as_deref()==Some(&revoke_message(n))
                            &&self.dom.get(CONFIRM).and_then(|e|e.text_content()).as_deref()==Some(&revoke_button(n))&&self.dom.draft.value().is_empty());
                        let n=if valid{count.and_then(|n|self.state.borrow_mut().model.revoke(scope,n))}else{None};(n,Operation::Revoke)
                    };
                    self.dom.clear_review();if let Some(n)=n{self.dispatch(dialog,parent,state,scope,n,op);}else{
                        let caret={let mut c=self.state.borrow_mut();c.model.clear();c.caret.take()};self.dom.clear_list();self.controls(scope);
                        if let Some(c)=caret{c.restore(&self.dom.draft);}self.dom.feedback(dialog,STATUS,"The review changed. No request was sent. Refresh the list before reviewing again.");}
                }
                _=>{}
            }return;
        }
        match id{
            COPY=>self.copy_to_draft(dialog,scope),
            LIST|VIEW|PREPARE=>{
                if id==VIEW&&!self.guard_selected_row(dialog,scope){return;}
                if id==PREPARE&&!self.dom.draft.value().is_empty(){self.offer_discard(dialog,scope);return;}
                let (n,op)={let mut c=self.state.borrow_mut();match id{LIST=>(c.model.list(scope),Operation::List),VIEW=>(c.model.read(scope),Operation::Read),_=>(c.model.prepare(scope),Operation::Prepare)}};
                if let Some(n)=n{self.dispatch(dialog,parent,state,scope,n,op);}
            }
            SAVE|WITHDRAW=>{
                if id==WITHDRAW&&!self.guard_selected_row(dialog,scope){return;}
                let review={let c=self.state.borrow();if id==SAVE{c.model.review_save(scope,&self.dom.draft.value())}else{c.model.review_withdraw(scope,&self.dom.body.value())}};
                let Some(review)=review else{return;};let (message,label)=review_copy(review.change);
                {let mut c=self.state.borrow_mut();c.caret=Caret::capture(&self.dom.draft);c.review=Some(review);}
                self.dom.text(REVIEW_MESSAGE,message);
                self.dom.text(CONFIRM,label);self.controls(scope);self.dom.focus(CANCEL);
                if let Some(e)=self.dom.get(REVIEW){reveal_knowledge(dialog,e);}
            }
            _=>{}
        }
    }
    fn failed(&self,dialog:&HtmlDialogElement,scope:&Scope,n:u64,op:Operation,sent:bool){
        let caret={let mut c=self.state.borrow_mut();if !c.model.fail(n){return;}c.mutation=false;c.caret.take()};
        self.dom.clear_list();self.dom.clear_review();self.controls(scope);
        if let Some(c)=caret{c.restore(&self.dom.draft);}else{self.dom.focus(LIST);}
        self.dom.feedback(dialog,STATUS,if !sent{"No statement request was sent. Refresh the list."}else if op.writes(){UNCONFIRMED}else{"Could not verify the requested statement information. Refresh the list."});
    }
    fn dispatch(&self,dialog:&HtmlDialogElement,parent:&Nodes,state:&Rc<RefCell<State>>,scope:&Scope,n:u64,op:Operation){
        {let mut c=self.state.borrow_mut();c.mutation=op.writes();
            if c.caret.is_none()&&!self.dom.draft.value().is_empty(){c.caret=Caret::capture(&self.dom.draft);}}
        self.dom.clear_read();
        // Read preserves its exact selected row across the await, rather
        // than remounting an unproved missing row. Its real pending control
        // disable is not a visibility failure. Other operations consume
        // the listing or never had a selected row.
        let read_row=if op==Operation::Read{
            let Some(row)=self.checked_row(scope) else{self.failed(dialog,scope,n,op,false);return;};Some(row)
        }else{if !self.render_list(){self.failed(dialog,scope,n,op,false);return;}None};
        self.controls(scope);
        self.dom.feedback(dialog,STATUS,if op.writes(){"Waiting for the statement change confirmation…"}else{"Checking saved statements…"});
        let (dialog,parent,state,mount,pairing)=(dialog.clone(),parent.clone(),Rc::clone(state),self.clone(),scope.context.pairing);
        spawn_local(async move{
            let Some(scope)=mount.current(&dialog,&parent,&state) else{return;};
            if !mount.state.borrow().model.owns(n){return;}
            if read_row.as_ref().is_some_and(|w|!mount.current_read_row(&scope,w)){mount.failed(&dialog,&scope,n,op,false);return;}
            let wire=mount.state.borrow().model.wire(&scope,n);let Some(wire)=wire else{mount.failed(&dialog,&scope,n,op,false);return;};
            let Ok(deadline)=ReadbackDeadline::arm() else{mount.failed(&dialog,&scope,n,op,false);return;};
            // No extra retained active Identity or draft outside the exact
            // model across an await. The wire belongs to this one fetch.
            drop(scope);
            let response=send(ROUTE,Some(wire),Some(&deadline)).await;
            if let Ok(r)=&response{if matches!(r.status(),401|403){editor_dom::denied(pairing,r.status());super::retire(&parent,&state);return;}}
            let Some(scope)=mount.current(&dialog,&parent,&state) else{return;};
            if !mount.state.borrow().model.owns(n){return;}
            if read_row.as_ref().is_some_and(|w|!mount.current_read_row(&scope,w)){mount.failed(&dialog,&scope,n,op,true);return;}
            let Ok(response)=response else{mount.failed(&dialog,&scope,n,op,true);return;};
            if !response.ok(){mount.failed(&dialog,&scope,n,op,true);return;}
            drop(scope);
            let raw=match response.text(){Ok(t)=>JsFuture::from(t).await.ok().and_then(|v|v.as_string()),Err(_)=>None};
            let Some(scope)=mount.current(&dialog,&parent,&state) else{return;};
            if !mount.state.borrow().model.owns(n){return;}
            if read_row.as_ref().is_some_and(|w|!mount.current_read_row(&scope,w)){mount.failed(&dialog,&scope,n,op,true);return;}
            let Some(reply)=raw.as_deref().and_then(view_memory::parse_reply) else{mount.failed(&dialog,&scope,n,op,true);return;};
            let (result,caret)={let mut c=mount.state.borrow_mut();let r=c.model.accept(&scope,n,reply);c.mutation=false;(r,c.caret.take())};
            let rendered=mount.render_list();
            let read_label=if rendered&&matches!(&result,Some(Outcome::Viewed)){
                read_row.as_ref().zip(mount.checked_row(&scope)).and_then(|(expected,current)|{
                    // The authenticated old row's node was replaced by the checked
                    // render. Only the unchanged typed slot and count may label it.
                    if expected.slot!=current.slot||expected.count!=current.count{return None;}
                    mount.state.borrow().model.viewed_statement_label(&scope,current.slot,current.count)
                })
            }else{None};
            let result=if rendered&&(!matches!(&result,Some(Outcome::Viewed))||read_label.is_some()){result}else{
                mount.state.borrow_mut().model.clear();mount.dom.clear_list();None
            };
            mount.dom.clear_review();
            let viewed=matches!(&result,Some(Outcome::Viewed));
            let message=match result{
                Some(Outcome::Listed)=>{
                    let save=mount.state.borrow().model.can_save(&scope);
                    if save{"Current saved statements checked. Select a statement or review a new one.".into()}
                    else{"Current saved statements checked. Saving is unavailable in these checked options; viewing and withdrawal remain available for listed statements.".into()}
                }
                Some(Outcome::Viewed)=>{
                    if let (Some(body),Some(label))=(mount.state.borrow().model.shown(),read_label.as_deref()){
                        mount.dom.text(READ_LABEL,label);mount.dom.body.set_value(body);mount.dom.show(READ,true);
                    }
                    "Full owner statement checked.".into()
                }
                Some(Outcome::Saved(body))=>{if mount.dom.draft.value()==body{mount.dom.draft.set_value("");"Save confirmed. Refresh the list before another change.".into()}
                    else{"The confirmed statement was saved. Your current edit was kept. Refresh the list before another change.".into()}}
                Some(Outcome::Withdrawn)=>"Withdrawal confirmed. Refresh the list before another change.".into(),
                Some(Outcome::Prepared(count))=>{mount.dom.text(REVIEW_MESSAGE,&revoke_message(count));mount.dom.text(CONFIRM,&revoke_button(count));"Exact withdrawal count checked. Review before confirming.".into()}
                Some(Outcome::Revoked(count))=>format!("Withdrew {count} live owner statements and revoked this enrollment. Backups and copies are not erased. Go back and check enrollment before another change."),
                None=>if op.writes(){UNCONFIRMED.into()}else{"Could not verify the requested statement information. Refresh the list.".into()},
            };
            mount.controls(&scope);
            if mount.state.borrow().model.prepared_count().is_some(){mount.dom.focus(CANCEL);}
            else if viewed{mount.dom.focus_body(&dialog);}
            else if !mount.dom.draft.value().is_empty(){if let Some(c)=caret{c.restore(&mount.dom.draft);}else{mount.dom.focus(LIST);}}
            else if mount.state.borrow().model.ended(){mount.dom.focus(BACK);}else{mount.dom.focus(LIST);}
            if viewed{mount.dom.text(STATUS,&message);}else{mount.dom.feedback(&dialog,STATUS,&message);}
        });
    }
}
fn review_copy(change:Change)->(&'static str,&'static str){match change{
    Change::Save=>("Save this exact owner statement for the checked enrollment? It is not sent to any agent.","Save statement"),
    Change::Withdraw=>("Withdraw this exact viewed owner statement from the live list? Backups and copies are not erased.","Withdraw statement"),
}}
fn revoke_message(count:usize)->String{format!("Withdraw all {count} live owner statements and revoke this checked enrollment in one change? Backups and copies are not erased.")}
fn revoke_button(count:usize)->String{format!("Withdraw {count} and revoke enrollment")}

pub(super) fn fallback_blocked(dialog:&HtmlDialogElement)->bool{
    unique(dialog,PANEL_SLOT).is_some_and(|p|!p.has_attribute("hidden")&&(
        unique(dialog,PANEL).is_some_and(|p|p.has_attribute("aria-busy"))
        ||unique(dialog,REVIEW).is_some_and(|p|!p.has_attribute("hidden"))
        ||unique(dialog,DISCARD_GROUP).is_some_and(|p|!p.has_attribute("hidden"))
        ||unique(dialog,"agent-memory-draft").and_then(|e|e.dyn_into::<HtmlTextAreaElement>().ok()).is_some_and(|e|!e.value().is_empty())))
}
