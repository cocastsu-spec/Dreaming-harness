//! Only the exact current Project actions modal owns this private note view.
//! No generic action, hidden read, automatic retry, local storage or agent path.
use super::*;
use crate::view::workspace::project_notes::{self as view_notes, Attempt, Context, Model, Outcome, Review};
use dreaming_ui_contract::project_notes::{valid_body, ROUTE};

const ROOT: &str = "#project-notes";
const CHANGED: &str = "Project changed. Close and reopen Project actions.";
const UNCONFIRMED: &str = "Note action not confirmed. It may have been committed. Refresh notes before deciding whether to try again.";
type NotesListener = Closure<dyn FnMut(Event)>;

#[derive(Clone, PartialEq, Eq)]
struct Scope { context: Context, pairing: u32 }

fn scope() -> Option<Scope> {
    let base=knowledge_scope()?;
    SESSION.with_borrow(view_notes::available).then(|| Scope{
        context:Context{project:base.project,revision:base.revision},pairing:base.pairing
    })
}

#[derive(Clone)]
struct Nodes {
    root:Element,
    results:Element,
    status:Element,
    draft:HtmlTextAreaElement,
    body:HtmlTextAreaElement,
}
impl Nodes {
    fn capture(dialog:&HtmlDialogElement)->Option<Self>{
        let root=inside(dialog,ROOT)?;
        let find=|id:&str| root.query_selector(id).ok().flatten();
        Some(Self{
            root:root.clone(),results:find("#project-notes-results")?,
            status:find("#project-notes-status")?,
            draft:find("#project-notes-draft")?.dyn_into().ok()?,
            body:find("#project-notes-body")?.dyn_into().ok()?,
        })
    }
    fn get(&self,id:&str)->Option<Element>{self.root.query_selector(id).ok().flatten()}
    fn live(&self,dialog:&HtmlDialogElement)->bool{
        current_dialog(dialog) && self.root.is_connected()
            && inside(dialog,ROOT).is_some_and(|el| el==self.root)
            && self.get("#project-notes-results").is_some_and(|el| el==self.results)
            && self.get("#project-notes-status").is_some_and(|el| el==self.status)
            && self.get("#project-notes-draft").is_some_and(|el| el.is_same_node(Some(&self.draft)))
            && self.get("#project-notes-body").is_some_and(|el| el.is_same_node(Some(&self.body)))
    }
    fn show(&self,id:&str,show:bool){
        if let Some(el)=self.get(id){
            if show {let _=el.remove_attribute("hidden");}else{let _=el.set_attribute("hidden","");}
        }
    }
    fn enabled(&self,id:&str,enabled:bool){
        if let Some(el)=self.get(id){
            if enabled{let _=el.remove_attribute("disabled");}else{let _=el.set_attribute("disabled","");}
        }
    }
    fn feedback(&self,dialog:&HtmlDialogElement,text:&str){
        self.status.set_text_content(Some(text));
        if self.live(dialog){reveal_knowledge(dialog,&self.status);}
    }
    fn hide_read(&self){self.body.set_value("");self.show("#project-notes-read",false);}
    fn local_focus(&self,id:&str){
        if let Some(el)=self.get(id).and_then(|e|e.dyn_into::<HtmlElement>().ok()){
            let options=web_sys::FocusOptions::new();options.set_prevent_scroll(true);
            let _=el.focus_with_options(&options);
        }
    }
    fn exact_button(&self,button:&Element)->bool{
        self.get(&format!("#{}",button.id())).is_some_and(|e|e==*button)
    }
    fn exact_slot(&self,button:&Element)->Option<usize>{
        let text=button.get_attribute("data-note-slot")?;
        let slot=text.parse::<usize>().ok()?;
        if text!=slot.to_string(){return None;}
        let rows=self.results.query_selector_all("button[data-note-slot]").ok()?;
        let node=rows.item(u32::try_from(slot).ok()?)?;
        node.is_same_node(Some(button)).then_some(slot)
    }
}

