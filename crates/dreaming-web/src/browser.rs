mod awaiting;
mod changes;
mod chatting;
mod cockpit;
mod composer_input;
mod diff_find;
mod drawer;
mod editor_dom;
mod events;
mod find_text;
mod insert;
mod late_start;
mod mission_draft;
mod palette;
mod patch;
mod picker;
mod profile_check;
mod rebind;
mod recovery;
mod relay_dom;
mod runtime_activity;
mod settings;
mod skills;
mod switch;
mod tail;
mod workspace;
mod worktrees;
use super::*;
use std::cell::{Cell, RefCell};
use wasm_bindgen::{closure::Closure, prelude::*, JsCast};
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{
    AbortController, AbortSignal, Element, Event, HtmlElement, HtmlInputElement, HtmlSelectElement,
    HtmlTextAreaElement, KeyboardEvent, Request, RequestCache, RequestCredentials, RequestInit,
    RequestMode, RequestRedirect, Response,
};

thread_local! {
    static SESSION: RefCell<Session> = RefCell::new(Session::default());
    static SEQUENCE: Cell<u32> = const { Cell::new(0) };
    static PAIRING: Cell<u32> = const { Cell::new(0) };
    // An authenticated Start receipt owns its server effect, not subsequent
    // local conversation navigation. Panel/focus changes are not navigation.
    static NAVIGATION: Cell<u32> = const { Cell::new(0) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static STOPS: RefCell<PendingStops> = RefCell::new(PendingStops::default());
}

fn record_navigation() {
    NAVIGATION.set(NAVIGATION.get().wrapping_add(1));
    chatting::session_info::retire();
}

fn document() -> web_sys::Document {
    web_sys::window().unwrap_throw().document().unwrap_throw()
}
fn element(id: &str) -> Option<Element> {
    document().get_element_by_id(id)
}
fn focus(id: &str) {
    if let Some(el) = element(id).and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
        let _ = el.focus();
    }
}
// Client rects include CSS zoom; scrollTop is in the feed's own units.
// Ordinary browser page zoom, in contrast, does not change this ratio.
fn scroll_units(feed: &Element, delta: f64) -> i32 {
    let zoom = js_sys::Reflect::get(feed, &"currentCSSZoom".into())
        .ok()
        .and_then(|value| value.as_f64())
        .filter(|value| value.is_finite() && *value > 0.)
        .unwrap_or(1.);
    (delta / zoom).round() as i32
}

fn mark(name: &str) {
    if let Some(perf) = web_sys::window().and_then(|w| w.performance()) {
        // Polling readers need only the latest mark. Clearing the timeline
        // leaves entries already queued for PerformanceObserver intact.
        perf.clear_marks_with_mark_name(name);
        let _ = perf.mark(name);
    }
}
fn input_text(id: &str) -> Option<HtmlTextAreaElement> {
    element(id).and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok())
}
fn draw() {
    insert::clear();
    picker::clear();
    if !SESSION.with_borrow(|s| s.paired) {
        settings::close();
        cockpit::reset();
        PAIRING.set(PAIRING.get().wrapping_add(1));
        chatting::session_info::retire();
        STOPS.replace(PendingStops::default());
    }
    let scroll = element("feed").map(|e| e.scroll_top()).unwrap_or_default();
    let objective_focused = document()
        .active_element()
        .is_some_and(|el| el.id() == "objective");
    mission_draft::capture();
    let question = input_text("question").map(|e| e.value());
    let root = element("app").unwrap_throw();
    SESSION.with_borrow(|s| root.set_inner_html(&s.render()));
    settings::restore_shortcut_hints();
    worktrees::detached();
    workspace::detached();
    palette::activate();
    events::sync(false);
    chatting::sync();
    if let Some(el) = element("feed") {
        el.set_scroll_top(scroll);
    }
    mission_draft::restore(objective_focused && element("mission-search").is_none());
    if let (Some(el), Some(value)) = (input_text("question"), question) {
        el.set_value(&value);
    }
    if let Some(el) = element("busy") {
        el.set_text_content(BUSY.get().then_some("Waiting for the server…"));
    }
    palette::reveal_current();
    if SESSION.with_borrow(|s| s.inspect) {
        drawer::sync();
    }
    mark("dreaming:dom-commit");
}

// A receipt that no longer owns navigation may update the rail, but a
// replacement render must not move focus away from the current conversation.
// Never refocus through an overlay or move focus from another active control.
fn draw_retaining_conversation() {
    let previous = document()
        .active_element()
        .map(|el| el.id())
        .filter(|id| matches!(id.as_str(), "feed" | "message"));
    chatting::remember_selection();
    draw();
    if let Some(id) = previous {
        if document()
            .active_element()
            .is_some_and(|el| el.tag_name() == "BODY")
        {
            if let Some(control) = element(&id)
                .filter(|el| el.closest("[inert], [hidden]").ok().flatten().is_none())
                .and_then(|el| el.dyn_into::<HtmlElement>().ok())
                .filter(|el| el.offset_width() > 0)
            {
                let options = web_sys::FocusOptions::new();
                options.set_prevent_scroll(true);
                let _ = control.focus_with_options(&options);
            }
        }
    }
    chatting::restore_selection();
}

// Limit only the browser's wait, not the server operation. Hold this guard
// until the response body settles. Drop disarms early completions, including
// superseded Starts and Stops, without cancelling any other request.
struct ReadbackDeadline {
    signal: AbortSignal,
    timer: i32,
    _abort: Closure<dyn FnMut()>,
}

