//! Literal word matching for the owner-visible Quick switch.
//! Both inputs are already normalized by the WebView; IDs, transcript
//! content and hidden metadata never enter this matcher.

pub(crate) fn matches(terms: &[&str], title: &str, description: impl FnOnce() -> String) -> bool {
    // Keep the common title-only match cheap: obtain and normalize the
    // status only if a term is missing from the title.
    if terms.iter().all(|term| title.contains(*term)) {
        return true;
    }
    let description = description();
    terms
        .iter()
        .all(|term| title.contains(*term) || description.contains(*term))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(query: &str, title: &str, status: &str) -> bool {
        let terms: Vec<_> = query.split_whitespace().collect();
        matches(&terms, title, || status.to_owned())
    }

    #[test]
    fn terms_can_be_in_any_order_and_across_visible_fields() {
        let title = "kiểm tra cửa sổ β";
        assert!(hit("β completed kiểm", title, "completed"));
        assert!(hit("completed cửa", title, "completed"));
        assert!(hit("cửa sổ", title, "completed"));
        assert!(hit("completed", title, "completed"));
        assert!(!hit("β failed kiểm", title, "completed"));
        assert!(!hit("cửa transcript-only", title, "completed"));
    }

    #[test]
    fn whitespace_and_punctuation_remain_literal_and_all_terms_are_required() {
        let title = "alpha β [safe] task";
        assert!(!hit("  β\t[sa]\n", title, "completed"));
        assert!(hit("  β\t[safe]\n", title, "completed"));
        assert!(hit("alpha task", title, ""));
        assert!(!hit("al.* task", title, ""));
        assert!(!hit("opaque-id", title, "completed"));
        assert!(hit(" \t\n", title, ""));
    }

    #[test]
    fn status_normalization_is_not_needed_for_title_only_or_empty_queries() {
        assert!(matches(&[], "ordinary title", || panic!("status read")));
        assert!(matches(&["ordinary", "title"], "ordinary title", || {
            panic!("status read")
        }));
        assert!(matches(&["ordinary", "completed"], "ordinary title", || {
            "completed".into()
        }));
        assert!(!matches(&["ordinary", "completed"], "ordinary title", || {
            "stopped".into()
        }));
    }
}

/// Prepared, unwired local content-search prerequisite. The caller is the
/// authority for a current, already admitted ordinary conversation
/// projection. This module never reads Session, storage, DOM or transport.
/// Keep the title/status matcher above independent of this explicit mode.
#[allow(dead_code)]
pub(crate) mod content {
    use crate::chat::{find, Message};
    use std::{collections::BTreeSet, rc::Rc};

    const QUERY_SCALARS: usize = 128;
    const QUERY_BYTES: usize = 512;
    pub(crate) const THREAD_LIMIT: usize = 256;
    pub(crate) const MESSAGE_LIMIT: usize = 2048;
    const BODY_BYTES: usize = 64 * 1024;
    const TOTAL_BYTES: usize = 1024 * 1024;
    const RESULT_LIMIT: usize = 50;
    const ID_BYTES: usize = 512;

