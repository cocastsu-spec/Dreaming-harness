//! One local, read-only selected-view advisory. The event is forgeable and
//! intentionally not authority. No Tauri command, request or global callback.
//! A later genuine native gesture and independent host proof remain required.
use super::*;

const EVENT: &str = "dreaming:chat-export-advisory";
const PROPERTY: &str = "dreamingChatExportV1";
const MARKER: &str = "data-chat-export-view";

thread_local! {
    // Nonsecret view lifetime only. Never hold a detached node or transcript.
    static VIEW: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn history() -> Option<Element> {
    let nodes = document().query_selector_all("#chat-history").ok()?;
    if nodes.length()!=1 { return None; }
    let node = nodes.item(0)?.dyn_into::<Element>().ok()?;
    node.is_connected().then_some(node)
}

pub(super) fn retire() {
    // Clear the local witness even when the old DOM cannot be found. A
    // surviving old attribute cannot bridge navigation or a complete redraw.
    // No DOM query on ordinary navigation/draw if no native pull has
    // minted a marker. The hot path pays only a tiny empty-slot check.
    if VIEW.with_borrow_mut(Option::take).is_some() {
        if let Some(node)=history() { let _=node.remove_attribute(MARKER); }
    }
}

fn token(node: &Element) -> Option<String> {
    let old = node.get_attribute(MARKER);
    if VIEW.with_borrow(|slot|
        crate::export_view::retained_view_uuid(slot.as_deref(),old.as_deref()).is_some()) {
        return old;
    }
    let value=web_sys::window()?.crypto().ok()?.random_uuid();
    if !crate::export_view::view_uuid(&value) { return None; }
    node.set_attribute(MARKER,&value).ok()?;
    VIEW.with_borrow_mut(|slot| *slot=Some(value.clone()));
    Some(value)
}

fn advisory() -> Option<String> {
    SESSION.with(|session| {
        let s=session.try_borrow().ok()?;
        let selected=crate::export_view::selected(&s)?;
        if !palette::export_read_current(&s) { return None; }
        let node=history()?;
        if node.closest("#app #workspace #conversation #feed").ok().flatten().is_none()
            || node.closest("[hidden], [inert], [aria-hidden=true]").ok()?.is_some()
            || node.dyn_ref::<HtmlElement>().is_none_or(|el| el.offset_width()==0 || el.offset_height()==0)
            || document().query_selector("dialog[open], [aria-modal=true]").ok()?.is_some()
        {
            return None;
        }
        selected.advisory(&token(&node)?,PAIRING.get(),NAVIGATION.get())
    })
}

pub(super) fn listen() -> Result<(), JsValue> {
    on(EVENT, |event| {
        let key=JsValue::from_str(PROPERTY);
        // The fresh event object is not a command or a persistent state slot.
        // Do not even inspect caller fields. Clear it before any fallible work.
        if js_sys::Reflect::set(event.as_ref(),&key,&JsValue::NULL).ok()!=Some(true) { return; }
        if let Some(value)=advisory() {
            let _=js_sys::Reflect::set(event.as_ref(),&key,&JsValue::from_str(&value));
        }
    })
}