impl ReadbackDeadline {
    fn arm() -> Result<Self, JsValue> {
        let controller = AbortController::new()?;
        let signal = controller.signal();
        let abort = Closure::wrap(Box::new(move || controller.abort()) as Box<dyn FnMut()>);
        let timer = web_sys::window()
            .unwrap_throw()
            .set_timeout_with_callback_and_timeout_and_arguments_0(
                abort.as_ref().unchecked_ref(),
                10_000,
            )?;
        Ok(Self {
            signal,
            timer,
            _abort: abort,
        })
    }
}

impl Drop for ReadbackDeadline {
    fn drop(&mut self) {
        if let Some(window) = web_sys::window() {
            window.clear_timeout_with_handle(self.timer);
        }
    }
}

async fn fetch(path: &str, body: Option<String>) -> Result<Response, JsValue> {
    send(path, body, None).await
}

async fn send(
    path: &str,
    body: Option<String>,
    deadline: Option<&ReadbackDeadline>,
) -> Result<Response, JsValue> {
    let init = RequestInit::new();
    if let Some(deadline) = deadline {
        init.set_signal(Some(&deadline.signal));
    }
    let desktop = SESSION.with_borrow(|s| s.desktop);
    init.set_credentials(if desktop {
        RequestCredentials::Omit
    } else {
        RequestCredentials::SameOrigin
    });
    init.set_cache(RequestCache::NoStore);
    init.set_mode(RequestMode::SameOrigin);
    init.set_redirect(RequestRedirect::Error);
    if let Some(text) = body.as_deref() {
        init.set_method("POST");
        init.set_body_opt_str(Some(text));
    }
    let request = Request::new_with_str_and_init(path, &init)?;
    if desktop {
        // Non-secret request marker, never an access credential. The native
        // adapter owns the actual session outside the renderer.
        request.headers().set("x-dreaming-view", "workspace")?;
    }
    if body.is_none() && path == "/api/v1/chat" {
        // A read hint, never an access credential. Both transports still
        // authorize each read and send full command receipts.
        SESSION.with_borrow(|s| {
            let key = s
                .chat
                .snapshot
                .as_ref()
                .and_then(chat::Snapshot::prefix_request);
            request
                .headers()
                .set("x-dreaming-chat-prefix", key.as_deref().unwrap_or("v1"))
        })?;
    }
    if body.is_some() {
        request.headers().set("Content-Type", "application/json")?;
    }
    let result = JsFuture::from(
        web_sys::window()
            .unwrap_throw()
            .fetch_with_request(&request),
    )
    .await?;
    result.dyn_into()
}

enum Failure {
    Denied(u16),
    OutOfDate,
    Rejected,
    Invalid,
    Unconfirmed,
}

async fn readback(action: &str, body: Option<String>) -> Result<Workspace, Failure> {
    let desktop = SESSION.with_borrow(|s| s.desktop);
    let bounded = desktop || matches!(action, "start" | "stop" | "mission.approval");
    let deadline = bounded
        .then(ReadbackDeadline::arm)
        .transpose()
        .map_err(|_| Failure::Unconfirmed)?;
    let response = match action {
        "refresh" => send("/api/v1/workspace", None, deadline.as_ref()).await,
        "pair" => {
            let p = fetch("/api/v1/pair", body)
                .await
                .map_err(|_| Failure::Unconfirmed)?;
            if !p.ok() {
                return Err(Failure::Denied(403));
            }
            fetch("/api/v1/workspace", None).await
        }
        _ => send("/api/v1/commands", body, deadline.as_ref()).await,
    }
    .map_err(|_| Failure::Unconfirmed)?;
    match response.status() {
        status @ (401 | 403) => Err(Failure::Denied(status)),
        409 => Err(Failure::OutOfDate),
        422 => Err(Failure::Rejected),
        200 => {
            // A 200 header alone cannot confirm Start or Stop.
            let unreadable = |_| {
                if deadline.is_some() {
                    Failure::Unconfirmed
                } else {
                    Failure::Invalid
                }
            };
            let promise = response.text().map_err(unreadable)?;
            let text = JsFuture::from(promise)
                .await
                .map_err(unreadable)?
                .as_string()
                .ok_or(Failure::Invalid)?;
            serde_json::from_str(&text).map_err(|_| Failure::Invalid)
        }
        // Only a transport failure or a retired native service may retry.
        other if desktop && action == "refresh" && other != 503 => Err(Failure::Invalid),
        _ => Err(Failure::Unconfirmed),
    }
}

fn update_start_info() {
    runtime_activity::sync();
    if SESSION.with_borrow(|s| s.start_stale) {
        palette::decisions_changed();
    }
    if SESSION.with_borrow_mut(|s| s.start_stale && s.chat.invalidate_local()) {
        chatting::render_controls();
    }
    // Never replace the composer or its pending input on a profile change.
    SESSION.with_borrow(|s| {
        if s.start_stale {
            picker::invalidate();
            profile_check::invalidate();
            insert::clear();
            skills::invalidate();
            changes::clear();
        }
        // A revision hint may be a revocation. Remove the old sample nodes
        // immediately, using the same rule as full and scoped rerenders. Do
        // not rebuild the editor, overwrite drafts or interrupt scoped Stop.
        if s.start_stale {
            if let Some(watch) = element("mission-watch") {
                let markup = s
                    .advisor_panel()
                    .map(|p| observation::section(s, p).into_string())
                    .unwrap_or_default();
                watch.set_outer_html(&markup);
            }
        }
        if let Some(info) = element("start-info") {
            info.set_inner_html(&view::start_info(s).into_string());
        }
        if let Ok(Some(button)) =
            document().query_selector("form[data-action=start] button.primary")
        {
            if s.start_profile().is_ok() {
                let _ = button.remove_attribute("disabled");
            } else {
                let _ = button.set_attribute("disabled", "");
            }
        }
    });
}