struct Caret { start:u32,end:u32,direction:String }
impl Caret {
    fn capture(field:&HtmlTextAreaElement)->Option<Self>{
        Some(Self{start:field.selection_start().ok()??,end:field.selection_end().ok()??,
            direction:field.selection_direction().ok()??})
    }
    fn restore(self,field:&HtmlTextAreaElement){
        let options=web_sys::FocusOptions::new();options.set_prevent_scroll(true);
        let _=field.focus_with_options(&options);
        let _=field.set_selection_range_with_direction(self.start,self.end,&self.direction);
    }
}
// The dialogue owns this local destination witness, not a provider grant.
#[derive(Clone, PartialEq, Eq)]
struct CopyTarget {
    scope: Scope,
    navigation: u32,
    draft: chat::fork_draft::OwnerNoteTarget,
}

fn exact_unique(selector:&str,node:&web_sys::Node)->bool{
    document().query_selector_all(selector).ok().is_some_and(|rows|
        rows.length()==1 && rows.item(0).is_some_and(|row|row.is_same_node(Some(node))))
}

fn copy_target(dialog:&HtmlDialogElement,nodes:&Nodes,expected:&Scope)->Option<CopyTarget>{
    // A private reviewed note must never dismiss another dirty project panel
    // or use a stale/held/occupied destination. A mere DOM click is not proof.
    if !nodes.live(dialog) || scope().as_ref()!=Some(expected)
        || !exact_unique("#workspace-actions",dialog.unchecked_ref())
        || !exact_unique("dialog[open]",dialog.unchecked_ref())
        || !exact_unique("#project-notes-body",nodes.body.unchecked_ref())
        || !nodes.body.read_only() || !nodes.draft.value().is_empty()
        || BUSY.get() || rebind::preparing() || chatting::role_transport_busy()
        || patch::reviewing() || insert::pending() || drawer::covering()
        || knowledge_pending(dialog) || agent_enrollment::blocks_navigation(dialog)
    {return None;}
    let draft=SESSION.with_borrow(|s|{
        if !s.desktop || !s.paired || !s.ready || s.start_stale || s.pending_revision.is_some()
            || s.notice.is_some() || s.menu || s.nav || s.inspect || s.waiting_only
        {return None;}
        chat::fork_draft::owner_note_target(&s.chat,s.data.as_ref()?)
    })?;
    Some(CopyTarget{scope:expected.clone(),navigation:NAVIGATION.get(),draft})
}

fn visible_note(nodes:&Nodes)->bool{
    nodes.get("#project-notes-read").is_some_and(|el|!el.has_attribute("hidden") && el.is_connected())
        && nodes.body.read_only()
}

struct PendingReview { review:Review, caret:Option<Caret>, copy_target:Option<CopyTarget> }

#[derive(Default)]
struct State {
    model:Model,
    review:Option<PendingReview>,
    discard:bool,
    discard_caret:Option<Caret>,
    editable:bool,
}

