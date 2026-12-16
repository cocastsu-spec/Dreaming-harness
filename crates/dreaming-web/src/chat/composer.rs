//! A local Stop intent is not a provider receipt. Keep uncertainty on the
//! exact viewed turn until a validated read proves the outcome or the owner
//! explicitly refreshes before deciding whether to request Stop again.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct StopTarget {
    project: String,
    thread: String,
    turn: String,
}

impl StopTarget {
    fn new(snapshot: &Snapshot, thread: &Thread) -> Self {
        Self {
            project: snapshot.project_id.clone(),
            thread: thread.id.clone(),
            turn: thread.turn_id.clone(),
        }
    }

    fn exact_row<'a>(&self, snapshot: &'a Snapshot) -> Option<&'a Thread> {
        if snapshot.project_id != self.project {
            return None;
        }
        let mut rows = snapshot.threads.iter().filter(|t| t.id == self.thread);
        let row = rows.next()?;
        (row.supervisor_for.is_none() && row.turn_id == self.turn && rows.next().is_none())
            .then_some(row)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn acknowledged(&self, snapshot: &Snapshot) -> bool {
        self.exact_row(snapshot).is_some_and(|t| {
            if t.stopping {
                t.active()
            } else {
                t.approval.is_none()
                    && matches!(t.status.as_str(), "completed" | "failed" | "interrupted")
            }
        })
    }
}

#[derive(Default)]
pub(super) struct Stops {
    requesting: Option<StopTarget>,
    uncertain: BTreeSet<StopTarget>,
}

impl Chat {
    fn viewed_stop(&self) -> Option<StopTarget> {
        Some(StopTarget::new(self.snapshot.as_ref()?, self.thread()?))
    }

    pub(super) fn stop_ready(&self, workspace: &Workspace) -> bool {
        self.snapshot.as_ref().is_some_and(|snapshot| {
            snapshot.project_id == workspace.project_id
                && !snapshot.project_id.is_empty()
                && self.viewed_stop().is_some_and(|target| {
                    !target.thread.is_empty()
                        && !target.turn.is_empty()
                        && !self.stop.uncertain.contains(&target)
                        && target
                            .exact_row(snapshot)
                            .is_some_and(|t| t.active() && !t.stopping)
                })
        })
    }

    pub(crate) fn stop_uncertain(&self) -> bool {
        !self.stop.uncertain.is_empty()
            && self
                .viewed_stop()
                .is_some_and(|target| self.stop.uncertain.contains(&target))
    }

    pub(crate) fn pending_feedback(&self) -> Option<&'static str> {
        if let Some(target) = &self.stop.requesting {
            return (self.viewed_stop().as_ref() == Some(target)).then_some("Requesting Stop…");
        }
        self.pending.then_some("Waiting for confirmation…")
    }

    pub(crate) fn feedback_error(&self) -> Option<&str> {
        if self.stop_uncertain() {
            Some("Stop not confirmed. Refresh chats before trying again.")
        } else {
            self.error.as_deref()
        }
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn begin_stop(&mut self) -> Option<StopTarget> {
        let target = self.viewed_stop()?;
        self.stop.requesting = Some(target.clone());
        Some(target)
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn stop_unconfirmed(&mut self, target: StopTarget) {
        self.stop.requesting = None;
        self.stop.uncertain.insert(target);
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn stop_refresh_target(&self) -> Option<StopTarget> {
        self.viewed_stop()
            .filter(|target| self.stop.uncertain.contains(target))
    }

    #[cfg(any(target_arch = "wasm32", test))]
    pub(crate) fn reconcile_stop(
        &mut self,
        snapshot: &Snapshot,
        explicit: Option<&StopTarget>,
        stopping: bool,
    ) {
        if stopping {
            self.stop.requesting = None;
        }
        self.stop.uncertain.retain(|target| {
            target.project == snapshot.project_id
                && !target.acknowledged(snapshot)
                && !(Some(target) == explicit
                    && target
                        .exact_row(snapshot)
                        .is_some_and(|t| t.active() && !t.stopping))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(turn: &str, status: &str, stopping: bool) -> Snapshot {
        serde_json::from_value(json!({
            "projectId": "project", "providers": [],
            "threads": [{ "id": "chat", "provider": "codex", "title": "title",
                "turnId": turn, "status": status, "stopping": stopping, "messages": [] }]
        }))
        .unwrap()
    }

    #[test]
    fn stop_feedback_is_exact_and_request_is_not_an_outcome() {
        let mut chat = Chat {
            selected: Some("chat".into()),
            pending: true,
            snapshot: Some(snapshot("first", "running", false)),
            ..Chat::default()
        };
        let workspace = Workspace {
            project_id: "project".into(),
            ..Workspace::default()
        };
        assert!(chat.stop_ready(&workspace));
        assert!(!chat.stop_ready(&Workspace::default()));
        let target = chat.begin_stop().unwrap();
        assert_eq!(chat.pending_feedback(), Some("Requesting Stop…"));
        chat.selected = None;
        assert_eq!(chat.pending_feedback(), None);
        chat.selected = Some("chat".into());
        assert!(!target.acknowledged(&snapshot("first", "running", false)));
        assert!(!target.acknowledged(&snapshot("second", "interrupted", false)));
        assert!(target.acknowledged(&snapshot("first", "running", true)));
        assert!(target.acknowledged(&snapshot("first", "completed", false)));
        assert_eq!(chat.stop_refresh_target(), None);
        chat.stop_unconfirmed(target.clone());
        assert_eq!(chat.stop_refresh_target().as_ref(), Some(&target));
        chat.selected = Some("peer".into());
        assert_eq!(chat.stop_refresh_target(), None);
        chat.selected = Some("chat".into());
        let current = snapshot("first", "running", false);
        chat.reconcile_stop(&current, None, false);
        assert!(chat.stop_uncertain());
        let mut peer = snapshot("second", "running", false);
        peer.threads[0].id = "peer".into();
        let other = StopTarget::new(&peer, &peer.threads[0]);
        chat.reconcile_stop(&current, Some(&other), false);
        assert!(chat.stop_uncertain());
        chat.reconcile_stop(&peer, Some(&target), false);
        assert!(chat.stop_uncertain());
        let mut duplicate = snapshot("first", "running", false);
        duplicate
            .threads
            .append(&mut snapshot("first", "running", false).threads);
        chat.reconcile_stop(&duplicate, Some(&target), false);
        assert!(chat.stop_uncertain());
        chat.reconcile_stop(&current, Some(&target), false);
        assert!(!chat.stop_uncertain());
        assert_eq!(chat.stop_refresh_target(), None);
        chat.snapshot = Some(duplicate);
        assert!(!chat.stop_ready(&workspace));
        chat.snapshot = Some(snapshot("", "running", false));
        assert!(!chat.stop_ready(&workspace));
    }
}