// Keep the editing node, its value and selection while displaying a rejected
// Start. Only a successful workspace readback or lost authorization replaces it.
fn composer_warning() -> bool {
    let Some(node) = element("notices").filter(|_| element("objective").is_some()) else {
        return false;
    };
    if !SESSION.with_borrow(|s| s.paired && s.data.is_some() && s.notice.is_some()) {
        return false;
    }
    SESSION.with_borrow(|s| node.set_inner_html(&view::notice(s).into_string()));
    if let Some(busy) = element("busy") {
        busy.set_text_content(None);
    }
    update_start_info();
    true
}

fn submit(action: String, body: Option<String>) {
    // A Stop can supersede pending readback. Late responses must not resurrect state.
    if rebind::preparing() || (BUSY.get() && action != "stop") {
        return;
    }
    let check_target = (action == "profile.preflight")
        .then(|| SESSION.with_borrow(|s| s.profile.clone()))
        .flatten();
    let submitted_objective = (action == "start").then(mission_draft::submitted).flatten();
    let start_view = (action == "start").then(|| (PAIRING.get(), NAVIGATION.get()));
    let sequence = SEQUENCE.get().wrapping_add(1);
    // Check before advancing SEQUENCE: a duplicate must not take ownership
    // of the first Stop's pending indicator or its authenticated response.
    if action == "stop"
        && !SESSION.with_borrow(|s| STOPS.with_borrow_mut(|p| p.reserve(s, sequence)))
    {
        return;
    }
    BUSY.set(true);
    SEQUENCE.set(sequence);
    if let Some(el) = element("busy") {
        let opening = action == "refresh" && SESSION.with_borrow(|s| s.desktop && !s.paired);
        el.set_text_content(Some(if opening {
            "Opening workspace…"
        } else {
            "Waiting for the server…"
        }));
    }
    spawn_local(async move {
        let observation = cockpit::begin();
        let (mut reply, uncertain) = recovery::request(sequence, &action, body).await;
        // Release even on transport errors and superseded responses. Only
        // the latest sequence can still affect the displayed workspace.
        if action == "stop" {
            STOPS.with_borrow_mut(|p| p.release(sequence));
        }
        if SEQUENCE.get() != sequence
            || start_view.is_some_and(|(paired, _)| PAIRING.get() != paired)
        {
            return;
        }
        let owns_view = start_view.is_some_and(|(_, opened)| NAVIGATION.get() == opened);
        BUSY.set(false);
        if let Ok(snapshot) = reply.as_mut() {
            if SESSION.with_borrow(|s| {
                s.data.as_ref().is_none_or(|w| {
                    w.project_id == snapshot.project_id && w.revision <= snapshot.revision
                })
            }) {
                observation.observe(snapshot.router.get_or_insert(Value::Null), false);
            }
        }
        let refreshed = action == "refresh" && reply.is_ok();
        // Preserve open receipts, focus and the inspector only after the
        // authenticated GET returned the entire unchanged view. Still run
        // receive(), reconnect the event channel and mark the real readback.
        let keep_view = refreshed
            && reply
                .as_ref()
                .is_ok_and(|snapshot| SESSION.with_borrow(|s| s.unchanged_refresh(snapshot)))
            && element("workspace").is_some();
        // An earlier SSE hint may already have disabled and removed the
        // trigger. Never steal focus back from a draft or a different Lead.
        let restore_check = check_target.is_some()
            && !uncertain
            && reply.is_ok()
            && document()
                .active_element()
                .is_some_and(|el| el.id() == "check-lead" || el.tag_name() == "BODY");
        let mut accepted_objective = false;
        let mut late_insert = None;
        SESSION.with_borrow_mut(|s| {
            let binding = s.private_binding();
            s.ready = true;
            if matches!(reply, Err(Failure::OutOfDate | Failure::Invalid | Failure::Unconfirmed)) {
                s.start_stale = true;
            }
            match reply {
                Ok(snapshot) => {
                    let started = if action == "start" && !uncertain {
                        snapshot.missions.iter().find(|m|
                            !s.data.as_ref().is_some_and(|d|d.missions.iter().any(|prev|prev.id==m.id))
                        ).map(|m|m.id.clone())
                    } else { None };
                    // An explicit refresh may discover the first Mission while
                    // the owner is still composing a different objective.
                    let editing = (uncertain || matches!(action.as_str(),"refresh"|"profile.preflight"))
                        && input_text("objective").is_some_and(|el| uncertain || !el.value().is_empty());
                    let insert = if !owns_view && late_start::can_retain(s) {
                        started.as_ref().and_then(|id| {
                            late_start::only_inserted(s.data.as_ref()?, &snapshot, id)
                        })
                    } else { None };
                    if s.receive(snapshot) {
                        if uncertain { s.notice=Some(recovery::warning(&action)); }
                        if !s.start_stale { late_insert = insert; }
                        if editing { s.drafting=true; }
                        if let Some(id) = started {
                            accepted_objective = true;
                            if owns_view {
                                s.drafting=false;
                                s.chat.open=false;
                                s.supervisor_mission=None;
                                s.selected=Some(id);
                            }
                        }
                        if s.drafting { s.selected=None; }
                    }
                }
                Err(Failure::Denied(status)) => s.deny_access(&action,status),
                Err(Failure::Rejected) => s.notice=Some("This action is unavailable. Check profile settings and the connected runtime.".into()),
                Err(Failure::OutOfDate) if action=="start" => s.notice=Some("The workspace changed. Refresh the workspace before starting a mission.".into()),
                Err(Failure::OutOfDate) => s.notice=Some("The workspace changed. Refresh before trying again.".into()),
                Err(Failure::Invalid) => s.notice=Some("The server returned an unsupported response.".into()),
                Err(Failure::Unconfirmed) if action=="start" => {
                    // Keep an open composer, even if the owner cleared its text
                    // while waiting. Never bind a guessed Mission to this draft.
                    if input_text("objective").is_some() { s.drafting=true; }
                    s.notice=Some("No confirmation for Start. Refresh the workspace and check the mission list before starting again.".into());
                }
                Err(Failure::Unconfirmed) if action=="stop" => s.notice=Some("No confirmation for Stop. Showing the last known state. Refresh to check whether Stop took effect before retrying.".into()),
                Err(Failure::Unconfirmed) => s.notice=Some("No confirmation from the server. Refresh to check the current state before trying again.".into()),
            }
            if binding != s.private_binding() || (action=="supervisor.ask" && s.notice.is_none()) {
                if let Some(input)=input_text("question"){input.set_value("");}
            }
        });
        chatting::session_info::observed_workspace();
        if accepted_objective {
            mission_draft::consume(submitted_objective);
        }
        let problem = SESSION.with_borrow(|s| s.notice.clone().filter(|_| s.paired));
        if keep_view {
            if let Some(busy) = element("busy") {
                busy.set_text_content(None);
            }
        } else if let Some(message) = problem
            .filter(|_| action.starts_with("profile.") && element("profile-editor").is_some())
        {
            editor_dom::report(&message);
            update_start_info();
            if let Some(busy) = element("busy") {
                busy.set_text_content(None);
            }
        } else if !SESSION.with_borrow(|s| s.start_stale) || !composer_warning() {
            if late_insert.and_then(late_start::update_rail).is_some() {
                // Identical authorized snapshot apart from one added Mission.
                // Current composer, Find and tool disclosures own their nodes.
            } else if accepted_objective && !owns_view {
                draw_retaining_conversation();
            } else {
                draw();
            }
        }
        if restore_check
            && SESSION.with_borrow(|s| {
                s.profile == check_target && !s.menu && !s.nav && (!s.inspect || !overlays_main())
            })
        {
            focus("check-lead");
        }
        if refreshed {
            events::sync(true);
            chatting::request("chat.refresh");
        }
        mark("dreaming:readback-dom");
    });
}

