//! A responsive Details drawer may temporarily own focus. Restore only
//! the exact live control it displaced, and only before the user claims it.
use super::*;
use js_sys::WeakRef;
use std::rc::Rc;
use web_sys::FocusOptions;

const CLAIMS: &[&str] = &["blur", "pointerdown", "keydown"];

thread_local! {
    static RETURN: RefCell<Option<ReturnFocus>> = const { RefCell::new(None) };
}

struct ReturnFocus {
    origin: WeakRef<HtmlElement>,
    landing: WeakRef<HtmlElement>,
    claimed: Rc<Cell<bool>>,
    listener: Closure<dyn FnMut(Event)>,
}

impl Drop for ReturnFocus {
    fn drop(&mut self) {
        if let Some(landing) = self.landing.deref() {
            for name in CLAIMS {
                let _ = landing.remove_event_listener_with_callback(
                    name,
                    self.listener.as_ref().unchecked_ref(),
                );
            }
        }
    }
}

fn without_scroll(control: &HtmlElement) {
    let options = FocusOptions::new();
    options.set_prevent_scroll(true);
    let _ = control.focus_with_options(&options);
}

fn visible(control: &HtmlElement) -> bool {
    control.is_connected()
        && control.offset_width() > 0
        && control
            .closest("[inert], [hidden]")
            .ok()
            .flatten()
            .is_none()
}

pub(super) fn discard() {
    RETURN.with_borrow_mut(Option::take);
}

pub(super) fn handoff(landing: &HtmlElement, previous: Option<Element>) {
    discard();
    without_scroll(landing);
    let Some(origin) = previous
        .filter(|el| {
            el.closest("#project-nav, #mission-workspace")
                .ok()
                .flatten()
                .is_some()
        })
        .and_then(|el| el.dyn_into::<HtmlElement>().ok())
        .filter(|el| el.is_connected())
    else {
        return;
    };
    if !document()
        .active_element()
        .is_some_and(|el| el.is_same_node(Some(landing)))
    {
        return;
    }
    let claimed = Rc::new(Cell::new(false));
    let witness = Rc::clone(&claimed);
    let listener = Closure::<dyn FnMut(Event)>::new(move |_| witness.set(true));
    let transfer = ReturnFocus {
        origin: WeakRef::new(&origin),
        landing: WeakRef::new(landing),
        claimed,
        listener,
    };
    for name in CLAIMS {
        if landing
            .add_event_listener_with_callback(name, transfer.listener.as_ref().unchecked_ref())
            .is_err()
        {
            return;
        }
    }
    RETURN.replace(Some(transfer));
}

pub(super) fn restore(panel: &Element) {
    let Some(transfer) = RETURN.with_borrow_mut(Option::take) else {
        return;
    };
    let Some(landing) = transfer.landing.deref() else {
        return;
    };
    if transfer.claimed.get()
        || !panel.contains(Some(&landing))
        || !document()
            .active_element()
            .is_some_and(|el| el.is_same_node(Some(&landing)))
    {
        return;
    }
    let origin = transfer.origin.deref().filter(visible);
    drop(transfer);
    if let Some(origin) = origin {
        without_scroll(&origin);
    }
}
