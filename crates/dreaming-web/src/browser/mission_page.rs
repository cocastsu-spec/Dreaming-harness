//! Private Desktop read-only page dialog. Bind every request and click to
//! the exact mounted local scope; this code never installs a partial Workspace.
use super::*;
use crate::view::mission_page as model;
use std::rc::Rc;
use web_sys::HtmlDialogElement;

const OPEN:&str="mission-page-open";
const ID:&str="mission-page-dialog";

enum Phase {
    Idle(&'static str), Loading, Loaded(model::Page), Stale(&'static str),
    Refreshing(u32), Unavailable, Error(&'static str),
}

struct State {
    scope:model::Scope,
    serial:u64,
    abort:Option<AbortController>,
    phase:Phase,
}

#[derive(Clone)]
struct Mounted {
    dialog:HtmlDialogElement,
    state:Rc<RefCell<State>>,
}

thread_local! {
    static MOUNT:RefCell<Option<Mounted>>=const{RefCell::new(None)};
}

fn unique_element(root:&Element,selector:&str)->Option<Element>{
    let all=root.query_selector_all(selector).ok()?;
    if all.length()!=1{return None;}
    all.item(0)?.dyn_into::<Element>().ok()
}

fn opener()->Option<Element>{
    let root=element("mission-list")?;
    let button=unique_element(&root,"#mission-page-open")?;
    if element(OPEN).as_ref()!=Some(&button) || !button.is_connected()
        || button.closest("[inert],[hidden]").ok()?.is_some()
        || button.dyn_ref::<HtmlElement>().is_none_or(|b|b.offset_width()==0)
    {return None;}
    Some(button)
}

fn exact_dialog(m:&Mounted)->bool {
    let Ok(nodes)=document().query_selector_all("#mission-page-dialog") else{return false;};
    m.dialog.open() && m.dialog.is_connected() && nodes.length()==1
        && element(ID).is_some_and(|el|m.dialog.is_same_node(Some(&el)))
}

fn same_mount(m:&Mounted)->bool{
    exact_dialog(m) && MOUNT.with_borrow(|v|v.as_ref().is_some_and(|x|Rc::ptr_eq(&x.state,&m.state)
        && x.dialog==m.dialog))
}

fn mounted()->Option<Mounted>{
    MOUNT.with_borrow(|v|v.clone()).filter(same_mount)
}

fn node(m:&Mounted,id:&str)->Option<Element>{
    let el=unique_element(m.dialog.dyn_ref::<Element>()?,&format!("#{id}"))?;
    (element(id).as_ref()==Some(&el)).then_some(el)
}

fn enabled(m:&Mounted,id:&str,value:bool){
    if let Some(el)=node(m,id) {
        if value {let _=el.remove_attribute("disabled");}
        else {let _=el.set_attribute("disabled","");}
    }
}

fn scope_ready(scope:&model::Scope)->bool {
    !BUSY.get() && !rebind::preparing()
        && SESSION.with_borrow(|s|scope.current(s,PAIRING.get(),NAVIGATION.get()))
}

fn scope_host(scope:&model::Scope)->bool{
    SESSION.with_borrow(|s|scope.same_host(s,PAIRING.get(),NAVIGATION.get()))
}

fn paint(m:&Mounted) {
    if !same_mount(m){return;}
    let state=m.state.borrow();
    let ready=scope_ready(&state.scope);
    let (message,loading,page,loadable)=match &state.phase {
        Phase::Idle(message)=>(message.to_string(),false,None,true),
        Phase::Loading=>("Loading a page…".into(),true,None,false),
        Phase::Loaded(page)=>(page.count_label(),false,Some(page),true),
        Phase::Stale(message)=>(message.to_string(),false,None,false),
        Phase::Refreshing(_)=>("Refreshing the full workspace…".into(),true,None,false),
        Phase::Unavailable=>("Previously selected Mission is unavailable. Close and choose another Mission.".into(),false,None,false),
        Phase::Error(message)=>(message.to_string(),false,None,true),
    };
    if let Some(label)=node(m,"mission-page-status"){label.set_text_content(Some(&message));}
    if let Some(rows)=node(m,"mission-page-rows") {
        if let Some(page)=page.filter(|_|ready) {
            rows.set_inner_html(&model::rows(page,state.scope.selected.as_deref()).into_string());
        }else {rows.set_text_content(None);}
    }
    enabled(m,"mission-page-newest",ready&&loadable);
    enabled(m,"mission-page-selected",ready&&loadable&&state.scope.selected.is_some());
    enabled(m,"mission-page-previous",ready&&page.is_some_and(|p|p.previous().is_some()));
    enabled(m,"mission-page-next",ready&&page.is_some_and(|p|p.next().is_some()));
    enabled(m,"mission-page-refresh",!loading && !matches!(&state.phase,Phase::Unavailable)
        && !BUSY.get()&&!rebind::preparing()&&scope_host(&state.scope));
}

fn abort(state:&mut State){
    if let Some(c)=state.abort.take(){c.abort();}
}

fn stale(m:&Mounted,message:&'static str){
    if !same_mount(m){return;}
    {
        let mut state=m.state.borrow_mut();
        abort(&mut state);
        state.phase=Phase::Stale(message);
    }
    paint(m);
}

// The only retained data are a single bounded page or request scope.
// Scrub immediately on retire, including when an async read still owns Rc.
pub(super) fn retire(restore_focus:bool){
    let Some(m)=MOUNT.take() else{return;};
    let same=scope_host(&m.state.borrow().scope);
    {
        let mut state=m.state.borrow_mut();
        abort(&mut state);
        state.phase=Phase::Stale("Page closed.");
    }
    // The old dialog may be detached or its IDs replaced while a request
    // still holds Rc. Scrub its own nodes, not a newer document's nodes.
    if let Some(root)=m.dialog.dyn_ref::<Element>() {
        for selector in ["#mission-page-rows","#mission-page-status"] {
            if let Some(el)=unique_element(root,selector){el.set_text_content(None);}
        }
    }
    if m.dialog.open(){m.dialog.close();}
    m.dialog.remove();
    if restore_focus && same && !rebind::preparing() && opener().is_some(){focus(OPEN);}
}

pub(super) fn sync(){
    if MOUNT.with_borrow(|m|m.is_none()){return;}
    let Some(m)=mounted()else{retire(false);return;};
    let (host,ready,phase)={
        let state=m.state.borrow();
        (scope_host(&state.scope),scope_ready(&state.scope),
         match &state.phase {Phase::Refreshing(seq)=>Some(*seq),_=>None})
    };
    if !host || rebind::preparing(){retire(false);return;}
    if let Some(seq)=phase{
        // submit() sets BUSY before publishing the next SEQUENCE; retain
        // only that exact explicit full refresh, never a superseding read.
        if SEQUENCE.get()==seq || (BUSY.get()&&SEQUENCE.get().wrapping_add(1)==seq){return;}
        stale(&m,"Workspace refresh was superseded. Refresh again.");return;
    }
    if !ready && !matches!(&m.state.borrow().phase,Phase::Stale(_)|Phase::Unavailable) {
        stale(&m,"Workspace changed. Refresh before browsing.");
    }
    // A stale row may have been retired while another read was busy.
    // Re-enable only the explicit full refresh when that busy interval ends.
    let refreshable=!matches!(&m.state.borrow().phase,Phase::Loading|Phase::Refreshing(_)|Phase::Unavailable);
    enabled(&m,"mission-page-refresh", refreshable && !BUSY.get()&&!rebind::preparing());
}

fn open_dialog(){
    if BUSY.get()||rebind::preparing()||MOUNT.with_borrow(|m|m.is_some())
        || !matches!(document().query_selector("dialog[open], [aria-modal=true]"),Ok(None))
    {return;}
    let Some(scope)=SESSION.with_borrow(|s|if s.menu {None}else{model::Scope::capture(s,PAIRING.get(),NAVIGATION.get())})else{return;};
    let Some(body)=document().body()else{return;};
    if body.insert_adjacent_html("beforeend",&model::dialog().into_string()).is_err(){return;}
    let Some(dialog)=element(ID).and_then(|el|el.dyn_into::<HtmlDialogElement>().ok())else{return;};
    if dialog.show_modal().is_err(){dialog.remove();return;}
    let m=Mounted {dialog,state:Rc::new(RefCell::new(State {
        scope,serial:0,abort:None,phase:Phase::Idle("Choose Load newest or Load selected."),
    }))};
    MOUNT.replace(Some(m.clone()));
    paint(&m);
}

async fn read(text:String,deadline:&ReadbackDeadline)->Result<String,u16>{
    let reply=send(model::ROUTE,Some(text),Some(deadline)).await.map_err(|_|0u16)?;
    if reply.status()!=200{return Err(reply.status());}
    JsFuture::from(reply.text().map_err(|_|0u16)?).await.map_err(|_|0u16)?
        .as_string().ok_or(0u16)
}

fn load(m:&Mounted,start:usize){
    if !same_mount(m){return;}
    let (plan,serial,deadline,text,pairing)={
        let mut state=m.state.borrow_mut();
        if !scope_ready(&state.scope) || matches!(&state.phase,Phase::Loading|Phase::Refreshing(_)|Phase::Stale(_)|Phase::Unavailable){return;}
        let Some(plan)=SESSION.with_borrow(|s|model::Plan::new(s,&state.scope,PAIRING.get(),NAVIGATION.get(),start))else{return;};
        let Some(text)=plan.request_text()else{return;};
        let Some(serial)=state.serial.checked_add(1)else{return;};
        let Ok(deadline)=ReadbackDeadline::arm()else{return;};
        state.serial=serial;state.abort=Some(deadline.controller.clone());state.phase=Phase::Loading;
        (plan,serial,deadline,text,state.scope.pairing)
    };
    paint(m);
    let m=m.clone();
    spawn_local(async move{
        let result=read(text,&deadline).await;
        // Access denials apply to the captured pairing even after Close;
        // old pairings cannot sign out a newer pairing.
        if let Err(status @ (401|403))=&result {
            editor_dom::denied(pairing,*status);return;
        }
        if !same_mount(&m){return;}
        if { let state=m.state.borrow(); state.serial!=serial || !matches!(&state.phase,Phase::Loading) } {return;}
        if !scope_ready(&m.state.borrow().scope){stale(&m,"Workspace changed. Refresh before browsing.");return;}
        let next=match result {
            Ok(raw)=>SESSION.with_borrow(|s|plan.accept(s,PAIRING.get(),NAVIGATION.get(),&raw))
                .map(Phase::Loaded).unwrap_or(Phase::Error("Unsupported or stale page response. Refresh or load again.")),
            Err(409)=>Phase::Stale("Workspace changed. Refresh before browsing."),
            Err(422)=>Phase::Stale("Page unavailable for this workspace. Refresh before browsing."),
            Err(_)=>Phase::Error("Page not confirmed. Load again or refresh."),
        };
        {
            let mut state=m.state.borrow_mut();
            state.abort.take();
            state.phase=next;
        }
        paint(&m);
    });
}

// A one-use witness moves only through the explicit full Refresh submit.
// Ordinary submits always have None, even if their sequence wraps.
pub(super) struct RefreshWitness {
    mount:Mounted,
    scope:model::Scope,
    sequence:u32,
}

fn refresh(m:&Mounted){
    if !same_mount(m)||BUSY.get()||rebind::preparing(){return;}
    let sequence=SEQUENCE.get().wrapping_add(1);
    let witness={
        let mut state=m.state.borrow_mut();
        if !scope_host(&state.scope) || !SESSION.with_borrow(|s|s.selected==state.scope.selected) || matches!(&state.phase,Phase::Loading|Phase::Refreshing(_)|Phase::Unavailable){return;}
        abort(&mut state);state.phase=Phase::Refreshing(sequence);
        RefreshWitness {mount:m.clone(),scope:state.scope.clone(),sequence}
    };
    paint(m);
    // The standard complete readback alone updates the full Workspace.
    // The page controller waits for its exact sequence and never adopts its
    // own subset. A second page read still requires an explicit click.
    submit_with_page_refresh("refresh".into(),None,Some(witness));
    if SEQUENCE.get()!=sequence && same_mount(m){stale(m,"Workspace refresh unavailable. Refresh again.");}
}

fn owns_refresh(witness:&RefreshWitness,sequence:u32,action:&str)->bool{
    if action!="refresh" || witness.sequence!=sequence || SEQUENCE.get()!=sequence || !same_mount(&witness.mount) {return false;}
    let state=witness.mount.state.borrow();
    state.scope==witness.scope && matches!(&state.phase,Phase::Refreshing(seq) if *seq==sequence)
}

pub(super) fn refresh_selection(witness:&RefreshWitness,sequence:u32,action:&str)->Option<Option<String>>{
    (owns_refresh(witness,sequence,action)&&!rebind::preparing()&&SESSION.with_borrow(|s|
        witness.scope.same_host(s,PAIRING.get(),NAVIGATION.get())&&s.selected==witness.scope.selected))
        .then(||witness.scope.selected.clone())
}

pub(super) fn workspace_result(witness:&RefreshWitness,sequence:u32,action:&str,accepted:bool){
    if !owns_refresh(witness,sequence,action){return;}
    let m=witness.mount.clone();
    let next={
        let state=m.state.borrow();
        if !accepted {Err(model::RefreshError::Changed)}
        else {SESSION.with_borrow(|s|state.scope.refreshed(s,PAIRING.get(),NAVIGATION.get()))}
    };
    {
        let mut state=m.state.borrow_mut();
        match next {
            Ok(scope)=>{state.scope=scope;state.phase=Phase::Idle("Workspace refreshed. Choose Load newest or Load selected.");}
            Err(model::RefreshError::Unavailable)=>state.phase=Phase::Unavailable,
            Err(model::RefreshError::Changed)=>state.phase=Phase::Stale("Workspace refresh unavailable. Refresh again."),
        }
    }
    if !scope_host(&m.state.borrow().scope){retire(false);return;}
    paint(&m);
}

pub(super) fn click(ev:&Event,target:&Element)->bool{
    if let Some(m)=mounted(){
        ev.prevent_default();ev.stop_propagation();
        if !m.dialog.contains(Some(target)) || !ev.is_trusted(){return true;}
        let Some(button)=target.closest("button").ok().flatten().filter(|b|m.dialog.contains(Some(b))&&!b.has_attribute("disabled"))else{return true;};
        if node(&m,"mission-page-close").as_ref()==Some(&button){retire(true);return true;}
        if node(&m,"mission-page-refresh").as_ref()==Some(&button){refresh(&m);return true;}
        if !scope_ready(&m.state.borrow().scope){sync();return true;}
        if node(&m,"mission-page-newest").as_ref()==Some(&button){load(&m,0);return true;}
        if node(&m,"mission-page-selected").as_ref()==Some(&button){
            let start=SESSION.with_borrow(|s|m.state.borrow().scope.selected_start(s,PAIRING.get(),NAVIGATION.get()));
            if let Some(start)=start{load(&m,start);}return true;
        }
        let previous=node(&m,"mission-page-previous").as_ref()==Some(&button);
        let next=node(&m,"mission-page-next").as_ref()==Some(&button);
        if previous||next {
            let start={let state=m.state.borrow();match &state.phase {
                Phase::Loaded(page)=>if previous{page.previous()}else{page.next()},_=>None
            }};
            if let Some(start)=start{load(&m,start);}return true;
        }
        let Some(slot)=button.get_attribute("data-page-slot").and_then(|raw|
            raw.parse::<usize>().ok().filter(|n|n.to_string()==raw&&*n<model::LIMIT))else{return true;};
        if node(&m,&format!("mission-page-slot-{slot}")).as_ref()!=Some(&button){return true;}
        let id={
            let state=m.state.borrow();
            match &state.phase{Phase::Loaded(page)=>SESSION.with_borrow(|s|page.selection(s,&state.scope,PAIRING.get(),NAVIGATION.get(),slot)),_=>None}
        };
        if let Some(id)=id{
            retire(false);
            // Explicit, exact current local navigation only. The page
            // projection is not accepted as a command or permission.
            action("mission",Some(id));
        }
        return true;
    }
    let Some(button)=target.closest("#mission-page-open").ok().flatten()else{return false;};
    ev.prevent_default();ev.stop_propagation();
    if ev.is_trusted()&&!button.has_attribute("disabled")&&opener().as_ref()==Some(&button){open_dialog();}
    true
}

pub(super) fn modal_key(key:&KeyboardEvent)->bool{
    if mounted().is_none(){return false;}
    // Native modal focus and trusted button activation still work. Do not
    // let global shortcuts navigate, start, send or open another dialog.
    if key.is_trusted()&&key.key()=="Escape"{
        key.prevent_default();
        if !key.is_composing(){retire(true);}
    }
    true
}

pub(super) fn closed(ev:&Event){
    let owns=MOUNT.with_borrow(|v|v.as_ref().is_some_and(|m|
        ev.target().and_then(|e|e.dyn_into::<HtmlDialogElement>().ok()).as_ref()==Some(&m.dialog)&&!m.dialog.open()));
    if owns{retire(true);}
}

pub(super) fn listen_native_preflight()->Result<(),JsValue>{
    // Native provider/project preflight may inert the app root while modal
    // dialogs live in the top layer. Retire this read-only modal before that
    // existing handler, without changing the rebind policy or consuming data.
    let window=web_sys::window().unwrap_throw();
    for name in ["dreaming:project-preflight","dreaming:provider-preflight","dreaming:provider-committed"]{
        let listener=Closure::wrap(Box::new(|_:Event|retire(false)) as Box<dyn FnMut(Event)>);
        window.add_event_listener_with_callback(name,listener.as_ref().unchecked_ref())?;
        listener.forget();
    }
    Ok(())
}