// On a direct tab activation the browser already focused the right button.
// Keep that focus (and the tab strip) intact. Replace all live panel content,
// including its scroll position, rather than caching an old workspace view.
fn switch_detail_tab(name: &str) -> Option<()> {
    if !matches!(name, "tasks" | "profiles" | "supervisor" | "router")
        || element("question").is_some()
    {
        return None;
    }
    let active = document().active_element()?;
    if active.id() != format!("detail-tab-{name}")
        || active.get_attribute("aria-pressed").as_deref() != Some("false")
    {
        return None;
    }
    let panel = active.closest("#inspector:not([inert])").ok()??;
    let previous = panel
        .query_selector(".tabs button[aria-pressed=true]")
        .ok()??;
    // Rebuild the whole inspector after resolving or reverting a dirty
    // Supervisor draft, so no stale discard destination can survive.
    if previous.id() == "detail-tab-supervisor"
        && element("detail-unsaved").is_some_and(|el| !el.has_attribute("hidden"))
    {
        return None;
    }
    let body = panel.query_selector("#detail-content").ok()??;
    let html =
        SESSION.with_borrow(|s| Some(view::panel_content(s, s.data.as_ref()?).into_string()))?;
    previous.set_attribute("aria-pressed", "false").ok()?;
    active.set_attribute("aria-pressed", "true").ok()?;
    body.set_outer_html(&html);
    mark("dreaming:dom-commit");
    Some(())
}

// UI-only panel changes must not replace the composer, read feed.scrollTop,
// reset selection/IME, or touch the authoritative workspace projection.
fn update_inspector() -> Option<()> {
    let shell = element("workspace")?;
    let toggle = element("toggle-inspector")?;
    let (visible, markup) = SESSION.with_borrow(|s| {
        let workspace = s.data.as_ref()?;
        Some((s.inspect, view::inspector(s, workspace).into_string()))
    })?;
    // The caller discarded private input if a local scope switch changed its binding.
    let draft = input_text("question").map(|e| e.value());
    if let Some(prev) = element("inspector") {
        prev.remove();
    }
    let value = if visible { "true" } else { "false" };
    shell.set_attribute("data-inspect", value).ok()?;
    shell.set_attribute("data-nav", "false").ok()?;
    element("toggle-nav")?
        .set_attribute("aria-expanded", "false")
        .ok()?;
    toggle.set_attribute("aria-expanded", value).ok()?;
    if visible {
        shell.insert_adjacent_html("beforeend", &markup).ok()?;
        if let (Some(field), Some(question)) = (input_text("question"), draft) {
            field.set_value(&question);
        }
        if let Some(active) = element("inspector")?
            .query_selector("button[aria-pressed=true]")
            .ok()?
            .and_then(|el| el.dyn_into::<HtmlElement>().ok())
        {
            let _ = active.focus();
        }
    }
    drawer::sync();
    if !visible {
        focus("toggle-inspector");
    }
    mark("dreaming:dom-commit");
    Some(())
}

