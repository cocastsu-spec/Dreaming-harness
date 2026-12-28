//! Preload just the open editor's authorized choices, not every workspace
//! readback. Switching a model never fetches, recreates the dialog or touches
//! user-written instructions, permissions and skills.
use super::*;
use crate::{choices::Choices, editor_view};

/// Keep existing skills, text, model and name intact. Never replace an
/// existing permission table or opt the owner out of a Supervisor.
pub(super) fn workspace_preset() {
    let (Some(container), Some(grants), Some(supervisor)) = (
        element("launch-options"),
        element("grant-items"),
        element("profile-supervises").and_then(|e| e.dyn_into::<HtmlInputElement>().ok()),
    ) else {
        return;
    };
    if BUSY.get() || grants.first_element_child().is_some() || supervisor.checked() {
        editor_dom::report("Keep your current permissions, or remove them and turn off Supervisor by default before applying this preset.");
        return;
    }
    let applied = OPEN.with_borrow_mut(|state| {
        let Some(c) = state else { return false };
        if !c.workspace_preset() {
            return false;
        }
        container.set_inner_html(&editor_view::launch_fields(c).into_string());
        true
    });
    if !applied {
        return;
    }
    for (key, value) in [("profile-role", "engineer"), ("profile-mode", "ask")] {
        if let Ok(Some(el)) =
            document().query_selector(&format!("#profile-editor [data-field={key}]"))
        {
            if let Some(field) = el.dyn_ref::<HtmlSelectElement>() {
                field.set_value(value);
            }
        }
    }
    for (key, value) in [("provider_instance", "codex"), ("environment", "project")] {
        if let Some(el) = element(key).and_then(|e| e.dyn_into::<HtmlInputElement>().ok()) {
            el.set_value(value);
        }
    }
    let mut rows = String::new();
    for (capability, resource) in [
        ("read", "host-readable"),
        ("write", "project"),
        ("shell", "sandbox"),
    ] {
        rows.push_str(
            &crate::editor::grant(&json!({"capability":capability, "resource":resource}))
                .into_string(),
        );
    }
    grants.set_inner_html(&rows);
    enable_save(can_save());
    editor_dom::report(
        "Workspace preset applied. Review the model, instructions and permissions before saving.",
    );
    focus("model");
}

thread_local! {
    static OPEN: RefCell<Option<Choices>> = const {RefCell::new(None)};
}

pub(super) fn retire_catalog() {
    OPEN.with_borrow_mut(|open| {
        if let Some(c) = open {
            if c.retire_catalog() {
                if c.native() {
                    // Preserve the typed CLI ID and its selection. Only the
                    // suggestions and reasoning levels came from Cockpit.
                    if let Some(catalog) = element("profile-catalog") {
                        catalog.remove();
                    }
                    if let Some(suggestions) = element("profile-models") {
                        suggestions.remove();
                    }
                    if let Some(level) = element("reasoning") {
                        level.set_inner_html(&editor_view::options(&c.reasoning).into_string());
                        let _ = level.toggle_attribute_with_force(
                            "disabled",
                            editor_view::locked(&c.reasoning),
                        );
                    }
                    note("model-note", c.visible_model_note());
                } else if let Some(container) = element("model-options") {
                    container.set_inner_html(&editor_view::model_fields(c).into_string());
                }
            }
        }
    });
}

pub(super) fn clear() {
    discard_worktree_bases();
    clear_profile_base_source();
    OPEN.replace(None);
}

pub(super) fn open(profile: &Value) {
    discard_worktree_bases();
    clear_profile_base_source();
    OPEN.replace(Some(Choices::loading(profile)));
    load(false);
}

pub(super) fn can_save() -> bool {
    if named_save_fenced() { return false; }
    OPEN.with_borrow(|state| {
        // Duplicate/archive have no picker. An invalidated create/edit
        // dialog still has its empty container and must remain unsavable.
        state.as_ref().map_or_else(
            || element("launch-options").is_none(),
            |c| {
                !c.loading
                    && !c.create_pending
                    && !c.local_pending
                    && (c.native() || c.model.iter().any(|m| m.selected && !m.id.is_empty()))
            },
        )
    })
}

fn enable_save(enabled: bool) {
    if let Ok(Some(button)) = document().query_selector("#profile-editor button[type=submit]") {
        if enabled {
            let _ = button.remove_attribute("disabled");
        } else {
            let _ = button.set_attribute("disabled", "");
        }
    }
}

