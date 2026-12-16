//! Session-local unsent objective. A read-only navigation can unmount the
//! textarea, but must not consume the draft or silently start a Mission.
use super::*;

#[derive(Default)]
struct Draft {
    value: String,
    selection: Option<(u32, u32, String)>,
}

type Scope = (String, u32);
thread_local! {
    static DRAFT: RefCell<Option<(Scope, Draft)>> = const { RefCell::new(None) };
}

fn current() -> Option<Scope> {
    SESSION.with_borrow(|s| {
        if !s.paired {
            return None;
        }
        Some((s.data.as_ref()?.project_id.clone(), PAIRING.get()))
    })
}

/// Capture only a field actually rendered for the current authenticated scope.
/// In particular a failed pairing or a new project cannot inherit a DOM value.
pub(super) fn capture() {
    let scope = current();
    DRAFT.with_borrow_mut(|draft| {
        let Some((bound, value)) = draft else { return };
        if scope.as_ref() != Some(bound) {
            *draft = None;
            return;
        }
        if let Some(field) = input_text("objective") {
            value.value = field.value();
            value.selection = (|| {
                Some((
                    field.selection_start().ok().flatten()?,
                    field.selection_end().ok().flatten()?,
                    field
                        .selection_direction()
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| "none".into()),
                ))
            })();
        }
    });
}

pub(super) fn restore(focused: bool) {
    let Some(field) = input_text("objective") else {
        return;
    };
    let Some(scope) = current() else {
        DRAFT.take();
        return;
    };
    if focused {
        focus("objective");
    }
    DRAFT.with_borrow_mut(|draft| {
        if !draft.as_ref().is_some_and(|(bound, _)| bound == &scope) {
            *draft = Some((scope, Draft::default()));
        }
        if let Some((_, state)) = draft {
            field.set_value(&state.value);
            if let Some((first, last, dir)) = &state.selection {
                let _ = field.set_selection_range_with_direction(*first, *last, dir);
            }
        }
    });
}

pub(super) fn unsent() -> bool {
    let scope = current();
    DRAFT.with_borrow(|draft| {
        draft
            .as_ref()
            .is_some_and(|(bound, state)| scope.as_ref() == Some(bound) && !state.value.is_empty())
    })
}

pub(super) fn submitted() -> Option<(Scope, String)> {
    Some((current()?, input_text("objective")?.value()))
}

/// Clear only the exact acknowledged draft, never edits made in the meantime.
/// Run outside the Session borrow after accepting the authoritative reply.
pub(super) fn consume(submitted: Option<(Scope, String)>) {
    let Some((scope, sent)) = submitted else {
        return;
    };
    capture();
    DRAFT.with_borrow_mut(|draft| {
        let Some((bound, state)) = draft else {
            return;
        };
        if *bound == scope && state.value == sent {
            *state = Draft::default();
            if let Some(field) = input_text("objective") {
                field.set_value("");
            }
        }
    });
}