// Mirrors the overlay breakpoint in app.css. A docked inspector can stay open;
// an overlay must not steal the selected mission or the new composer's focus.
fn overlays_main() -> bool {
    web_sys::window()
        .and_then(|w| w.inner_width().ok())
        .and_then(|n| n.as_f64())
        .is_some_and(|w| w <= 980.0)
}

// A sidebar toggle must not replace the composer, reset focus in an editor,
// or destroy a draft because the owner's project list is long.
fn toggle_navigation(desktop: bool) {
    let (collapsed, mobile) = SESSION.with_borrow_mut(|s| {
        if desktop {
            s.collapsed = !s.collapsed;
            s.nav = false;
        } else {
            s.nav = !s.nav;
        }
        (s.collapsed, s.nav)
    });
    let (Some(shell), Some(rail), Some(nav)) = (
        element("workspace"),
        element("toggle-rail"),
        element("toggle-nav"),
    ) else {
        return draw();
    };
    let flag = |v: bool| if v { "true" } else { "false" };
    let _ = shell.set_attribute("data-collapsed", flag(collapsed));
    let _ = shell.set_attribute("data-nav", flag(mobile));
    let _ = rail.set_attribute("aria-expanded", flag(!collapsed));
    let _ = nav.set_attribute("aria-expanded", flag(mobile));
    // Keep keyboard and pointer events out of the dimmed workspace. The
    // command palette is a sibling dialog, so shortcuts still work.
    for background in ["mission-workspace", "inspector"]
        .into_iter()
        .filter_map(element)
    {
        if mobile {
            let _ = background.set_attribute("inert", "");
        } else {
            let _ = background.remove_attribute("inert");
        }
    }
    // A hidden rail has no layout metrics at selection time.
    if mobile || (desktop && !collapsed) {
        palette::reveal_current();
    }
    if !desktop {
        focus(if mobile { "close-nav" } else { "toggle-nav" });
    }
    mark("dreaming:dom-commit");
}

fn action(name: &str, id: Option<String>) {
    if !workspace::guard_panel_change(name) {
        perform_action(name, id);
    }
}