fn controls(nodes:&Nodes,state:&State){
    let pending=state.model.pending();
    let retired=state.model.retired();
    let locked=pending || retired || state.review.is_some() || state.discard;
    let _=if pending{nodes.root.set_attribute("aria-busy","true")}else{nodes.root.remove_attribute("aria-busy")};
    nodes.enabled("#project-notes-list",!locked);
    nodes.enabled("#project-notes-view",!locked && state.model.can_view());
    draft_controls(nodes,state);
    nodes.enabled("#project-notes-review-withdraw",!locked && state.model.can_withdraw());
    nodes.show("#project-notes-confirm",state.review.is_some() && !state.discard && !retired);
    nodes.enabled("#project-notes-confirm-action",state.review.is_some() && !state.discard && !pending && !retired);
    nodes.show("#project-notes-discard",state.discard && !retired);
    if let Ok(rows)=nodes.results.query_selector_all("button[data-note-slot]"){
        for i in 0..rows.length(){
            if let Some(row)=rows.item(i).and_then(|n| n.dyn_into::<Element>().ok()){
                let selected=state.model.selected()==Some(i as usize);
                let _=row.set_attribute("aria-pressed",if selected{"true"}else{"false"});
                let _=if locked{row.set_attribute("disabled","")}else{row.remove_attribute("disabled")};
            }
        }
    }
}
// Typing updates only the draft controls, not up to 128 saved row nodes.
fn draft_controls(nodes:&Nodes,state:&State){
    let retired=state.model.retired();
    let locked=state.model.pending() || retired || state.review.is_some() || state.discard;
    let raw=nodes.draft.value();
    let valid=valid_body(&raw);
    nodes.draft.set_disabled(retired || (!state.editable && raw.is_empty()));
    let _=if locked{nodes.draft.set_attribute("readonly","")}else{nodes.draft.remove_attribute("readonly")};
    nodes.enabled("#project-notes-review-save",!locked && state.model.can_save() && valid);
    nodes.enabled("#project-notes-review-copy",!locked && raw.is_empty()
        && visible_note(nodes) && state.model.can_copy(&nodes.body.value()));
    if let Some(count)=nodes.get("#project-notes-count"){
        count.set_text_content(Some(&format!("{} / 4096 UTF-8 bytes{}",raw.len(),
            if !raw.is_empty() && !valid{" · Unsupported or blank text"}else{""})));
    }
}
fn retire(nodes:&Nodes,state:&RefCell<State>){
    {
        let mut s=state.borrow_mut();s.model.retire();s.review=None;s.discard=false;s.discard_caret=None;s.editable=false;
    }
    // A future may still own a detached node. Scrub both private text
    // fields and all summary markup before releasing its listener binding.
    nodes.draft.set_value("");nodes.hide_read();nodes.results.set_text_content(None);
    if let Some(el)=nodes.get("#project-notes-confirm-message"){el.set_text_content(None);}
    controls(nodes,&state.borrow());
}
fn current(dialog:&HtmlDialogElement,nodes:&Nodes,expected:&Scope,state:&RefCell<State>)->bool{
    if !nodes.live(dialog) {retire(nodes,state);return false;}
    if scope().as_ref()!=Some(expected){
        retire(nodes,state);nodes.feedback(dialog,CHANGED);return false;
    }
    !state.borrow().model.retired()
}
fn render_rows(nodes:&Nodes,state:&State){
    if let Some(list)=state.model.listing(){
        nodes.results.set_inner_html(&view_notes::rows(list,state.model.selected()).into_string());
    }else{nodes.results.set_text_content(None);}
}

struct Binding {
    dialog:HtmlDialogElement,nodes:Nodes,state:Rc<RefCell<State>>,
    click:NotesListener,input:NotesListener,cancel:NotesListener,
}
impl Drop for Binding {
    fn drop(&mut self){
        retire(&self.nodes,&self.state);
        for (name,listener) in [("click",&self.click),("input",&self.input),("cancel",&self.cancel)]{
            let _=self.dialog.remove_event_listener_with_callback(name,listener.as_ref().unchecked_ref());
        }
    }
}
thread_local! {
    static BINDING:RefCell<Option<Binding>>=const{RefCell::new(None)};
}

pub(super) fn bind(dialog:HtmlDialogElement){
    BINDING.take();
    let Some(nodes)=Nodes::capture(&dialog) else{return;};
    let Some(expected)=scope() else{
        let state=RefCell::new(State::default());retire(&nodes,&state);nodes.feedback(&dialog,CHANGED);return;
    };
    let state=Rc::new(RefCell::new(State::default()));
    let click={
        let (dialog,nodes,expected,state)=(dialog.clone(),nodes.clone(),expected.clone(),Rc::clone(&state));
        Closure::wrap(Box::new(move |event:Event|{
            let Some(button)=event.target().and_then(|e|e.dyn_into::<Element>().ok())
                .and_then(|e|e.closest("button").ok().flatten()).filter(|b|nodes.root.contains(Some(b))) else{return;};
            // Local controls are never generic data-action or implicit form
            // submissions. An untrusted click cannot enter any note action.
            event.prevent_default();event.stop_propagation();
            if !event.is_trusted() || !current(&dialog,&nodes,&expected,&state){return;}
            click_note(&dialog,&nodes,&expected,&state,button);
        }) as Box<dyn FnMut(Event)>)
    };
    let input={
        let (dialog,nodes,expected,state)=(dialog.clone(),nodes.clone(),expected.clone(),Rc::clone(&state));
        Closure::wrap(Box::new(move |event:Event|{
            if event.target().and_then(|e|e.dyn_into::<HtmlTextAreaElement>().ok()).is_some_and(|el|el==nodes.draft){
                event.stop_propagation();
                if event.is_trusted() && current(&dialog,&nodes,&expected,&state){
                    draft_controls(&nodes,&state.borrow());
                }
            }
        }) as Box<dyn FnMut(Event)>)
    };
    let cancel={
        let dialog=dialog.clone();
        Closure::wrap(Box::new(move |event:Event|{
            if event.is_trusted() && guard_close(&dialog){event.prevent_default();}
        }) as Box<dyn FnMut(Event)>)
    };
    let binding=Binding{dialog,nodes,state,click,input,cancel};
    if [("click",&binding.click),("input",&binding.input),("cancel",&binding.cancel)]
        .iter().all(|(name,listener)|binding.dialog.add_event_listener_with_callback(
            name,listener.as_ref().unchecked_ref()).is_ok()){
        controls(&binding.nodes,&binding.state.borrow());
        BINDING.replace(Some(binding));
    }else{
        binding.nodes.feedback(&binding.dialog,"Notes controls are unavailable. Close and reopen Project actions.");
    }
}

