//! An upper bound on *display*, never on send authority. Only an
//! authenticated host read can provide new choices. No polling, launch,
//! permission transfer, saved expiry, or desktop router endpoint.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Read {
    fence: u32,
    wall: f64,
    tick: f64,
}

thread_local! {
    static FENCE: Cell<u32> = const { Cell::new(0) };
    static ACTIVE: Cell<Option<(Read, f64, i32)>> = const { Cell::new(None) };
    static ALARM: Closure<dyn Fn()> = Closure::new(expire);
}

fn tick() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(f64::NAN, |p| p.now())
}

pub(super) fn begin() -> Read {
    Read {
        fence: FENCE.get(),
        wall: js_sys::Date::now(),
        tick: tick(),
    }
}

fn cancel() {
    if let Some((_, _, timer)) = ACTIVE.take() {
        web_sys::window()
            .unwrap_throw()
            .clear_timeout_with_handle(timer);
    }
}

pub(super) fn reset() {
    cancel();
    FENCE.set(FENCE.get().wrapping_add(1));
}

impl Read {
    fn remaining(self, ms: f64) -> Option<i32> {
        let wall = js_sys::Date::now() - self.wall;
        let elapsed = tick() - self.tick;
        let left = ms - wall.max(elapsed);
        (self.fence == FENCE.get()
            && wall >= 0.
            && elapsed >= 0.
            && (1.0..=3_600_000.).contains(&left))
        .then_some(left as i32)
    }

    fn arm(self, ms: u64, editor: bool) -> Option<()> {
        let left = self.remaining(ms as f64)?;
        // A separate profile read may shorten, never extend a previously
        // displayed catalog. An ordinary replacement retires old choices.
        if editor {
            if let Some((prior, budget, _)) = ACTIVE.get() {
                if prior.remaining(budget)? <= left {
                    return Some(());
                }
            }
        }
        let handle = ALARM.with(|cb| {
            web_sys::window()?
                .set_timeout_with_callback_and_timeout_and_arguments_0(
                    cb.as_ref().unchecked_ref(),
                    left,
                )
                .ok()
        })?;
        cancel();
        ACTIVE.set(Some((self, ms as f64, handle)));
        Some(())
    }

    // Strip the changing transport hint before workspace comparisons.
    // An absent/expired bound, denial or reply crossing a previous denial
    // must never revive cached route options, even at the same revision.
    pub(super) fn observe(self, r: &mut Value, editor: bool) {
        let status = r["status"].as_str().unwrap_or_default();
        let absent = matches!(
            status,
            "unconfigured"
                | "authorization_required"
                | "forbidden"
                | "disabled"
                | "service_changed"
        );
        if absent {
            let name = status.to_owned();
            *r = masked(&name);
            retire(r);
            return;
        }
        let budget = r
            .as_object_mut()
            .and_then(|m| m.remove("displayForMs"))
            .and_then(|v| v.as_u64());
        let known = matches!(
            r["status"].as_str(),
            Some(
                "available"
                    | "partial"
                    | "offline"
                    | "stale"
                    | "quota_exhausted"
                    | "rate_limited"
                    | "pending"
                    | "incompatible"
                    | "unsupported"
            )
        );
        if !known
            || r["schemaVersion"] != 1
            || r["source"] != "cockpit-tools"
            || !r["instanceId"].is_string()
            || budget
                .filter(|ms| (1..=3_600_000).contains(ms))
                .and_then(|ms| self.arm(ms, editor))
                .is_none()
        {
            *r = masked("unverified");
            retire(r);
        }
    }
}

fn masked(status: &str) -> Value {
    json!({"source":"cockpit-tools","schemaVersion":1,"pin":null,"status":status})
}

pub(super) fn check() -> bool {
    if ACTIVE
        .get()
        .is_some_and(|(stamp, ms, _)| stamp.remaining(ms).is_none())
    {
        expire();
        return false;
    }
    true
}

pub(super) fn expire() {
    if ACTIVE.get().is_some() {
        invalidate();
    }
}

pub(super) fn invalidate() {
    retire(&masked("unverified"));
}

fn retire(replacement: &Value) {
    reset();
    picker::retire_catalog();
    let routed = SESSION.with_borrow_mut(|s| {
        let w = s.data.as_mut()?;
        if w.router
            .as_ref()
            .is_none_or(|r| !r["instanceId"].is_string())
        {
            return None;
        }
        w.router = Some(replacement.clone());
        Some(
            s.chat
                .thread()
                .map_or(s.chat.route.is_some(), |t| t.cockpit_pin.is_some()),
        )
    });
    let Some(routed) = routed else { return };
    if element("router-result").is_some() {
        if let Some(content) = element("detail-content") {
            SESSION.with_borrow(|s| {
                if let Some(w) = &s.data {
                    content.set_inner_html(&view::router(s, w).into_string());
                }
            });
        }
    }
    // Do not rerender a composer or replace an approval on a timer.
    if let Ok(Some(option)) = document().query_selector("#chat-provider option[value=cockpit]") {
        if routed {
            let _ = option.set_attribute("disabled", "");
            option.set_text_content(Some("Cockpit · Unavailable"));
        } else {
            option.remove();
        }
    }
    if routed {
        if let Some(button) = element("copy-draft") {
            let _ = button.set_attribute("disabled", "");
        }
        if let Some(note) = element("draft-recipient") {
            note.set_text_content(Some(
                "Cockpit unavailable. Refresh before copying this draft.",
            ));
        }
        for id in ["chat-model", "chat-effort"] {
            if let Some(select) = element(id) {
                let _ = select.set_attribute("disabled", "");
                select.set_inner_html("<option disabled selected>Unavailable</option>");
            }
        }
        if let Ok(Some(button)) = document().query_selector(".chat-composer button.primary") {
            let _ = button.set_attribute("disabled", "");
        }
        if let Some(note) = element("chat-cockpit-state") {
            note.set_text_content(Some(
                "Check Cockpit before sending. Your draft is unchanged.",
            ));
        }
    }
}