fn perform_action(name: &str, id: Option<String>) {
    mark("dreaming:handler");
    // A disabled Start must also be inert on Ctrl/Command+Enter. Do not
    // replace a pending indicator or a specific readback warning with a
    // generic stale-workspace message. A plain SSE hint still gets guidance.
    if name == "start"
        && (BUSY.get() || SESSION.with_borrow(|s| s.start_stale && s.notice.is_some()))
    {
        return;
    }
    if name.starts_with("relay.") {
        return relay_dom::action(name);
    }
    if name == "cockpit.refresh" {
        return chatting::refresh_router();
    }
    if name == "cockpit.chat" {
        if !cockpit::check()
            || element("router-result").is_none()
            || !SESSION.with_borrow(|s| {
                s.paired && !s.desktop && s.data.as_ref().is_some_and(chat::offers_route)
            })
        {
            return;
        }
        SESSION.with_borrow_mut(|s| {
            if !s.desktop {
                s.chat.local = chat::Local::default();
                s.chat.route = s
                    .data
                    .as_ref()
                    .and_then(|w| w.router.as_ref())
                    .and_then(|r| r["instanceId"].as_str())
                    .map(str::to_owned);
                s.chat.model.clear();
                s.chat.effort.clear();
                s.chat.provider = "codex".into();
                s.chat.confirm_provider = false;
            }
        });
        chatting::action("chat.new", None);
        focus("chat-model");
        return;
    }
    if name.starts_with("chat.") {
        return chatting::action(name, id);
    }
    if matches!(name, "new" | "mission") {
        record_navigation();
        chatting::remember_selection();
    }
    let binding = SESSION.with_borrow(Session::private_binding);
    let switch_only =
        matches!(name, "mission" | "new") && SESSION.with_borrow(|s| switch::eligible(s, name));
    let panel_only = SESSION.with_borrow(|s| {
        !s.menu
            && (matches!(
                name,
                "tasks"
                    | "supervisor"
                    | "profiles"
                    | "router"
                    | "inspect"
                    | "scope-primary"
                    | "scope-mission"
            ) || (name == "dismiss" && s.inspect && !s.nav))
    });
    match name {
        "workspace.open" => return workspace::open(),
        "workspace.close" => return workspace::close(),
        "workspace.go" => return workspace::go(id.as_deref()),
        "settings.open" => return settings::open(),
        "worktree-manager" => return worktrees::open(),
        "rail" => return toggle_navigation(true),
        "nav" => return toggle_navigation(false),
        "dismiss" if SESSION.with_borrow(|s| !s.menu && s.nav) => return toggle_navigation(false),
        "dismiss" if SESSION.with_borrow(|s| !s.menu && !s.inspect) => return,
        "refresh" => return submit(name.into(), None),
        "palette" => return palette::toggle(false),
        "palette.clear" => return palette::clear(),
        "palette.waiting" => return palette::toggle(true),
        "palette.chat" => return palette::open_chat(id),
        "palette.start" => return palette::start(id),
        "close-editor" => return editor_dom::close(),
        "add-grant" | "add-skill" => return editor_dom::add(name),
        "skill.list" => return skills::list(),
        "skill.use" => return skills::add(),
        "workspace-preset" => return picker::workspace_preset(),
        "profile.discover-local" => return picker::discover_local(),
        "profile.create" | "profile.edit" | "profile.archive" | "profile.duplicate" => {
            return editor_dom::open(name, id.as_deref().unwrap_or_default());
        }
        "pair" => {
            if SESSION.with_borrow(|s| s.desktop) {
                return;
            }
            if let Some(e) = element("token").and_then(|e| e.dyn_into::<HtmlInputElement>().ok()) {
                let token = e.value();
                e.set_value("");
                return submit(name.into(), Some(json!({"token":token.trim()}).to_string()));
            }
        }
        "profile.preflight"
        | "start"
        | "stop"
        | "mission.approval"
        | "supervisor.attach"
        | "supervisor.ask"
        | "supervisor.disable"
        | "supervisor.enable"
        | observation::ACTION => {
            let input = if name == "start" {
                "objective"
            } else {
                "question"
            };
            let text = if name == observation::ACTION || name == "mission.approval" {
                id
            } else if name == "profile.preflight" {
                None
            } else if name == "supervisor.attach" {
                element("adviser")
                    .and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
                    .map(|e| e.value())
            } else {
                input_text(input).map(|e| e.value())
            }
            .unwrap_or_default();
            let Ok(crypto) = web_sys::window().unwrap_throw().crypto() else {
                return;
            };
            let command = SESSION.with_borrow(|s| s.command(crypto.random_uuid(), name, &text));
            match command {
                Ok(c) => {
                    return submit(name.into(), Some(serde_json::to_string(&c).unwrap_throw()))
                }
                Err(message) => SESSION.with_borrow_mut(|s| s.notice = Some(message.to_owned())),
            }
        }
        _ => SESSION.with_borrow_mut(|s| match name {
            "scope-primary" => s.supervisor_mission = None,
            "scope-mission" => {
                if let Some(m) = s.mission() {
                    s.supervisor_mission = Some(m.id.clone());
                }
            }
            "mission" | "new" => {
                s.chat.open = false;
                s.supervisor_mission = None;
                s.selected = id;
                s.drafting = name == "new";
                s.menu = false;
                s.nav = false;
                if overlays_main() {
                    s.inspect = false;
                }
            }
            "inspect" => {
                s.inspect = !s.inspect;
                s.nav = false;
            }
            "dismiss" => {
                if s.menu {
                    s.menu = false;
                } else {
                    s.inspect = false;
                }
            }
            "tasks" | "supervisor" | "profiles" | "router" => {
                s.panel = match name {
                    "supervisor" => Panel::Supervisor,
                    "profiles" => Panel::Profiles,
                    "router" => Panel::Router,
                    _ => Panel::Tasks,
                };
                s.inspect = true;
                s.nav = false;
            }
            _ => {}
        }),
    }
    if name == "start" && composer_warning() {
        // Eligibility belongs to the selected profile, not the workspace.
        // Do not resurrect the old alert after a profile change or redraw.
        SESSION.with_borrow_mut(|s| {
            if view::inline_start_alert(s) {
                s.notice = None;
            }
        });
        return;
    }
    if binding != SESSION.with_borrow(Session::private_binding) {
        if let Some(input) = input_text("question") {
            input.set_value("");
        }
    }
    if name == "supervisor"
        && SESSION.with_borrow(|s| {
            !s.desktop && (s.chat.open || s.mission().is_some_and(|m| m.execution.is_some()))
        })
    {
        chatting::request("chat.refresh");
    }
    if panel_only && switch_detail_tab(name).or_else(update_inspector).is_some() {
        if matches!(name, "scope-primary" | "scope-mission") {
            focus(name);
        }
        return;
    }
    if !switch_only || switch::update().is_none() {
        draw();
    }
    if name == "mission" {
        focus("feed");
    }
    if name == "new" {
        focus("objective");
    }
    if matches!(name, "new" | "mission") {
        if let Some(feed) = element("feed") {
            feed.set_scroll_top(0);
        }
    }
}

fn on(event: &str, cb: impl FnMut(Event) + 'static) -> Result<(), JsValue> {
    let listener = Closure::wrap(Box::new(cb) as Box<dyn FnMut(Event)>);
    document().add_event_listener_with_callback(event, listener.as_ref().unchecked_ref())?;
    listener.forget();
    Ok(())
}