    /// Presentation lifetimes, not grants. The caller must retire results
    /// and advance its readback/modal lifetime on each corresponding
    /// boundary, including failed or revoked readbacks.
    #[derive(Clone, Copy)]
    pub(crate) struct View<'a> {
        pub(crate) project: &'a str,
        pub(crate) pairing: u32,
        pub(crate) workspace_revision: u64,
        pub(crate) readback_epoch: u64,
        pub(crate) modal_epoch: u64,
    }

    /// Some only after the caller has positively admitted an ordinary
    /// settled, nonarchived, non-Supervisor/non-Cockpit thread in this
    /// accepted view. An absent admission is never a fallback.
    #[derive(Clone, Copy)]
    pub(crate) struct Admission<'a> {
        pub(crate) project: &'a str,
        pub(crate) turn: &'a str,
        pub(crate) provider: &'a str,
        pub(crate) archive_revision: u32,
    }

    /// Borrow existing rows; do not copy/normalize an entire transcript.
    /// Pass the raw thread list and original message slices in snapshot
    /// order, including excluded rows so the structural limits and
    /// duplicate-ID check cannot be evaded by prefiltering.
    #[derive(Clone, Copy)]
    pub(crate) struct ThreadInput<'a> {
        pub(crate) id: &'a str,
        pub(crate) admission: Option<Admission<'a>>,
        pub(crate) messages: &'a [Message],
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Role {
        User,
        Assistant,
    }

    impl Role {
        fn parse(role: &str) -> Option<Self> {
            match role {
                "user" => Some(Self::User),
                "assistant" => Some(Self::Assistant),
                _ => None,
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Limit {
        Query,
        Threads,
        Messages,
        Body,
        TotalBody,
    }

    /// Distinct from a complete search with no matches. A budget failure
    /// yields no hits, never a deceptively empty successful result.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Unavailable {
        BlankQuery,
        InvalidQuery,
        InvalidScope,
        OverBudget(Limit),
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Coverage {
        CompleteLoadedScope,
        ResultLimit,
    }

    /// Exact source row, not a stable message ID, timestamp or permission.
    /// Span is in the original UTF-8 body, never the lowered text. One hit
    /// per matching message (its first literal occurrence), in input order.
    pub(crate) struct Locator {
        pub(crate) project: String,
        pub(crate) thread: String,
        pub(crate) turn: String,
        pub(crate) provider: String,
        pub(crate) archive_revision: u32,
        pub(crate) ordinal: usize,
        pub(crate) role: Role,
        pub(crate) span: (usize, usize),
    }

    struct Hit {
        locator: Locator,
        message_count: usize,
        // Private in-memory exact witness, shared with the admitted
        // snapshot. Never expose it as an attribute, log or serialized row.
        body: Rc<String>,
    }

    /// Ephemeral while this exact admitted view and query are current.
    /// Not Debug/Serialize; the private witness is not a display payload.
    pub(crate) struct Results {
        project: String,
        pairing: u32,
        workspace_revision: u64,
        readback_epoch: u64,
        modal_epoch: u64,
        query: String,
        hits: Vec<Hit>,
        coverage: Coverage,
    }

    impl Results {
        pub(crate) fn coverage(&self) -> Coverage {
            self.coverage
        }

        pub(crate) fn locators(&self) -> impl ExactSizeIterator<Item = &Locator> {
            self.hits.iter().map(|hit| &hit.locator)
        }

        /// Recheck a caller-owned slot against the same exact scope,
        /// original query, unique destination, admission and message
        /// witness. The caller must still check the actual mounted DOM
        /// and trusted selection; this is not navigation or authority.
        pub(crate) fn revalidate(
            &self,
            slot: usize,
            view: View<'_>,
            query: &str,
            threads: &[ThreadInput<'_>],
        ) -> Option<&Locator> {
            if self.project != view.project
                || self.pairing != view.pairing
                || self.workspace_revision != view.workspace_revision
                || self.readback_epoch != view.readback_epoch
                || self.modal_epoch != view.modal_epoch
                || self.query != query
            {
                return None;
            }
            check_input(view, threads).ok()?;
            let hit = self.hits.get(slot)?;
            let target = &hit.locator;
            let thread = threads.iter().find(|thread| thread.id == target.thread)?;
            let admission = thread.admission?;
            if admission.project != target.project
                || admission.turn != target.turn
                || admission.provider != target.provider
                || admission.archive_revision != target.archive_revision
                || thread.messages.len() != hit.message_count
            {
                return None;
            }
            let message = thread.messages.get(target.ordinal)?;
            (Role::parse(&message.role) == Some(target.role)
                && (Rc::ptr_eq(&message.text, &hit.body) || message.text == hit.body))
                .then_some(target)
        }
    }

    fn valid_id(value: &str) -> bool {
        value.len() <= ID_BYTES && !value.trim().is_empty() && !value.contains('\0')
    }

    fn check_input(view: View<'_>, threads: &[ThreadInput<'_>]) -> Result<(), Unavailable> {
        if !valid_id(view.project) {
            return Err(Unavailable::InvalidScope);
        }
        if threads.len() > THREAD_LIMIT {
            return Err(Unavailable::OverBudget(Limit::Threads));
        }
        // Count all raw rows before eligibility. Only lengths, not excluded
        // message bodies, are needed to enforce structural visit limits.
        let mut ids = BTreeSet::new();
        let mut messages = 0usize;
        for thread in threads {
            if !valid_id(thread.id) || !ids.insert(thread.id) {
                return Err(Unavailable::InvalidScope);
            }
            messages = messages
                .checked_add(thread.messages.len())
                .filter(|&n| n <= MESSAGE_LIMIT)
                .ok_or(Unavailable::OverBudget(Limit::Messages))?;
            if let Some(admitted) = thread.admission {
                if admitted.project != view.project
                    || !valid_id(admitted.turn)
                    || !valid_id(admitted.provider)
                {
                    return Err(Unavailable::InvalidScope);
                }
            }
        }
        // Preflight only positively admitted user/assistant input bodies.
        // An excluded receipt cannot become searchable or consume a text
        // normalization budget. All rows still consume the structural cap.
        let mut bytes = 0usize;
        for thread in threads.iter().filter(|thread| thread.admission.is_some()) {
            for message in thread
                .messages
                .iter()
                .filter(|message| Role::parse(&message.role).is_some())
            {
                let n = message.text.len();
                if n > BODY_BYTES {
                    return Err(Unavailable::OverBudget(Limit::Body));
                }
                bytes = bytes
                    .checked_add(n)
                    .filter(|&total| total <= TOTAL_BYTES)
                    .ok_or(Unavailable::OverBudget(Limit::TotalBody))?;
            }
        }
        Ok(())
    }

    /// Unicode scalar lowercase, literal contiguous substring, same fold
    /// and original UTF-8 offset mapping as the existing in-chat Find.
    /// No regex, canonical equivalence, accent stripping or hidden-field
    /// matching. All budgets are checked on raw input before folding.
    pub(crate) fn search(
        view: View<'_>,
        query: &str,
        threads: &[ThreadInput<'_>],
    ) -> Result<Results, Unavailable> {
        if query.len() > QUERY_BYTES || query.chars().count() > QUERY_SCALARS {
            return Err(Unavailable::OverBudget(Limit::Query));
        }
        if query.contains('\0') {
            return Err(Unavailable::InvalidQuery);
        }
        let needle = query.trim();
        if needle.is_empty() {
            return Err(Unavailable::BlankQuery);
        }
        check_input(view, threads)?;
        let needle = find::fold(needle);
        let mut hits = Vec::new();
        let mut coverage = Coverage::CompleteLoadedScope;
        'threads: for thread in threads {
            let Some(admitted) = thread.admission else {
                continue;
            };
            for (ordinal, message) in thread.messages.iter().enumerate() {
                let Some(role) = Role::parse(&message.role) else {
                    continue;
                };
                let (_, Some(span)) = find::locate(message.text.as_str(), &needle, 0) else {
                    continue;
                };
                // A 51st actual message hit distinguishes truncation from
                // exactly 50 complete hits. Never substitute another slot.
                if hits.len() == RESULT_LIMIT {
                    coverage = Coverage::ResultLimit;
                    break 'threads;
                }
                hits.push(Hit {
                    locator: Locator {
                        project: view.project.to_owned(),
                        thread: thread.id.to_owned(),
                        turn: admitted.turn.to_owned(),
                        provider: admitted.provider.to_owned(),
                        archive_revision: admitted.archive_revision,
                        ordinal,
                        role,
                        span,
                    },
                    message_count: thread.messages.len(),
                    body: Rc::clone(&message.text),
                });
            }
        }
        Ok(Results {
            project: view.project.to_owned(),
            pairing: view.pairing,
            workspace_revision: view.workspace_revision,
            readback_epoch: view.readback_epoch,
            modal_epoch: view.modal_epoch,
            query: query.to_owned(),
            hits,
            coverage,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn view() -> View<'static> {
            View {
                project: "p",
                pairing: 4,
                workspace_revision: 19,
                readback_epoch: 28,
                modal_epoch: 3,
            }
        }

        fn admitted() -> Admission<'static> {
            Admission {
                project: "p",
                turn: "turn-7",
                provider: "codex",
                archive_revision: 2,
            }
        }

        fn row(role: &str, text: impl Into<String>) -> Message {
            Message {
                role: role.to_owned(),
                text: Rc::new(text.into()),
            }
        }

        fn thread<'a>(id: &'a str, rows: &'a [Message]) -> ThreadInput<'a> {
            ThreadInput {
                id,
                admission: Some(admitted()),
                messages: rows,
            }
        }

        #[test]
        fn literal_unicode_has_original_utf8_spans_and_only_admitted_roles() {
            let excluded = [row("user", "💡 KIỂM TRA [x] İ")];
            let a = [
                row("tool", "💡 KIỂM TRA [x] İ"),
                row("user", "before 💡 KIỂM TRA [x] İ"),
                row("peer", "💡 KIỂM TRA [x] İ"),
                row("assistant", "kiểm tra [x] 💡 💡"),
                row("context", "KIỂM TRA [x]"),
                row("system", "KIỂM TRA [x]"),
                row("User", "KIỂM TRA [x]"),
            ];
            let b = [row("assistant", "another KiỂm TrA [x]")];
            let threads = [
                ThreadInput {
                    id: "excluded",
                    admission: None,
                    messages: &excluded,
                },
                thread("a", &a),
                thread("b", &b),
            ];
            let hits = search(view(), "  KIỂM tra [x]  ", &threads).unwrap();
            assert_eq!(hits.coverage(), Coverage::CompleteLoadedScope);
            let hits: Vec<_> = hits.locators().collect();
            assert_eq!(hits.len(), 3);
            for (hit, id, ordinal, role, body, expected) in [
                (hits[0], "a", 1, Role::User, &a[1], "KIỂM TRA [x]"),
                (hits[1], "a", 3, Role::Assistant, &a[3], "kiểm tra [x]"),
                (hits[2], "b", 0, Role::Assistant, &b[0], "KiỂm TrA [x]"),
            ] {
                assert_eq!(hit.thread, id);
                assert_eq!(hit.ordinal, ordinal);
                assert_eq!(hit.role, role);
                assert_eq!(&body.text[hit.span.0..hit.span.1], expected);
            }
            let emoji = search(view(), "💡", &threads).unwrap();
            assert_eq!(emoji.locators().len(), 2);
            assert_eq!(emoji.locators().nth(1).unwrap().ordinal, 3);
            let expanded = [row("assistant", "ß İ 💡")];
            let expanded_threads = [thread("expand", &expanded)];
            let hit = search(view(), "i", &expanded_threads).unwrap();
            let span = hit.locators().next().unwrap().span;
            assert_eq!(&expanded[0].text[span.0..span.1], "İ");
            assert_eq!(search(view(), ".*", &threads).unwrap().locators().len(), 0);
            let decomposed = [row("user", "e\u{301}")];
            let inputs = [thread("literal", &decomposed)];
            assert_eq!(search(view(), "é", &inputs).unwrap().locators().len(), 0);
            assert_eq!(search(view(), "e\u{301}", &inputs).unwrap().locators().len(), 1);
        }

        #[test]
        fn exact_slot_revalidation_never_retargets_same_role_or_changed_scope() {
            let a = [row("user", "same needle"), row("assistant", "needle again")];
            let b = [row("user", "same needle")];
            let threads = [thread("a", &a), thread("b", &b)];
            let hits = search(view(), "needle", &threads).unwrap();
            assert_eq!(hits.revalidate(0, view(), "needle", &threads).unwrap().thread, "a");
            assert_eq!(hits.revalidate(2, view(), "needle", &threads).unwrap().thread, "b");
            assert!(hits.revalidate(3, view(), "needle", &threads).is_none());
            assert!(hits.revalidate(0, view(), "Needle", &threads).is_none());
            for other in [
                View { project: "other", ..view() },
                View { pairing: 5, ..view() },
                View { workspace_revision: 20, ..view() },
                View { readback_epoch: 29, ..view() },
                View { modal_epoch: 4, ..view() },
            ] {
                assert!(hits.revalidate(0, other, "needle", &threads).is_none());
            }
            let edited = [row("user", "changed needle"), a[1].clone()];
            let retyped = [row("assistant", "same needle"), a[1].clone()];
            let moved = [a[1].clone(), a[0].clone()];
            let appended = [a[0].clone(), a[1].clone(), row("user", "later")];
            for different in [&edited[..], &retyped[..], &moved[..], &appended[..]] {
                let now = [thread("a", different), thread("b", &b)];
                assert!(hits.revalidate(0, view(), "needle", &now).is_none());
            }
            for admission in [
                None,
                Some(Admission { turn: "new-turn", ..admitted() }),
                Some(Admission { provider: "claude", ..admitted() }),
                Some(Admission { archive_revision: 3, ..admitted() }),
                Some(Admission { project: "other", ..admitted() }),
            ] {
                let now = [
                    ThreadInput { id: "a", admission, messages: &a },
                    thread("b", &b),
                ];
                assert!(hits.revalidate(0, view(), "needle", &now).is_none());
            }
            let gone = [thread("b", &b)];
            assert!(hits.revalidate(0, view(), "needle", &gone).is_none());
            let duplicate = [
                thread("a", &a),
                ThreadInput { id: "a", admission: None, messages: &[] },
            ];
            assert!(hits.revalidate(0, view(), "needle", &duplicate).is_none());
        }

        #[test]
        fn query_caps_apply_to_raw_bytes_and_scalars_before_trim_or_fold() {
            for query in ["a".repeat(QUERY_SCALARS), "💡".repeat(QUERY_SCALARS)] {
                assert!(search(view(), &query, &[]).is_ok());
            }
            for query in [
                "a".repeat(QUERY_SCALARS + 1),
                "💡".repeat(QUERY_SCALARS + 1),
                format!("{}a", " ".repeat(QUERY_SCALARS)),
            ] {
                assert!(matches!(
                    search(view(), &query, &[]),
                    Err(Unavailable::OverBudget(Limit::Query))
                ));
            }
            assert!(matches!(search(view(), " \t\n", &[]), Err(Unavailable::BlankQuery)));
            assert!(matches!(search(view(), "a\0b", &[]), Err(Unavailable::InvalidQuery)));
        }

        #[test]
        fn raw_thread_and_message_caps_count_excluded_rows_without_text_search() {
            let ids: Vec<_> = (0..=THREAD_LIMIT).map(|n| format!("id-{n}")).collect();
            let inputs: Vec<_> = ids.iter().map(|id| ThreadInput {
                id,
                admission: None,
                messages: &[],
            }).collect();
            assert!(search(view(), "needle", &inputs[..THREAD_LIMIT]).is_ok());
            assert!(matches!(
                search(view(), "needle", &inputs),
                Err(Unavailable::OverBudget(Limit::Threads))
            ));
            let rows = vec![row("tool", "needle"); MESSAGE_LIMIT + 1];
            let admitted = thread("a", &rows[..MESSAGE_LIMIT - 1]);
            let denied = ThreadInput { id: "b", admission: None, messages: &rows[..1] };
            let now = [admitted, denied];
            assert_eq!(search(view(), "needle", &now).unwrap().locators().len(), 0);
            let now = [admitted, ThreadInput { messages: &rows[..2], ..denied }];
            assert!(matches!(
                search(view(), "needle", &now),
                Err(Unavailable::OverBudget(Limit::Messages))
            ));
        }

        #[test]
        fn eligible_body_caps_preflight_exact_utf8_bytes_before_any_results() {
            let body = "💡".repeat(BODY_BYTES / 4);
            assert_eq!(body.len(), BODY_BYTES);
            let rows = vec![row("assistant", body); TOTAL_BYTES / BODY_BYTES + 1];
            let now = [thread("a", &rows[..TOTAL_BYTES / BODY_BYTES])];
            let hits = search(view(), "💡", &now).unwrap();
            assert_eq!(hits.locators().len(), TOTAL_BYTES / BODY_BYTES);
            assert_eq!(hits.coverage(), Coverage::CompleteLoadedScope);
            assert!(matches!(
                search(view(), "💡", &[thread("a", &rows)]),
                Err(Unavailable::OverBudget(Limit::TotalBody))
            ));
            let mixed = [
                row("user", "needle"),
                row("assistant", "a".repeat(BODY_BYTES + 1)),
            ];
            assert!(matches!(
                search(view(), "needle", &[thread("a", &mixed)]),
                Err(Unavailable::OverBudget(Limit::Body))
            ));
            let excluded = [
                row("user", "needle"),
                row("tool", "x".repeat(BODY_BYTES + 1)),
            ];
            assert_eq!(search(view(), "needle", &[thread("a", &excluded)]).unwrap().locators().len(), 1);
        }

        #[test]
        fn result_limit_distinguishes_exact_completion_from_first_fifty() {
            let a = vec![row("assistant", "needle needle"); RESULT_LIMIT - 1];
            let b = [row("user", "needle"), row("assistant", "needle")];
            let exact = [thread("a", &a), thread("b", &b[..1])];
            let results = search(view(), "needle", &exact).unwrap();
            assert_eq!(results.coverage(), Coverage::CompleteLoadedScope);
            assert_eq!(results.locators().len(), RESULT_LIMIT);
            let truncated = [thread("a", &a), thread("b", &b)];
            let results = search(view(), "needle", &truncated).unwrap();
            assert_eq!(results.coverage(), Coverage::ResultLimit);
            assert_eq!(results.locators().len(), RESULT_LIMIT);
            let last = results.locators().last().unwrap();
            assert_eq!((last.thread.as_str(), last.ordinal, last.span), ("b", 0, (0, 6)));
            assert!(results.revalidate(RESULT_LIMIT, view(), "needle", &truncated).is_none());
        }

        #[test]
        fn foreign_malformed_or_duplicate_scope_is_not_an_implicit_fallback() {
            let rows = [row("user", "needle")];
            for input in [
                thread("", &rows),
                thread("a\0b", &rows),
                ThreadInput {
                    admission: Some(Admission { project: "other", ..admitted() }),
                    ..thread("a", &rows)
                },
                ThreadInput {
                    admission: Some(Admission { turn: " ", ..admitted() }),
                    ..thread("a", &rows)
                },
                ThreadInput {
                    admission: Some(Admission { provider: "", ..admitted() }),
                    ..thread("a", &rows)
                },
            ] {
                assert!(matches!(
                    search(view(), "needle", &[input]),
                    Err(Unavailable::InvalidScope)
                ));
            }
            let duplicate = [
                thread("a", &rows),
                ThreadInput { id: "a", admission: None, messages: &[] },
            ];
            assert!(matches!(
                search(view(), "needle", &duplicate),
                Err(Unavailable::InvalidScope)
            ));
            let no_admission = [ThreadInput { admission: None, ..thread("a", &rows) }];
            assert_eq!(search(view(), "needle", &no_admission).unwrap().locators().len(), 0);
        }
    }
}