pub(super) fn detached(){
    if BINDING.with_borrow(|b|b.as_ref().is_some_and(|b|!b.nodes.live(&b.dialog))){
        BINDING.take();
    }
}
pub(super) fn retire_dialog(dialog:&HtmlDialogElement){
    if BINDING.with_borrow(|b|b.as_ref().is_some_and(|b|b.dialog==*dialog)){BINDING.take();}
}
fn mounted(dialog:&HtmlDialogElement)->Option<(Nodes,Rc<RefCell<State>>)>{
    BINDING.with_borrow(|b|b.as_ref().filter(|b|b.dialog==*dialog)
        .map(|b|(b.nodes.clone(),Rc::clone(&b.state))))
}
fn blocked_without_binding(dialog:&HtmlDialogElement)->bool{
    // A partial/missing binding must not silently discard a visible draft.
    Nodes::capture(dialog).is_some_and(|n|!n.draft.value().is_empty()
        || n.root.has_attribute("aria-busy"))
}

pub(super) fn rebind_blocked()->bool{
    let Some(dialog)=element(ID).and_then(|e|e.dyn_into::<HtmlDialogElement>().ok()).filter(current_dialog) else{return false;};
    let Some((nodes,state))=mounted(&dialog) else{return blocked_without_binding(&dialog);};
    if !nodes.live(&dialog){return true;}
    let blocked={
        let s=state.borrow();s.model.pending() || s.review.is_some() || s.discard || !nodes.draft.value().is_empty()
    };
    if blocked{nodes.feedback(&dialog,"Finish, cancel or discard the note before switching project or provider.");}
    blocked
}

// Only manual dismiss/navigation can reach this prompt. The native rebind
// preflight has already refused dirty/pending notes before requesting close.
pub(super) fn guard_close(dialog:&HtmlDialogElement)->bool{
    if !current_dialog(dialog){return false;}
    let Some((nodes,state))=mounted(dialog) else{return blocked_without_binding(dialog);};
    if !nodes.live(dialog){return true;}
    if state.borrow().model.pending(){
        nodes.feedback(dialog,"Wait for the note action to settle before leaving. Closing is not cancellation.");return true;
    }
    if !nodes.draft.value().is_empty() || state.borrow().review.is_some(){
        {
            let mut s=state.borrow_mut();
            if !s.discard{s.discard_caret=Caret::capture(&nodes.draft);}
            s.discard=true;
        }
        controls(&nodes,&state.borrow());
        nodes.feedback(dialog,"Keep editing or discard the unsaved note and review first.");
        nodes.local_focus("#project-notes-keep");return true;
    }
    false
}