pub(super) fn invalidate() {
    discard_worktree_bases();
    clear_profile_base_source();
    if OPEN.take().is_some() {
        if let Some(container) = element("launch-options") {
            container.set_text_content(None);
        }
        enable_save(false);
        editor_dom::report(
            "Workspace changed. Reopen this profile after refreshing the workspace.",
        );
    }
}

pub(super) fn create() {
    if named_creation_fenced() || BUSY.get()
        || !OPEN.with_borrow(|p| {
            p.as_ref()
                .is_some_and(|c| c.can_create && !c.create_pending && !c.local_pending)
        })
    {
        return;
    }
    discard_worktree_bases();
    load(true);
}

fn load(create: bool) {
    let Some(container) = element("launch-options") else {
        return;
    };
    let Some(mut query) = SESSION.with_borrow(|s| {
        let w = s.data.as_ref()?;
        (s.paired && !s.start_stale)
            .then(|| json!({"projectId":w.project_id,"expectedRevision":w.revision}))
    }) else {
        return invalidate();
    };
    let path = if create {
        let Ok(crypto) = web_sys::window().unwrap_throw().crypto() else {
            return;
        };
        query["requestId"] = json!(crypto.random_uuid());
        OPEN.with_borrow_mut(|state| {
            if let Some(c) = state {
                c.create_pending = true;
                container.set_inner_html(&editor_view::launch_fields(c).into_string());
            }
        });
        "/api/v1/worktrees"
    } else {
        "/api/v1/profile-options"
    };
    enable_save(false);
    mark("dreaming:choices-request");
    clear_profile_base_source();
    let base_source = base_scope();
    let pairing = PAIRING.get();
    spawn_local(async move {
        let observation = cockpit::begin();
        let mut reply = post(path, &query).await;
        if let Err(status @ (401 | 403)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if pairing != PAIRING.get() {
            return;
        }
        if let Ok(data) = reply.as_mut() {
            if data["projectId"] == query["projectId"]
                && data["revision"] == query["expectedRevision"]
                && data.get("router").is_some()
            {
                observation.observe(&mut data["router"], true);
            }
        }
        // A closed/reopened editor is a new permission snapshot even if it
        // refers to the same profile/version. Never paint into a replacement.
        if !container.is_connected() || OPEN.with_borrow(Option::is_none) {
            return;
        }
        let current = reply.as_ref().ok().filter(|data| {
            data["projectId"] == query["projectId"]
                && data["revision"] == query["expectedRevision"]
                && data["runtimes"].is_array()
                && data["worktrees"].is_array()
                && (!create || Choices::confirmed_worktree(data).is_some())
        });
        let Some(data) = current else {
            if matches!(reply, Err(409)) {
                SESSION.with_borrow_mut(|s| s.start_stale = true);
                chatting::session_info::retire();
                update_start_info();
            }
            // Delivery may have failed *after* a real checkout was created.
            // Retire the whole choice snapshot, not the owner's typed draft.
            // Reopening reads fresh options. Never retry the write here.
            OPEN.take();
            container.set_text_content(None);
            enable_save(false);
            editor_dom::report(if create {
                "Worktree creation unconfirmed. Check the project and reopen this profile before trying again."
            } else {
                "Could not load current options. Refresh the workspace and reopen this profile."
            });
            return;
        };
        let focus_id = document().active_element().and_then(|e| {
            if create && (e.tag_name() == "BODY" || e.id() == "create-worktree") {
                Some("worktree".to_owned())
            } else {
                container.contains(Some(&e)).then(|| e.id())
            }
        });
        OPEN.with_borrow_mut(|state| {
            if let Some(c) = state {
                c.apply(data);
                container.set_inner_html(&editor_view::launch_fields(c).into_string());
            }
        });
        bind_profile_base_source(&container, base_source);
        enable_save(can_save());
        if let Some(id) = focus_id {
            focus(&id);
        }
        mark("dreaming:choices-dom");
    });
}


// Optional named starting branches belong to one exact live profile editor.
// Opening an editor/disclosure performs no inventory read. A distinct trusted
// Browse button starts one read; a distinct Confirm button starts one write.
#[derive(Clone)]
struct BaseOwner {
    mark: std::rc::Rc<()>,
    dialog: Element,
    pane: Element,
    scope: crate::choices::WorktreeBaseScope,
}

enum BasePhase {
    Reading,
    Ready { catalog: crate::choices::WorktreeBases, selected: Option<String> },
    Writing,
    ReadFailed,
    Blocked,
}

struct BaseFlow {
    owner: BaseOwner,
    phase: BasePhase,
}

struct ProfileBaseSource {
    dialog: Element,
    container: Element,
    scope: crate::choices::WorktreeBaseScope,
}

thread_local! {
    static WORKTREE_BASES: RefCell<Option<BaseFlow>> = const { RefCell::new(None) };
    static PROFILE_BASE_SOURCE: RefCell<Option<ProfileBaseSource>> = const { RefCell::new(None) };
}

// The original profile-options result must have been accepted by the same
// editor/scope. A newly current Workspace alone cannot revive an old editor.
fn bind_profile_base_source(container: &Element, prior: Option<crate::choices::WorktreeBaseScope>) {
    PROFILE_BASE_SOURCE.take();
    let (Some(scope), Some(dialog)) = (prior, element("profile-editor")) else { return; };
    if base_scope().as_ref() != Some(&scope)
        || !dialog.dyn_ref::<web_sys::HtmlDialogElement>().is_some_and(|x| x.open())
        || owned_profile_control(&dialog, "launch-options").as_ref() != Some(container)
    { return; }
    PROFILE_BASE_SOURCE.replace(Some(ProfileBaseSource { dialog, container:container.clone(), scope }));
}

fn clear_profile_base_source() { PROFILE_BASE_SOURCE.take(); }

fn base_source_owns(owner: &BaseOwner) -> bool {
    PROFILE_BASE_SOURCE.with_borrow(|source| source.as_ref().is_some_and(|s|
        s.scope == owner.scope && s.dialog == owner.dialog
        && owned_profile_control(&s.dialog, "launch-options").as_ref() == Some(&s.container)
        && s.container.contains(Some(&owner.pane))))
}

fn base_scope() -> Option<crate::choices::WorktreeBaseScope> {
    if BUSY.get() || rebind::preparing() { return None; }
    SESSION.with_borrow(|s| {
        let w = s.data.as_ref()?;
        (s.paired && s.ready && !s.menu && !s.start_stale && s.pending_revision.is_none())
            .then(|| crate::choices::WorktreeBaseScope { project:w.project_id.clone(), revision:w.revision,
                pairing:PAIRING.get(), navigation:NAVIGATION.get(), sequence:SEQUENCE.get() })
    })
}

fn owned_profile_control(root: &Element, id: &str) -> Option<Element> {
    let nodes = root.query_selector_all(&format!("#{id}")).ok()?;
    if nodes.length() != 1 { return None; }
    let control = nodes.item(0)?.dyn_into::<Element>().ok()?;
    (control.is_connected() && element(id).as_ref() == Some(&control)).then_some(control)
}

fn base_owner_dom(owner: &BaseOwner) -> bool {
    owner.dialog.is_connected()
        && owner.dialog.dyn_ref::<web_sys::HtmlDialogElement>().is_some_and(|x| x.open())
        && element("profile-editor").as_ref() == Some(&owner.dialog)
        && document().query_selector_all("#profile-editor").is_ok_and(|x| x.length() == 1)
        && owned_profile_control(&owner.dialog, "profile-worktree-bases-pane").as_ref() == Some(&owner.pane)
}

fn base_owner_current(owner: &BaseOwner) -> bool {
    base_owner_dom(owner) && base_source_owns(owner) && base_scope().as_ref() == Some(&owner.scope)
        && WORKTREE_BASES.with_borrow(|slot| slot.as_ref()
            .is_some_and(|flow| std::rc::Rc::ptr_eq(&flow.owner.mark, &owner.mark)))
}

fn base_flow_owner() -> Option<BaseOwner> {
    WORKTREE_BASES.with_borrow(|slot| slot.as_ref().map(|flow| flow.owner.clone()))
}

fn named_creation_fenced() -> bool {
    WORKTREE_BASES.with_borrow(|slot| slot.as_ref().is_some_and(|flow|
        matches!(&flow.phase, BasePhase::Reading | BasePhase::Writing | BasePhase::Blocked)))
}

fn named_save_fenced() -> bool {
    WORKTREE_BASES.with_borrow(|slot| slot.as_ref().is_some_and(|flow|
        matches!(&flow.phase, BasePhase::Writing | BasePhase::Blocked)))
}

fn discard_worktree_bases() {
    if let Some(flow) = WORKTREE_BASES.take() {
        // Scrub the old pane, even if an async task retains its DOM owner.
        flow.owner.pane.set_text_content(None);
    }
}

fn discard_base_reply(owner: &BaseOwner) {
    let owns = WORKTREE_BASES.with_borrow(|s| s.as_ref()
        .is_some_and(|f| std::rc::Rc::ptr_eq(&f.owner.mark, &owner.mark)));
    if !owns { return; }
    if base_owner_dom(owner) {
        // The exact editor still exists, but its authorization/selection scope
        // no longer does. Erase all old names and leave its creation inert.
        WORKTREE_BASES.with_borrow_mut(|slot| {
            if let Some(flow) = slot.as_mut() { flow.phase = BasePhase::Blocked; }
        });
        owner.pane.set_text_content(Some("Workspace changed. Close this editor and refresh before creating or saving."));
        base_disable(owner, "profile-worktree-bases-read", true);
        base_disable(owner, "create-worktree", true);
        base_disable(owner, "discover-local", true);
        enable_save(false);
    } else {
        discard_worktree_bases();
    }
}

fn base_disable(owner: &BaseOwner, id: &str, disabled: bool) {
    if let Some(el) = owned_profile_control(&owner.dialog, id) {
        let _ = el.toggle_attribute_with_force("disabled", disabled);
    }
}

fn base_visible_button(owner: &BaseOwner, button: &Element, id: &str) -> bool {
    base_owner_dom(owner)
        && owned_profile_control(&owner.dialog, id).as_ref() == Some(button)
        && !button.has_attribute("disabled")
        && button.closest("[inert],[hidden]").ok().is_some_and(|x| x.is_none())
        && button.dyn_ref::<HtmlElement>().is_some_and(|el| el.offset_width() > 0 && el.offset_height() > 0)
}

fn base_choice_ready() -> bool {
    OPEN.with_borrow(|slot| slot.as_ref().is_some_and(|c|
        c.can_create && !c.loading && !c.local_pending && !c.create_pending))
}

async fn base_exchange(path: &str, body: &Value) -> Result<Value, u16> {
    let deadline = ReadbackDeadline::arm().map_err(|_| 0u16)?;
    let reply = send(path, Some(body.to_string()), Some(&deadline)).await.map_err(|_| 0u16)?;
    if reply.status() != 200 { return Err(reply.status()); }
    let raw = JsFuture::from(reply.text().map_err(|_| 0u16)?).await.map_err(|_| 0u16)?
        .as_string().filter(|s| s.len() <= 512 * 1024).ok_or(0u16)?;
    crate::choices::decode_worktree_base_reply(&raw).ok_or(0u16)
}

pub(super) fn read_worktree_bases(button: &Element) {
    if named_creation_fenced() || !base_choice_ready() { return; }
    if let Some(previous) = base_flow_owner() {
        if !base_owner_current(&previous) { discard_base_reply(&previous); return; }
    }
    let (Some(scope), Some(dialog)) = (base_scope(), element("profile-editor")) else { return; };
    let Some(pane) = owned_profile_control(&dialog, "profile-worktree-bases-pane") else { return; };
    let owner = BaseOwner { mark:std::rc::Rc::new(()), dialog, pane, scope };
    if !base_source_owns(&owner) || !base_visible_button(&owner, button, "profile-worktree-bases-read") { return; }
    discard_worktree_bases();
    WORKTREE_BASES.replace(Some(BaseFlow { owner:owner.clone(), phase:BasePhase::Reading }));
    owner.pane.set_text_content(Some("Reading local starting branches…"));
    base_disable(&owner, "profile-worktree-bases-read", true);
    base_disable(&owner, "create-worktree", true);
    base_disable(&owner, "discover-local", true);
    let query = owner.scope.query();
    spawn_local(async move {
        let reply = base_exchange("/api/v1/worktree-inventory", &query).await;
        if let Err(code @ (401 | 403)) = &reply { return editor_dom::denied(owner.scope.pairing, *code); }
        if !base_owner_current(&owner) {
            discard_base_reply(&owner); return;
        }
        let catalog = reply.as_ref().ok().and_then(|r| crate::choices::WorktreeBases::accept(r, &owner.scope));
        if let Some(catalog) = catalog.filter(|_| base_choice_ready()) {
            owner.pane.set_inner_html(&editor_view::profile_worktree_base_picker(&catalog).into_string());
            WORKTREE_BASES.with_borrow_mut(|slot| {
                if let Some(flow) = slot.as_mut() { flow.phase = BasePhase::Ready {catalog, selected:None}; }
            });
            if let Some(read) = owned_profile_control(&owner.dialog, "profile-worktree-bases-read") {
                read.set_text_content(Some("Refresh local starting branches"));
            }
        } else {
            // No write has been sent. A project conflict is not permission to
            // fall back to HEAD or save a stale profile.
            let blocked = reply == Err(409);
            WORKTREE_BASES.with_borrow_mut(|slot| {
                if let Some(flow) = slot.as_mut() { flow.phase = if blocked { BasePhase::Blocked } else { BasePhase::ReadFailed }; }
            });
            owner.pane.set_text_content(Some(if blocked {
                "Workspace changed. Close this editor and refresh before creating or saving."
            } else {
                "Local starting branches are unavailable. Read again, or explicitly use the separate current HEAD action."
            }));
        }
        let disabled = named_creation_fenced() || !base_choice_ready();
        base_disable(&owner, "profile-worktree-bases-read", disabled);
        base_disable(&owner, "create-worktree", disabled);
        base_disable(&owner, "discover-local", named_creation_fenced() || OPEN.with_borrow(|slot| slot.as_ref()
            .is_none_or(|c| c.create_pending || c.local_pending)));
        enable_save(can_save());
    });
}

pub(super) fn choose_worktree_base(target: &Element) {
    let Some(owner) = base_flow_owner() else { return; };
    if !base_owner_current(&owner) { discard_base_reply(&owner); return; }
    if !base_choice_ready()
        || owned_profile_control(&owner.pane, "profile-worktree-base-ref").as_ref() != Some(target)
    { return; }
    let Some(select) = target.dyn_ref::<HtmlSelectElement>().filter(|el| !el.disabled()) else { return; };
    let value = select.value();
    let pick = WORKTREE_BASES.with_borrow_mut(|slot| {
        let flow = slot.as_mut()?;
        if let BasePhase::Ready { catalog, selected } = &mut flow.phase {
            let choice = catalog.pick(&value).cloned();
            *selected = choice.as_ref().map(|base| base.id.clone());
            choice
        } else { None }
    });
    if let Some(note) = owned_profile_control(&owner.pane, "profile-worktree-base-note") {
        note.set_text_content(Some(&match &pick {
            Some(base) => format!("Start from {} at the displayed local commit {}.", base.label, base.commit),
            None => "Select a listed local branch.".to_owned(),
        }));
    }
    base_disable(&owner, "profile-worktree-create-base", pick.is_none());
}

fn named_creation_blocked(owner: &BaseOwner, message: &'static str) {
    if !base_owner_current(owner) { discard_base_reply(owner); return; }
    WORKTREE_BASES.with_borrow_mut(|slot| {
        if let Some(flow) = slot.as_mut() { flow.phase = BasePhase::Blocked; }
    });
    OPEN.with_borrow_mut(|slot| if let Some(c) = slot.as_mut() { c.create_pending = false; });
    owner.pane.set_text_content(Some(message));
    base_disable(owner, "profile-worktree-bases-read", true);
    base_disable(owner, "create-worktree", true);
    base_disable(owner, "worktree", true);
    enable_save(false);
}

pub(super) fn create_from_worktree_base(button: &Element) {
    let Some(owner) = base_flow_owner() else { return; };
    if !base_owner_current(&owner) { discard_base_reply(&owner); return; }
    if !base_choice_ready()
        || !base_visible_button(&owner, button, "profile-worktree-create-base")
        || !owner.pane.contains(Some(button))
    { return; }
    let Some(select) = owned_profile_control(&owner.pane, "profile-worktree-base-ref")
        .and_then(|e| e.dyn_into::<HtmlSelectElement>().ok()).filter(|e| !e.disabled())
    else { return; };
    let picked = WORKTREE_BASES.with_borrow(|slot| {
        let flow = slot.as_ref()?;
        if let BasePhase::Ready { catalog, selected } = &flow.phase {
            let id = selected.as_deref()?;
            if select.value() != id { return None; }
            Some((catalog.clone(), catalog.pick(id)?.clone()))
        } else { None }
    });
    let Some((catalog, selected)) = picked else { return; };
    let Some(crypto) = web_sys::window().and_then(|w| w.crypto().ok()) else { return; };
    let Some(query) = catalog.write(&owner.scope, &selected.id, &crypto.random_uuid()) else { return; };
    OPEN.with_borrow_mut(|slot| if let Some(c) = slot.as_mut() { c.create_pending = true; });
    WORKTREE_BASES.with_borrow_mut(|slot| {
        if let Some(flow) = slot.as_mut() { flow.phase = BasePhase::Writing; }
    });
    owner.pane.set_text_content(Some("Creating one checkout from the displayed commit…"));
    base_disable(&owner, "profile-worktree-bases-read", true);
    base_disable(&owner, "create-worktree", true);
    base_disable(&owner, "worktree", true);
    base_disable(&owner, "discover-local", true);
    enable_save(false);
    spawn_local(async move {
        let reply = base_exchange("/api/v1/worktrees", &query).await;
        if let Err(code @ (401 | 403)) = &reply { return editor_dom::denied(owner.scope.pairing, *code); }
        if !base_owner_current(&owner) { discard_base_reply(&owner); return; }
        let Some(receipt) = reply.as_ref().ok().and_then(|r| catalog.receipt(r, &owner.scope)) else {
            return named_creation_blocked(&owner, if reply == Err(409) {
                "The branch or workspace changed. No retry was sent. Check Project actions → Worktrees, then refresh and reopen this profile."
            } else {
                "Creation was not confirmed. No retry was sent. Check Project actions → Worktrees, then refresh and reopen this profile."
            });
        };
        // Writer returns an ID, not the created checkout's commit. As in the
        // Manager, confirm against one fresh, read-only Git inventory.
        let confirmation = base_exchange("/api/v1/worktree-inventory", &owner.scope.query()).await;
        if let Err(code @ (401 | 403)) = &confirmation { return editor_dom::denied(owner.scope.pairing, *code); }
        if !base_owner_current(&owner) { discard_base_reply(&owner); return; }
        if !confirmation.as_ref().ok().is_some_and(|r| catalog.confirms(r, &owner.scope, &selected, &receipt)) {
            return named_creation_blocked(&owner,
                "Checkout registration at the chosen commit was not confirmed. No retry was sent. Check Project actions → Worktrees before reopening.");
        }
        let focus_owned = document().active_element().is_none_or(|el|
            el.tag_name() == "BODY" || owner.pane.contains(Some(&el)));
        let accepted = OPEN.with_borrow_mut(|slot| {
            let Some(c) = slot.as_mut() else { return false; };
            let Some(field) = owned_profile_control(&owner.dialog, "worktree")
                .and_then(|e| e.dyn_into::<HtmlSelectElement>().ok()) else { return false; };
            if !c.accept_named_creation(receipt) { return false; }
            field.set_inner_html(&editor_view::options(&c.worktree).into_string());
            field.set_disabled(editor_view::picker_disabled(&c.worktree, false));
            if let Some(note) = owned_profile_control(&owner.dialog, "worktree-note") {
                note.set_text_content(Some(&c.worktree_note));
                let _ = note.toggle_attribute_with_force("hidden", c.worktree_note.is_empty());
            }
            true
        });
        if !accepted { return named_creation_blocked(&owner,"Checkout may exist. The editor could not confirm its selection. Check Project actions → Worktrees."); }
        WORKTREE_BASES.take();
        owner.pane.set_text_content(Some("Checkout created and selected at the chosen commit. Save the profile to keep this choice."));
        let disabled = !base_choice_ready();
        base_disable(&owner, "create-worktree", disabled);
        base_disable(&owner, "profile-worktree-bases-read", disabled);
        // The named path never replaces the model selector/catalog or draft.
        base_disable(&owner, "discover-local", OPEN.with_borrow(|slot| slot.as_ref()
            .is_none_or(|c| c.create_pending || c.local_pending)));
        enable_save(can_save());
        if focus_owned {
            if let Some(el) = owned_profile_control(&owner.dialog, "worktree")
                .filter(|el| !el.has_attribute("disabled")).and_then(|el| el.dyn_into::<HtmlElement>().ok())
            { let _ = el.focus(); }
        }
    });
}

pub(super) async fn post(path: &str, query: &Value) -> Result<Value, u16> {
    let r = fetch(path, Some(query.to_string()))
        .await
        .map_err(|_| 0_u16)?;
    if !r.ok() {
        return Err(r.status());
    }
    let p = r.text().map_err(|_| 0_u16)?;
    let body = JsFuture::from(p)
        .await
        .map_err(|_| 0_u16)?
        .as_string()
        .ok_or(0_u16)?;
    serde_json::from_str(&body).map_err(|_| 0_u16)
}

/// Only the explicit button can start discovery. The replacement button is
/// also a request identity: closing, switching runtime, or replacing the
/// editor invalidates late replies, even for the same project and revision.
pub(super) fn discover_local() {
    if named_creation_fenced() || BUSY.get() {
        return;
    }
    let scope = || {
        SESSION.with_borrow(|s| {
            let w = s.data.as_ref()?;
            (s.paired && !s.start_stale).then(|| (w.project_id.clone(), w.revision))
        })
    };
    let (Some((project, revision)), Some(container)) = (scope(), element("model-options")) else {
        return;
    };
    let started = OPEN.with_borrow_mut(|state| {
        let Some(c) = state else { return false };
        if !c.begin_discovery() {
            return false;
        }
        container.set_inner_html(&editor_view::model_fields(c).into_string());
        true
    });
    if !started {
        return;
    }
    let Some(button) = element("discover-local") else {
        return invalidate();
    };
    enable_save(false);
    let pairing = PAIRING.get();
    spawn_local(async move {
        let query =
            json!({"projectId":project, "expectedRevision":revision, "discoverLocalCodex":true});
        let reply = post("/api/v1/profile-options", &query).await;
        if let Err(status @ (401 | 403)) = reply {
            return editor_dom::denied(pairing, status);
        }
        if pairing != PAIRING.get() || !button.is_connected() {
            return;
        }
        if matches!(reply, Err(409)) || scope() != Some((project.clone(), revision)) {
            return invalidate();
        }
        // The loading button was replaced at the explicit discovery click.
        // Only recover focus which is still on BODY before and after this
        // exact owned repaint. A user may have moved to the prompt or another
        // control while waiting, including one inside the model container.
        let body_focus = container.is_connected()
            && element("model-options").as_ref() == Some(&container)
            && container.contains(Some(&button))
            && document().active_element().is_some_and(|el| el.tag_name() == "BODY");
        let painted = OPEN.with_borrow_mut(|state| {
            if let Some(c) = state {
                let current = c.local_pending && c.native();
                c.finish_discovery(&reply.unwrap_or(Value::Null), &project, revision);
                container.set_inner_html(&editor_view::model_fields(c).into_string());
                current
            } else {
                false
            }
        });
        enable_save(can_save());
        if body_focus && painted
            && container.is_connected()
            && element("model-options").as_ref() == Some(&container)
            && document().active_element().is_some_and(|el| el.tag_name() == "BODY")
        {
            // A verified singleton can lock both native selects. Focus the
            // next usable control in the same mounted options, without
            // opening Browse, choosing a model, or submitting anything.
            for selector in [
                "input#model, select#model",
                "select#reasoning",
                "details#profile-catalog > summary#profile-catalog-toggle:first-child",
            ] {
                let Ok(Some(el)) = container.query_selector(selector) else { continue; };
                if !el.is_connected() || el.has_attribute("disabled")
                    || el.matches(":disabled").ok() != Some(false)
                    || !matches!(el.closest("[hidden], [inert], [aria-hidden=true]"), Ok(None))
                {
                    continue;
                }
                if let Some(el) = el.dyn_ref::<HtmlElement>()
                    .filter(|el| el.offset_width() > 0 && el.offset_height() > 0)
                {
                    let _ = el.focus();
                    break;
                }
            }
        }
    });
}

// The editor is a nested scroller. Reveal newly opened results rather
// than leaving the first choice obscured by its sticky Save footer.
pub(super) fn reveal_catalog(event: &Event) {
    let Some(details) = event
        .target()
        .and_then(|e| e.dyn_into::<Element>().ok())
        .filter(|el| el.id() == "profile-catalog" && el.has_attribute("open"))
    else {
        return;
    };
    let Ok(Some(body)) = details.closest(".editor-body") else {
        return;
    };
    let panel = body.get_bounding_client_rect();
    let row = details.get_bounding_client_rect();
    if row.top() < panel.bottom() && row.top() >= panel.top() {
        let delta = (row.bottom() + 8.0 - panel.bottom()).min(row.top() - panel.top());
        if delta > 0.0 {
            body.set_scroll_top(body.scroll_top() + scroll_units(&body, delta.ceil()));
        }
    }
}

pub(super) fn filter_models(page: Option<&Element>) {
    // A synchronous display expiry retires the Cockpit list, not a
    // previously verified local CLI catalog.
    cockpit::check();
    let (Some(input), Some(results)) = (
        element("profile-model-search").and_then(|e| e.dyn_into::<HtmlInputElement>().ok()),
        element("profile-model-results"),
    ) else {
        return;
    };
    let start = if let Some(button) = page {
        if !results.contains(Some(button)) || button.has_attribute("disabled") {
            return;
        }
        let Some(start) = button
            .get_attribute("data-offset")
            .and_then(|s| s.parse::<usize>().ok())
        else {
            return;
        };
        start
    } else {
        0
    };
    OPEN.with_borrow(|state| {
        if let Some(c) = state {
            results.set_inner_html(
                &editor_view::model_results(c, &input.value(), start).into_string(),
            );
        }
    });
    if page.is_some() {
        if let Some(first) = element("profile-model-list")
            .and_then(|list| list.first_element_child())
            .and_then(|row| row.dyn_into::<HtmlElement>().ok())
        {
            let _ = first.focus();
        }
    }
}

pub(super) fn choose_model(button: &Element) {
    cockpit::check();
    if BUSY.get() || !button.is_connected() || !SESSION.with_borrow(|s| s.paired && !s.start_stale)
    {
        return;
    }
    let (Some(id), Some(catalog), Some(field)) = (
        button.get_attribute("data-id"),
        element("profile-catalog"),
        element("model"),
    ) else {
        return;
    };
    if !catalog.has_attribute("open")
        || !catalog.contains(Some(button))
        || !OPEN.with_borrow(|state| {
            state
                .as_ref()
                .is_some_and(|c| c.catalog().any(|(available, _, _)| available == id))
        })
    {
        return;
    }
    // Use the ordinary editor change path. Re-selecting the same model,
    // like clicking its native option, must keep an explicit effort.
    if let Some(select) = field.dyn_ref::<HtmlSelectElement>() {
        if select.value() != id {
            select.set_value(&id);
            change(&field);
        }
    } else if let Some(input) = field.dyn_ref::<HtmlInputElement>() {
        if input.value() != id {
            input.set_value(&id);
            change(&field);
        }
    } else {
        return;
    }
    let _ = catalog.remove_attribute("open");
    if element("reasoning").is_some_and(|e| !e.has_attribute("disabled")) {
        focus("reasoning");
    } else if element("model").is_some_and(|e| !e.has_attribute("disabled")) {
        focus("model");
    } else {
        // A single selected model may have no reasoning choices either.
        focus("profile-catalog-toggle");
    }
}

pub(super) fn change(target: &Element) {
    let (field, value) = if let Some(el) = target
        .dyn_ref::<HtmlInputElement>()
        .filter(|e| e.name() == "runtime" && e.checked())
    {
        ("runtime".to_owned(), el.value())
    } else if let Some(el) = target
        .dyn_ref::<HtmlInputElement>()
        .filter(|e| e.id() == "model")
    {
        (el.id(), el.value())
    } else if let Some(el) = target
        .dyn_ref::<HtmlSelectElement>()
        .filter(|e| matches!(e.id().as_str(), "model" | "reasoning" | "worktree"))
    {
        (el.id(), el.value())
    } else {
        return;
    };
    OPEN.with_borrow_mut(|state| {
        let Some(c) = state else {
            return;
        };
        if !c.choose(&field, &value) {
            return;
        }
        if field == "runtime" {
            if let Some(input) =
                element("provider_instance").and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
            {
                if matches!(input.value().as_str(), "local" | "codex") && c.cli_configured {
                    input.set_value(if c.native() { "codex" } else { "local" });
                }
            }
            if let Some(el) =
                element("worktree").and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
            {
                el.set_inner_html(&editor_view::options(&c.worktree).into_string());
                el.set_disabled(editor_view::picker_disabled(&c.worktree, c.create_pending));
                note("worktree-note", &c.worktree_note);
            }
            if let Some(node) = element("model-options") {
                node.set_inner_html(&editor_view::model_fields(c).into_string());
            }
        } else if field == "worktree" {
            note("worktree-note", &c.worktree_note);
        } else {
            // Keep the model select and keyboard focus in place. Forcing focus
            // inside "change" can synchronously dispatch another change when
            // a previously edited text field blurs.
            if field == "model" {
                // Keep result buttons attached across a manual-ID blur so
                // the click that moved focus still reaches its intended row.
                let mut row =
                    element("profile-model-list").and_then(|list| list.first_element_child());
                while let Some(button) = row {
                    let pressed = button.get_attribute("data-id").as_deref() == Some(c.model_id());
                    let _ = button
                        .set_attribute("aria-pressed", if pressed { "true" } else { "false" });
                    row = button.next_element_sibling();
                }
                if let Some(el) =
                    element("reasoning").and_then(|e| e.dyn_into::<HtmlSelectElement>().ok())
                {
                    el.set_inner_html(&editor_view::options(&c.reasoning).into_string());
                    el.set_disabled(editor_view::locked(&c.reasoning));
                }
            }
            note("model-note", c.visible_model_note());
        }
    });
    enable_save(can_save());
    mark("dreaming:choice-change");
}

fn note(id: &str, text: &str) {
    if let Some(node) = element(id).and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
        node.set_hidden(text.is_empty());
        node.set_text_content(Some(text));
    }
}