#[wasm_bindgen(start)]
pub fn mount() -> Result<(), JsValue> {
    mark("dreaming:wasm-ready");
    // Only the shell's exact WebView origin uses local recovery and no SSE.
    // As in the browser, the first real readback still has to succeed.
    let origin = web_sys::window().unwrap_throw().location().origin()?;
    let desktop = origin == "https://dreaming.localhost";
    SESSION.with_borrow_mut(|s| s.desktop = desktop);
    settings::load(desktop);
    if SESSION.with_borrow(|s| s.desktop) {
        rebind::listen()?;
        // A native menu grant is outside the renderer. Becoming active
        // re-reads it; we never carry or mint the grant here.
        let resume = Closure::wrap(Box::new(|| {
            if SESSION.with_borrow(|s| s.paired && s.chat.open) {
                chatting::request("chat.refresh");
            }
        }) as Box<dyn FnMut()>);
        web_sys::window()
            .unwrap_throw()
            .add_event_listener_with_callback("focus", resume.as_ref().unchecked_ref())?;
        resume.forget();
    }
    // A mobile drawer cannot keep a wider viewport inert after a resize.
    let resize = Closure::wrap(Box::new(|| {
        tail::check_position();
        if SESSION.with_borrow(|s| s.nav)
            && web_sys::window()
                .and_then(|w| w.inner_width().ok())
                .and_then(|n| n.as_f64())
                .is_some_and(|width| width > 720.0)
        {
            toggle_navigation(false);
            focus("toggle-rail");
        }
        if SESSION.with_borrow(|s| s.inspect) {
            drawer::sync();
        }
    }) as Box<dyn FnMut()>);
    web_sys::window()
        .unwrap_throw()
        .add_event_listener_with_callback("resize", resize.as_ref().unchecked_ref())?;
    resize.forget();
    if SESSION.with_borrow(|s| s.desktop) {
        // One-way wakeup from the private app window, not a command bus.
        // No event data, path or authority is consumed. The normal guarded
        // readback and pairing/sequence checks remain the sole data source.
        let notify = Closure::wrap(Box::new(chatting::invalidated) as Box<dyn FnMut()>);
        web_sys::window()
            .unwrap_throw()
            .add_event_listener_with_callback(
                "dreaming:chat-changed",
                notify.as_ref().unchecked_ref(),
            )?;
        notify.forget();
    }
    // A details toggle does not bubble. Reveal explicitly expanded
    // decisions, reported diffs or a model catalog, not every stream append.
    let disclose = Closure::wrap(Box::new(|ev: Event| {
        picker::reveal_catalog(&ev);
        chatting::reveal_receipt(ev);
    }) as Box<dyn FnMut(Event)>);
    document().add_event_listener_with_callback_and_bool(
        "toggle",
        disclose.as_ref().unchecked_ref(),
        true,
    )?;
    disclose.forget();
    let close_dialog = Closure::wrap(Box::new(|ev: Event| {
        workspace::closed(&ev);
        settings::closed(&ev);
        worktrees::closed(&ev);
        chatting::close_title_dialog(&ev);
        chatting::fork_draft::closed(&ev);
        find_text::quote::closed(ev);
    }) as Box<dyn FnMut(Event)>);
    document().add_event_listener_with_callback_and_bool(
        "close",
        close_dialog.as_ref().unchecked_ref(),
        true,
    )?;
    close_dialog.forget();
    // Capture the non-bubbling scroll on the current feed, not an older
    // detached transcript or an independently scrollable command receipt.
    let scroll = Closure::wrap(Box::new(|ev: Event| {
        if ev
            .target()
            .is_some_and(|e| e.dyn_ref::<Element>().is_some_and(|el| el.id() == "feed"))
        {
            tail::check_position();
        }
    }) as Box<dyn FnMut(Event)>);
    document().add_event_listener_with_callback_and_bool(
        "scroll",
        scroll.as_ref().unchecked_ref(),
        true,
    )?;
    scroll.forget();
    on("click", |ev| {
        let Some(target) = ev.target().and_then(|e| e.dyn_into::<Element>().ok()) else {
            return;
        };
        if target.id() == "chat-file" {
            if !ev.is_trusted() || !insert::choose() {
                ev.prevent_default();
            }
            return;
        }
        if target.id() == "workspace" && (SESSION.with_borrow(|s| s.nav) || drawer::covering()) {
            action("dismiss", None);
            return;
        }
        if target.has_attribute("data-diff-step") && diff_find::click(&target) {
            ev.prevent_default();
            return;
        }
        if let Ok(Some(button)) = target.closest("button[data-action]") {
            if let Some(name) = button.get_attribute("data-action") {
                ev.prevent_default();
                if name.starts_with("quote.") {
                    if ev.is_trusted() {
                        find_text::quote::click(&button);
                    }
                } else if name.starts_with("fork-draft.") {
                    if ev.is_trusted() {
                        chatting::fork_draft::click(&name, &button);
                    }
                } else if name == "chat.send" {
                    composer_input::send_button(&button);
                } else if name.starts_with("worktree-manager.") {
                    if ev.is_trusted() {
                        worktrees::click(&name, &button);
                    }
                } else if name == "worktree.create" {
                    picker::create();
                } else if name == "profile.models-page" {
                    if ev.is_trusted() {
                        picker::filter_models(Some(&button));
                    }
                } else if name == "profile.choose-model" {
                    if ev.is_trusted() {
                        picker::choose_model(&button);
                    }
                } else if name == "profile.check-desktop" {
                    profile_check::start(button);
                } else if name == "remove-entry" {
                    editor_dom::remove(&button);
                } else if name.starts_with("settings.") && name != "settings.open" {
                    settings::action(&button, &name, ev.is_trusted());
                } else if name == "details.keep" {
                    workspace::keep_editing();
                } else if name == "details.discard" {
                    if ev.is_trusted() {
                        workspace::discard_panel_draft(&button);
                    }
                } else {
                    action(&name, button.get_attribute("data-id"));
                }
            }
        }
    })?;
    on("submit", |ev| {
        ev.prevent_default();
        if let Some(name) = ev
            .target()
            .and_then(|e| e.dyn_into::<Element>().ok())
            .and_then(|e| e.get_attribute("data-action"))
        {
            if name.starts_with("profile.") {
                editor_dom::save(&name);
            } else if name != "chat.send" {
                // A model-ID input is allowed to receive native Enter, not to
                // implicitly activate Send (including when an IME commits).
                action(&name, None);
            }
        }
    })?;
    on("change", |ev| {
        if let Some(target) = ev.target().and_then(|el| el.dyn_into::<Element>().ok()) {
            if settings::change(&ev, &target) {
                return;
            }
            if target.id() == "worktree-base-ref" {
                return worktrees::base_changed();
            }
            if target.id() == "worktree-status-filter" {
                return worktrees::filter_changed(&target);
            }
            if target.id() == "chat-file" {
                if let Some(el) = target.dyn_ref::<HtmlInputElement>() {
                    insert::picked(el);
                }
                return;
            }
            picker::change(&target);
            chatting::change(&target);
        }
        if let Some(el) = ev
            .target()
            .and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
            .filter(|e| e.id() == "lead")
        {
            SESSION.with_borrow_mut(|s| s.profile = Some(el.value()));
            update_start_info();
        }
    })?;
    on("cancel", |ev| {
        if ev
            .target()
            .and_then(|e| e.dyn_into::<Element>().ok())
            .is_some_and(|e| e.id() == "chat-file")
        {
            insert::clear();
        }
    })?;
    on("input", |ev| {
        if let Some(target) = ev.target().and_then(|e| e.dyn_into::<Element>().ok()) {
            if settings::search_input(&target) {
                return;
            }
            if target.matches(".diff-find input").unwrap_or(false) {
                return diff_find::input(&target);
            }
            if target.id() == "worktree-filter" {
                return worktrees::filter_changed(&target);
            }
            if target.id() == "profile-model-search" {
                return picker::filter_models(None);
            }
            if target.id() == "thread-query" {
                return find_text::action("input");
            }
            chatting::input(&target);
            skills::input(&target);
        }
        if let Some(prompt) = ev
            .target()
            .and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok())
            .filter(|e| e.id() == "profile-prompt")
        {
            let _ = prompt.set_attribute("data-edited", "true");
            return;
        }
        if let Some(input) = ev
            .target()
            .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            .filter(|e| e.id() == "search")
        {
            palette::filter(&input.value());
        }
    })?;
    on("keydown", |ev| {
        let Some(key) = ev.dyn_ref::<KeyboardEvent>() else {
            return;
        };
        if chatting::title_key(key) {
            return;
        }
        if find_text::quote::modal() {
            if key.key() == "Escape" && !key.is_composing() {
                ev.prevent_default();
                find_text::cancel_quote();
            }
            return;
        }
        if !key.is_composing()
            && key.key_code() != 229
            && key
                .target()
                .and_then(|e| e.dyn_into::<Element>().ok())
                .is_some_and(|el| el.id() == "profile-model-search")
        {
            match key.key().as_str() {
                "Enter" => {
                    ev.prevent_default();
                    return;
                }
                "Escape" => {
                    ev.prevent_default();
                    if let Some(catalog) = element("profile-catalog") {
                        let _ = catalog.remove_attribute("open");
                        focus("profile-catalog-toggle");
                    }
                    return;
                }
                _ => {}
            }
        }
        if key.is_composing()
            || (key.repeat() && key.key() != "Tab")
            || !SESSION.with_borrow(|s| s.paired)
        {
            return;
        }
        if settings::active() {
            if key.key() == "Escape" {
                key.prevent_default();
                settings::close();
            }
            return;
        }
        if worktrees::modal() {
            worktrees::escape(key);
            return;
        }
        if element("workspace-actions").is_some() {
            if key.key() == "Escape" {
                key.prevent_default();
                workspace::close();
            }
            return;
        }
        if element("mission-search").is_some() {
            palette::key(key);
            return;
        }
        if element("profile-editor").is_some() {
            if key.key() == "Escape" {
                ev.prevent_default();
                editor_dom::close();
            }
            return;
        }
        if key.key() == "Tab" && drawer::covering() {
            drawer::wrap(key);
            return;
        }
        if key.key() == "Tab" && SESSION.with_borrow(|s| s.nav) {
            if let Some(active) = document().active_element() {
                if !key.shift_key()
                    && active.get_attribute("data-action").as_deref() == Some("router")
                {
                    key.prevent_default();
                    focus("close-nav");
                } else if key.shift_key() && active.id() == "close-nav" {
                    key.prevent_default();
                    focus("nav-cockpit");
                }
            }
        }
        if diff_find::key(key) || find_text::key(key) {
            ev.prevent_default();
            return;
        }
        let name = match key.key().as_str() {
            "z" | "Z"
                if (key.meta_key() || key.ctrl_key())
                    && !key.shift_key()
                    && !key.alt_key()
                    && document()
                        .active_element()
                        .is_some_and(|e| e.id() == "message")
                    && insert::undo() =>
            {
                ev.prevent_default();
                return;
            }
            "k" | "K" if settings::default_quick_switch(key) => "palette",
            "F8" if settings::workspace_f8(key) => "palette",
            "a" | "A"
                if key.alt_key()
                    && !key.ctrl_key()
                    && !key.meta_key()
                    && !key.shift_key()
                    && element("chat-awaiting").is_some_and(|el| !el.has_attribute("hidden")) =>
            {
                "palette.waiting"
            }
            "n" | "N" if key.alt_key() => "new",
            "c" | "C" if key.alt_key() => "chat.new",
            "Enter" => {
                let Some(intent) = composer_input::shortcut(key) else {
                    return;
                };
                intent
            }
            "Escape" if patch::escape() => {
                ev.prevent_default();
                return;
            }
            "Escape" => "dismiss",
            _ => return,
        };
        ev.prevent_default();
        action(name, None);
    })?;
    draw();
    submit("refresh".into(), None);
    Ok(())
}