fn click_note(dialog:&HtmlDialogElement,nodes:&Nodes,expected:&Scope,state:&Rc<RefCell<State>>,button:Element){
    if state.borrow().model.pending(){return;}
    let id=button.id();
    let exact=matches!(id.as_str(),"project-notes-list"|"project-notes-view"|"project-notes-review-save"
        |"project-notes-review-withdraw"|"project-notes-review-copy"|"project-notes-confirm-cancel"|"project-notes-confirm-action"
        |"project-notes-keep"|"project-notes-discard-action") && nodes.exact_button(&button);
    if state.borrow().discard{
        if !exact{return;}
        match id.as_str(){
            "project-notes-keep"=>{
                let caret={let mut s=state.borrow_mut();s.discard=false;s.discard_caret.take()};
                controls(nodes,&state.borrow());
                if state.borrow().review.is_some(){nodes.local_focus("#project-notes-confirm-cancel");}
                else if let Some(caret)=caret{caret.restore(&nodes.draft);}
                else{nodes.local_focus("#project-notes-draft");}
                nodes.feedback(dialog,"Continue editing the unsaved note.");
            }
            "project-notes-discard-action"=>{
                let mut s=state.borrow_mut();s.discard=false;s.discard_caret=None;s.review=None;
                nodes.draft.set_value("");controls(nodes,&s);
                drop(s);nodes.feedback(dialog,"Unsubmitted note and review discarded. Close or choose a destination again.");
            }
            _=>{}
        }
        return;
    }
    if state.borrow().review.is_some() {
        if !exact{return;}
        match id.as_str(){
            "project-notes-confirm-cancel"=>{
                let review=state.borrow_mut().review.take();
                let copying=review.as_ref().is_some_and(|r|r.review.copying());
                controls(nodes,&state.borrow());
                if let Some(PendingReview{review,caret,..})=review{
                    if review.saving(){
                        if let Some(caret)=caret.filter(|_|nodes.draft.value()==review.body()){caret.restore(&nodes.draft);}
                        else{nodes.local_focus("#project-notes-draft");}
                    }else if review.copying(){nodes.local_focus("#project-notes-review-copy");}
                    else{nodes.local_focus("#project-notes-review-withdraw");}
                }
                nodes.feedback(dialog,if copying{"Review canceled. No chat draft was created."}
                    else{"Review canceled. Nothing was saved or withdrawn."});
            }
            "project-notes-confirm-action"=>{
                let Some(PendingReview{review,copy_target:target,..})=state.borrow_mut().review.take() else{return;};
                let raw=if review.saving(){nodes.draft.value()}else{nodes.body.value()};
                if review.copying() && (target.is_none() || !visible_note(nodes)
                    || !exact_unique("#project-notes-confirm-action",button.unchecked_ref())
                    || copy_target(dialog,nodes,expected).as_ref()!=target.as_ref()){
                    controls(nodes,&state.borrow());
                    nodes.feedback(dialog,"Note or New chat destination changed. No chat draft was created. Review again.");
                    return;
                }
                let attempt=state.borrow_mut().model.confirm(&expected.context,review,&raw);
                if let Some(attempt)=attempt{dispatch(dialog,nodes,expected,state,attempt,target);}
                else{controls(nodes,&state.borrow());nodes.feedback(dialog,"The note or selection changed. Review again.");}
            }
            _=>{}
        }
        return;
    }
    if !exact{
        if let Some(slot)=nodes.exact_slot(&button){
            let changed=state.borrow_mut().model.select(slot);
            let Some(changed)=changed else{return;};
            if changed{nodes.hide_read();}
            controls(nodes,&state.borrow());
            nodes.feedback(dialog,if state.borrow().model.can_withdraw(){"Selected owner statement is already visible."}
                else{"Selected note. Choose View full note to read it."});
        }
        return;
    }
    match id.as_str(){
        "project-notes-list"=>{
            let attempt=state.borrow_mut().model.list(&expected.context);
            if let Some(attempt)=attempt{dispatch(dialog,nodes,expected,state,attempt,None);}
        }
        "project-notes-view"=>{
            let attempt=state.borrow_mut().model.read(&expected.context);
            if let Some(attempt)=attempt{dispatch(dialog,nodes,expected,state,attempt,None);}
        }
        "project-notes-review-save"=>{
            let raw=nodes.draft.value();let caret=Caret::capture(&nodes.draft);
            let review=state.borrow().model.review_save(raw);
            if let Some(review)=review{show_review(dialog,nodes,state,PendingReview{review,caret,copy_target:None});}
            else{nodes.feedback(dialog,"Enter a supported nonblank statement of at most 4096 UTF-8 bytes and list notes first.");}
        }
        "project-notes-review-withdraw"=>{
            let review=state.borrow().model.review_withdraw(nodes.body.value());
            if let Some(review)=review{show_review(dialog,nodes,state,PendingReview{review,caret:None,copy_target:None});}
        }
        "project-notes-review-copy"=>{
            let target=copy_target(dialog,nodes,expected).filter(|_|
                visible_note(nodes) && exact_unique("#project-notes-review-copy",button.unchecked_ref()));
            let review=state.borrow().model.review_copy(&expected.context,nodes.body.value());
            if let (Some(target),Some(review))=(target,review){
                show_review(dialog,nodes,state,PendingReview{review,caret:None,copy_target:Some(target)});
            }else{
                nodes.feedback(dialog,"View the full note and finish other panels and chat readback. Use an empty New chat draft in this local project.");
            }
        }
        _=>{}
    }
}

fn show_review(dialog:&HtmlDialogElement,nodes:&Nodes,state:&RefCell<State>,review:PendingReview){
    let saving=review.review.saving();
    let copying=review.review.copying();
    state.borrow_mut().review=Some(review);
    if let Some(msg)=nodes.get("#project-notes-confirm-message"){
        msg.set_text_content(Some(if saving{"Save this exact statement for this local project? It is not sent to any agent."}
            else if copying{"Copy this exact owner statement as quoted, unverified context into an empty New chat draft in this project? This resets only the new draft's destination choices to read-only with no provider selected. Nothing is sent. Select a provider separately if you decide to send. Withdrawal does not erase copies."}
            else{"Withdraw this selected statement from the live list? Backups and copies are not erased."}));
    }
    if let Some(button)=nodes.get("#project-notes-confirm-action"){
        button.set_text_content(Some(if saving{"Save note"}else if copying{"Open unsent chat draft"}else{"Withdraw note"}));
    }
    controls(nodes,&state.borrow());nodes.local_focus("#project-notes-confirm-cancel");
    if let Some(group)=nodes.get("#project-notes-confirm"){reveal_knowledge(dialog,&group);}
}

fn failure(dialog:&HtmlDialogElement,nodes:&Nodes,state:&RefCell<State>,attempt:&Attempt,uncertain:bool){
    if state.borrow_mut().model.fail(attempt.sequence){
        nodes.hide_read();nodes.results.set_text_content(None);controls(nodes,&state.borrow());
        nodes.feedback(dialog,if attempt.copying(){"The current note could not be verified. No chat draft was created. Refresh notes before reviewing again."}
            else if !uncertain{"No note request was sent. Refresh notes to try again."}
            else if attempt.mutation(){UNCONFIRMED}else{"Could not verify these notes. Refresh notes to try a new read."});
    }
}
fn clear_copy_read(nodes:&Nodes,state:&RefCell<State>,attempt:&Attempt){
    if state.borrow_mut().model.clear_copy_read(attempt.sequence){
        nodes.hide_read();nodes.results.set_text_content(None);controls(nodes,&state.borrow());
    }
}
fn dispatch(dialog:&HtmlDialogElement,nodes:&Nodes,expected:&Scope,state:&Rc<RefCell<State>>,attempt:Attempt,target:Option<CopyTarget>){
    if attempt.copying()!=target.is_some(){
        failure(dialog,nodes,state,&attempt,false);return;
    }
    // The Model consumed any mutating ticket before reaching this call.
    nodes.hide_read();if state.borrow().model.listing().is_none(){nodes.results.set_text_content(None);}
    controls(nodes,&state.borrow());
    nodes.feedback(dialog,if attempt.copying(){"Checking the exact current statement again before opening an unsent draft…"}
        else if attempt.mutation(){"Waiting for confirmation. If access is lost, reopen and refresh notes before another change."}else{"Reading this project's notes…"});
    let Some(wire)=attempt.wire() else{failure(dialog,nodes,state,&attempt,false);return;};
    let (dialog,nodes,expected,state)=(dialog.clone(),nodes.clone(),expected.clone(),Rc::clone(state));
    spawn_local(async move{
        if !current(&dialog,&nodes,&expected,&state) || !state.borrow().model.owns(attempt.sequence){return;}
        if target.as_ref().is_some_and(|t|copy_target(&dialog,&nodes,&expected).as_ref()!=Some(t)){
            failure(&dialog,&nodes,&state,&attempt,false);return;
        }
        let Ok(deadline)=ReadbackDeadline::arm() else{failure(&dialog,&nodes,&state,&attempt,false);return;};
        let response=send(ROUTE,Some(wire),Some(&deadline)).await;
        // Current-origin authorization denial belongs to the pairing even
        // when the modal was closed. An old pairing cannot sign out a new one.
        if let Ok(r)=&response{
            if matches!(r.status(),401|403){editor_dom::denied(expected.pairing,r.status());return;}
        }
        if !current(&dialog,&nodes,&expected,&state) || !state.borrow().model.owns(attempt.sequence){return;}
        let Ok(response)=response else{failure(&dialog,&nodes,&state,&attempt,true);return;};
        if !response.ok(){failure(&dialog,&nodes,&state,&attempt,true);return;}
        let result=match response.text(){
            Ok(text)=>JsFuture::from(text).await.ok().and_then(|v|v.as_string()),
            Err(_)=>None,
        };
        if !current(&dialog,&nodes,&expected,&state) || !state.borrow().model.owns(attempt.sequence){return;}
        // A retained modal can outlive an in-place chat/navigation change.
        // Do not accept or reveal its old CopyRead even if the note matches.
        if target.as_ref().is_some_and(|t|copy_target(&dialog,&nodes,&expected).as_ref()!=Some(t)){
            failure(&dialog,&nodes,&state,&attempt,true);return;
        }
        let Some(reply)=result.as_deref().and_then(view_notes::parse_reply) else{
            failure(&dialog,&nodes,&state,&attempt,true);return;
        };
        let outcome=state.borrow_mut().model.accept(&attempt,reply);
        match outcome{
            Some(Outcome::Listed)=>{
                state.borrow_mut().editable=true;render_rows(&nodes,&state.borrow());
                nodes.feedback(&dialog,"Current owner-saved notes. Select a note to view its exact text.");
            }
            Some(Outcome::Read(body))=>{
                nodes.body.set_value(&body);nodes.show("#project-notes-read",true);
                nodes.feedback(&dialog,"Selected owner statement. This is not an instruction to an agent.");
            }
            Some(Outcome::CopyRead(body))=>{
                // No copy on a changed destination, modal, pairing or local
                // selection, even if the second owner's read itself matched.
                let accepted=target.as_ref().is_some_and(|t|
                    copy_target(&dialog,&nodes,&expected).as_ref()==Some(t)
                    && !agent_enrollment::guard_close(&dialog)
                    && SESSION.with_borrow_mut(|s|{
                        let Some(w)=s.data.as_ref() else{return false;};
                        chat::fork_draft::adopt_owner_note(&mut s.chat,w,&t.draft,&body)
                    }));
                if accepted{
                    // The ordinary New chat navigation is not chat.send.
                    // Its usual read-only refresh may run. Preserve the
                    // existing modal close guards, rather than bypassing them.
                    super::close();
                    if !current_dialog(&dialog){
                        chatting::action("chat.new",None);
                    }else{
                        clear_copy_read(&nodes,&state,&attempt);
                        nodes.feedback(&dialog,"Unsent draft created. Close Project actions, then choose New chat. Nothing was sent.");
                    }
                    return;
                }
                // No late disclosure on a guard/destination mismatch.
                // Clear only the accepted projection; unexpected local
                // unsaved note text remains untouched.
                clear_copy_read(&nodes,&state,&attempt);
                nodes.feedback(&dialog,"The New chat destination changed. No draft was created. Refresh notes and review again.");
            }
            Some(Outcome::Saved)=>{
                if attempt.save_body().is_some_and(|raw|nodes.draft.value()==raw){
                    nodes.draft.set_value("");nodes.feedback(&dialog,"Note saved. List / refresh notes to see it.");
                }else{
                    nodes.feedback(&dialog,"Note saved. The current draft changed and remains unsaved. List / refresh notes.");
                }
            }
            Some(Outcome::Withdrawn)=>{
                nodes.feedback(&dialog,"Note withdrawn from the live list. Backups and copies are not erased. List / refresh notes.");
            }
            None=>{
                nodes.hide_read();nodes.results.set_text_content(None);
                nodes.feedback(&dialog,if attempt.copying(){"The note changed. No chat draft was created. Refresh notes."}
                    else if attempt.mutation(){UNCONFIRMED}else{"Could not verify these notes. Refresh notes."});
            }
        }
        controls(&nodes,&state.borrow());
    });
}
