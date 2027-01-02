//! Explicit, project-wide Git status from the desktop host. No command or path
//! is accepted by this read. A status row says nothing about authorship.
use super::*;

// Permission to read local status is independent of provider selection,
// project-edit permission and the access mode chosen in the composer.
fn ready<'a>(c: &'a Chat, w: &Workspace) -> Option<&'a Snapshot> {
    let s = c.snapshot.as_ref()?;
    (s.local
        && s.project_id == w.project_id
        && s.workspace_status_supported.is_some()
        && c.open
        && !c.pending
        && c.error.is_none()
        && (c.selected.is_none() || c.thread().is_some())
        && s.threads.iter().all(|t| {
            !t.stopping && matches!(t.status.as_str(), "completed" | "failed" | "interrupted")
        })
        && !w.missions.iter().any(|m| {
            m.execution.is_some() && !matches!(m.status.as_str(), "stopped" | "completed")
        }))
    .then_some(s)
}

fn scope(s: &Snapshot) -> Option<&str> {
    let stamp = s.workspace_status_scope.as_deref()?;
    let digest = stamp.strip_prefix("sha256:")?;
    (s.workspace_status_supported == Some(true)
        && digest.len() == 64
        && digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    .then_some(stamp)
}

pub(crate) fn button(c: &Chat, w: &Workspace) -> Html {
    html! {
        @if let Some(s) = ready(c,w) {
            @if scope(s).is_some() {
                button #chat-git type="button" data-action="chat.changes" aria-controls="git-result" { "Check Git changes" }
                div #git-result aria-live="polite" {}
            } @else if s.workspace_status_supported == Some(true) || c.selected.is_none() {
                details.git-help {
                    summary { "Local Git changes" }
                    @if s.workspace_status_supported == Some(false) {
                        p { "Choose Project → Open project folder… (Ctrl+O) to inspect a local checkout." }
                    } @else if s.workspace_status_scope.is_some() {
                        p { "Couldn’t verify local status access. Refresh the project." }
                    } @else {
                        p { "Choose Project → Allow local status… to check file names and Git status. This doesn’t grant editing access." }
                    }
                }
            }
        }
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn query(session: &Session) -> Option<Value> {
    let w = session.data.as_ref()?;
    if !session.desktop
        || !session.paired
        || session.start_stale
        || session.pending_revision.is_some()
    {
        return None;
    }
    let stamp = scope(ready(&session.chat, w)?)?;
    Some(
        json!({"projectId":w.project_id,"expectedRevision":w.revision,"expectedStatusScope":stamp}),
    )
}

#[cfg(any(test, target_arch = "wasm32"))]
fn state(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "unchanged" => "—",
        "added" => "Added",
        "modified" => "Modified",
        "deleted" => "Deleted",
        "untracked" => "Untracked",
        "conflict" => "Conflict",
        _ => return None,
    })
}

#[cfg(any(test, target_arch = "wasm32"))]
fn comparison(
    query: &Value,
    reply: &Value,
    omitted: u64,
    labels: &mut [Option<&'static str>],
) -> Option<Html> {
    let valid = |id: &Value| {
        id.as_str().is_some_and(|s| {
            s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
    };
    let fresh = &reply["checkId"];
    let previous = &query["previousCheck"];
    if (!fresh.is_null() && !valid(fresh)) || (!previous.is_null() && !valid(previous)) {
        return None;
    }
    let diff = &reply["comparison"];
    if diff.is_null() {
        return Some(html! {
            @if omitted > 0 || reply["comparisonOmitted"] == true {
                small { "Cannot compare: some entries were omitted." }
            } @else if !previous.is_null() {
                small { "Previous check no longer applies. Showing current status only." }
            } @else if valid(fresh) {
                small { "Check again here to compare file statuses." }
            }
        });
    }
    if omitted != 0
        || reply["comparisonOmitted"] == true
        || !valid(fresh)
        || !valid(previous)
        || previous == fresh
    {
        return None;
    }
    let added = diff["newlyListed"].as_array()?;
    let changed = diff["statusChanged"].as_array()?;
    let gone = diff["noLongerListed"].as_u64().filter(|n| *n <= 64)?;
    if added.len() + changed.len() > labels.len() || labels.len() - added.len() + gone as usize > 64
    {
        return None;
    }
    for (indices, label) in [(added, "New"), (changed, "Status changed")] {
        for index in indices {
            let slot = labels.get_mut(usize::try_from(index.as_u64()?).ok()?)?;
            if slot.replace(label).is_some() {
                return None;
            }
        }
    }
    Some(html! {
        small {
            "Since last check: " (added.len()) " newly listed · " (changed.len())
            " status changed · " (gone) " no longer listed. Contents not compared."
        }
    })
}

// Git calls stage 2 "ours" and stage 3 "theirs". Those roles can reverse
// during rebase; neither identifies the user, a branch name or an agent.
#[cfg(any(test, target_arch = "wasm32"))]
fn conflict(row: &Value) -> Option<(&'static str, &'static str)> {
    let Some(code) = row.get("conflict") else {
        return Some(("Conflict", "Type unavailable"));
    };
    Some(match code.as_str()? {
        "DD" => ("Conflict · DD", "Both deleted"),
        "AU" => ("Conflict · AU", "Added on side 2"),
        "UD" => ("Conflict · UD", "Deleted on side 3"),
        "UA" => ("Conflict · UA", "Added on side 3"),
        "DU" => ("Conflict · DU", "Deleted on side 2"),
        "AA" => ("Conflict · AA", "Both added"),
        "UU" => ("Conflict · UU", "Both modified"),
        _ => return None,
    })
}

#[cfg(any(test, target_arch = "wasm32"))]
fn repository(data: &Value, has_entries: bool) -> Html {
    let kind = data["headKind"].as_str().unwrap_or("");
    let head = match kind {
        "attached" => "Attached HEAD",
        "detached" => "Detached HEAD",
        "unborn" => "Unborn branch",
        _ => return Html::default(),
    };
    let Some(dirty) = data["dirty"].as_bool() else {
        return Html::default();
    };
    let branch = data["branch"].as_str().filter(|name| {
        kind != "detached"
            && !name.is_empty()
            && name.len() <= 240
            && name.trim() == *name
            && !name.chars().any(char::is_control)
            && approval::visible(name) == *name
    });
    html! {
        small.git-repository {
            (head)
            @if let Some(name) = branch {
                " · " bdi dir="ltr" { (name) }
            } @else if kind == "attached" {
                " · branch name hidden"
            }
            " · "
            @if dirty { "Changes present" }
            @else if has_entries { "Clean state not verified" }
            @else { "Git status clean · ignored files not counted" }
        }
    }
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn receipt(c: &Chat, query: &Value, reply: &Value, clock: &str) -> Option<Html> {
    if reply["projectId"] != query["projectId"]
        || reply["revision"] != query["expectedRevision"]
        || reply["workspaceStatusScope"] != query["expectedStatusScope"]
    {
        return None;
    }
    let data = &reply["changes"];
    let files = data["files"].as_array().filter(|v| v.len() <= 64)?;
    let omitted = data["omitted"].as_u64().filter(|n| *n <= 65_536)?;
    let mut rows = Vec::with_capacity(files.len());
    let mut names = std::collections::BTreeSet::new();
    let (mut staged, mut unstaged, mut untracked, mut conflicted) = (0, 0, 0, 0);
    for row in files {
        let path = row["path"].as_str()?;
        if path.len() > 240
            || path.contains(['\\', ':'])
            || path
                .split('/')
                .any(|s| matches!(s, "" | "." | "..") || s.trim() != s)
            || path.chars().any(char::is_control)
            || approval::visible(path) != path
            || !names.insert(path)
        {
            return None;
        }
        let (index, work) = (row["index"].as_str()?, row["worktree"].as_str()?);
        match (index, work) {
            ("conflict", "conflict") | ("unchanged" | "deleted", "untracked") => (),
            ("unchanged", "unchanged")
            | ("untracked" | "conflict", _)
            | (_, "untracked" | "conflict") => return None,
            _ => (),
        }
        let detail = if index == "conflict" {
            Some(conflict(row)?)
        } else if row.get("conflict").is_some() {
            return None;
        } else {
            None
        };
        let (index_label, work_label) = (state(index)?, state(work)?);
        // Count only validated displayed paths. Index and worktree changes
        // can overlap; unmerged paths are a separate category, not stages.
        if detail.is_some() {
            conflicted += 1;
        } else {
            staged += usize::from(index != "unchanged");
            unstaged += usize::from(work != "unchanged" && work != "untracked");
            untracked += usize::from(work == "untracked");
        }
        // Optional display annotation, never an additional row/status
        // requirement or a statement about worktree bytes or permissions.
        let staged_mode = if index == "modified" && detail.is_none() {
            match row["stagedModeOnly"].as_str() {
                Some("executableBitAdded") => {
                    Some("Staged mode only · executable bit added (vs HEAD)")
                }
                Some("executableBitRemoved") => {
                    Some("Staged mode only · executable bit removed (vs HEAD)")
                }
                _ => None,
            }
        } else {
            None
        };
        rows.push((path, index_label, work_label, detail, staged_mode));
    }
    let mut labels = vec![None; rows.len()];
    let comparison = comparison(query, reply, omitted, &mut labels)?;
    // Compare path labels only, never content, authorship or completeness.
    let reported = c.thread().and_then(Thread::reported_names);
    Some(html! {
        details.git-report open {
            summary {
                "Git snapshot · " (clock) " · "
                @if rows.is_empty() && omitted == 0 { "No changes listed" }
                @else { (rows.len()) " shown" }
                @if omitted > 0 { span.warning { " · " (omitted) " omitted" } }
            }
            small { "Whole project, including changes outside this chat." }
            (repository(&data["repository"], !rows.is_empty() || omitted != 0))
            (comparison)
            @if !rows.is_empty() {
                small.git-status-counts {
                    "Listed statuses: " (staged) " staged · " (unstaged) " unstaged tracked · "
                    (untracked) " untracked · " (conflicted) " conflicted. A path may count in more than one category."
                    @if omitted > 0 { " Counts exclude omitted entries." }
                }
                @if let Some(paths) = reported {
                    @let matched = paths.iter().filter(|p| names.contains(**p)).count();
                    small { "Paths in common with the last turn’s reported diff: " (matched) ". Contents not compared." }
                }
                @if rows.iter().any(|row| row.3.is_some()) {
                    small { "Conflict sides 2 and 3 refer to Git index stages, not authors. Their roles can reverse during rebase." }
                }
                div.git-files tabindex="0" role="region" aria-label="Local Git changes" {
                    table {
                        thead {
                            tr {
                                th scope="col" { "File" }
                                @if rows.iter().all(|row| row.3.is_some()) {
                                    th scope="col" colspan="2" { "Unmerged" }
                                } @else {
                                    th scope="col" { "Staged" }
                                    th scope="col" { "Unstaged" }
                                }
                            }
                        }
                        tbody {
                            @for ((path,index,work,detail,staged_mode),label) in rows.into_iter().zip(labels) {
                                tr {
                                    th scope="row" {
                                        bdi dir="ltr" { (path) }
                                        @if let Some(label) = label { small { (label) } }
                                    }
                                    @if let Some((code,meaning))=detail {
                                        td colspan="2" { strong { (code) } br; (meaning) }
                                    } @else {
                                        td {
                                            (index)
                                            @if let Some(mode) = staged_mode { br; small { (mode) } }
                                        }
                                        td { (work) }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desktop() -> Session {
        let mut s: Snapshot = serde_json::from_value(json!({
            "projectId":"p","workspaceWriteAvailable":false,"workspaceStatusSupported":true,
            "workspaceStatusScope":format!("sha256:{}", "a".repeat(64)),
            "providers":[],"threads":[{"id":"one","provider":"codex","title":"review",
                "turnId":"final","mode":"workspace-write","status":"completed","stopping":false,
                "messages":[{"role":"user","text":"fix"},
                    {"role":"tool","text":"Diff\ndiff --git a/beta.rs b/beta.rs\n--- a/beta.rs\n+++ b/beta.rs\n@@ -1 +1 @@\n-x\n+y\n"}]}]
        })).unwrap();
        s.local = true;
        Session {
            paired: true,
            desktop: true,
            data: Some(Workspace {
                project_id: "p".into(),
                revision: 123,
                ..Default::default()
            }),
            chat: Chat {
                open: true,
                selected: Some("one".into()),
                snapshot: Some(s),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn sample(q: &Value) -> Value {
        json!({"projectId": "p","revision":123,"workspaceStatusScope":q["expectedStatusScope"],
        "changes":{"omitted":3,"files":[
            {"path":"beta.rs","index":"modified","worktree":"deleted"},
            {"path":"open <img>.rs","index":"unchanged","worktree":"untracked"},
            {"path":"other.rs","index":"conflict","worktree":"conflict"}
        ]}})
    }

    #[test]
    fn optional_repository_summary_keeps_display_separate_from_file_status() {
        let s = desktop();
        let q = query(&s).unwrap();
        let mut data = sample(&q);
        let render = |data: &Value| {
            receipt(&s.chat, &q, data, "10:21:11")
                .unwrap()
                .into_string()
        };
        assert!(!render(&data).contains("git-repository"), "legacy response");
        data["changes"]["repository"] =
            json!({"headKind":"attached","branch":"topic/<b>-β","dirty":true});
        let html = render(&data);
        assert!(html.contains("topic/&lt;b&gt;-β") && !html.contains("<b>"));
        assert!(html.contains("Changes present") && html.contains("3 omitted"));
        assert!(!html.contains("href=") && !html.contains("data-action="));

        data["changes"]["files"] = json!([]);
        data["changes"]["repository"]["branch"] = json!("hidden\u{202e}");
        let html = render(&data);
        assert!(html.contains("branch name hidden") && !html.contains('\u{202e}'));
        assert!(
            html.contains("Changes present")
                && !html.contains("Git status clean · ignored files not counted")
        );

        data["changes"]["repository"] = json!({"headKind":"detached","branch":null,"dirty":false});
        assert!(render(&data).contains("Clean state not verified"));
        data["changes"]["omitted"] = json!(0);
        let html = render(&data);
        assert!(
            html.contains("Detached HEAD")
                && html.contains("Git status clean · ignored files not counted")
        );
        data["changes"]["repository"] = json!({"headKind":"unborn","branch":"main","dirty":false});
        assert!(render(&data).contains("Unborn branch"));
        data["changes"]["repository"] = json!({"headKind":"unknown","dirty":false});
        assert!(!render(&data).contains("git-repository"));
    }

    #[test]
    fn status_summary_counts_only_listed_paths_and_keeps_conflicts_separate() {
        let s = desktop();
        let q = query(&s).unwrap();
        let mut data = sample(&q);
        let render = |data: &Value| receipt(&s.chat, &q, data, "now").unwrap().into_string();
        let files = data["changes"]["files"].as_array_mut().unwrap();
        // A staged deletion can be replaced by a new untracked path.
        files.extend([
            json!({"path":"replacement.rs","index":"deleted","worktree":"untracked"}),
            json!({"path":"staged.rs","index":"added","worktree":"unchanged"}),
            json!({"path":"unstaged.rs","index":"unchanged","worktree":"modified"}),
        ]);
        let html = render(&data);
        assert!(html.contains(
            "Listed statuses: 3 staged · 2 unstaged tracked · 2 untracked · 1 conflicted."
        ));
        assert!(html.contains("A path may count in more than one category."));
        assert!(html.contains("Counts exclude omitted entries.") && html.contains("3 omitted"));
        data["changes"]["omitted"] = json!(0);
        assert!(!render(&data).contains("Counts exclude omitted entries."));

        let conflict = data["changes"]["files"][2].clone();
        data["changes"]["files"] = json!([conflict]);
        let html = render(&data);
        assert!(html.contains(
            "Listed statuses: 0 staged · 0 unstaged tracked · 0 untracked · 1 conflicted."
        ));
        assert!(html.contains("Unmerged"));
        data["changes"]["files"] = json!([]);
        let html = render(&data);
        assert!(html.contains("No changes listed") && !html.contains("git-status-counts"));
        data["changes"]["omitted"] = json!(3);
        let html = render(&data);
        assert!(html.contains("3 omitted") && !html.contains("git-status-counts"));
    }

    #[test]
    fn private_grant_scope_never_implies_a_command() {
        let s = desktop();
        let q = query(&s).unwrap();
        assert_eq!(
            q,
            json!({"projectId":"p","expectedRevision":123,"expectedStatusScope":format!("sha256:{}", "a".repeat(64))})
        );
        let button = button(&s.chat, s.data.as_ref().unwrap()).into_string();
        assert!(button.contains("Check Git changes") && !button.contains("sha256:"));
        let cases: &[fn(&mut Session)] = &[
            |s| s.paired = false,
            |s| s.desktop = false,
            |s| s.start_stale = true,
            |s| s.pending_revision = Some(123),
            |s| s.chat.pending = true,
            |s| s.chat.open = false,
            |s| s.chat.error = Some("unconfirmed".into()),
            |s| s.data.as_mut().unwrap().project_id = "next".into(),
            |s| s.chat.snapshot.as_mut().unwrap().workspace_status_supported = None,
            |s| s.chat.snapshot.as_mut().unwrap().workspace_status_supported = Some(false),
            |s| s.chat.snapshot.as_mut().unwrap().local = false,
            |s| s.chat.snapshot.as_mut().unwrap().workspace_status_scope = None,
            |s| s.chat.snapshot.as_mut().unwrap().workspace_status_scope = Some("untrusted".into()),
            |s| s.chat.snapshot.as_mut().unwrap().threads[0].status = "approval".into(),
            |s| s.chat.snapshot.as_mut().unwrap().threads[0].stopping = true,
        ];
        for update in cases {
            let mut s = desktop();
            update(&mut s);
            assert!(query(&s).is_none());
        }
    }

    #[test]
    fn checking_git_never_confers_edit_privilege_or_reuses_an_older_grant() {
        let mut s = desktop();
        let render = |s: &Session| button(&s.chat, s.data.as_ref().unwrap()).into_string();
        assert!(render(&s).contains("Check Git changes"));
        assert!(query(&s).is_some());
        assert!(s.chat.snapshot.as_ref().unwrap().providers.is_empty());
        assert!(!s.chat.edits_available());
        s.chat.choose_mode("workspace-write");
        assert!(s.chat.choice != Choice::Edit);
        assert!(query(&s).is_some());
        let mut old: Snapshot = serde_json::from_value(json!({"projectId":"p","threads":[],"providers":[],
            "workspaceWriteAvailable":true, "workspaceEditScope":format!("sha256:{}", "b".repeat(64))})).unwrap();
        old.local = true;
        s.chat.selected = None;
        s.chat.snapshot = Some(old);
        assert!(
            render(&s).is_empty() && query(&s).is_none(),
            "old edit grant isn't a status grant"
        );
        s.chat.snapshot.as_mut().unwrap().workspace_status_supported = Some(true);
        assert!(render(&s).contains("Allow local status") && !render(&s).contains("data-action"));
        assert!(query(&s).is_none());
        s.chat.snapshot.as_mut().unwrap().workspace_status_supported = Some(false);
        assert!(
            render(&s).contains("Open project folder")
                && !render(&s).contains("Allow local status")
        );
        s.chat.snapshot.as_mut().unwrap().local = false;
        assert!(render(&s).is_empty());
    }

    #[test]
    fn host_paths_are_data_with_no_attribution_or_lookup() {
        let mut s = desktop();
        let q = query(&s).unwrap();
        let mut data = sample(&q);
        let render = |s: &Session, data: &Value| {
            receipt(&s.chat, &q, data, "10:21:11")
                .unwrap()
                .into_string()
        };
        let html = render(&s, &data);
        assert!(
            html.contains("3 omitted") && html.contains("&lt;img&gt;") && !html.contains("<img")
        );
        assert!(
            !html.contains("sha256:") && !html.contains("href") && !html.contains("data-action")
        );
        assert!(
            html.contains("Modified")
                && html.contains("Deleted")
                && html.contains("Untracked")
                && html.contains("Conflict")
        );
        assert!(html.contains("reported diff: 1") && html.contains("Contents not compared"));
        s.chat.snapshot.as_mut().unwrap().threads[0]
            .messages
            .push(Message {
                role: "user".into(),
                text: "next".to_string().into(),
            });
        assert!(!render(&s, &data).contains("reported diff"));
        data["changes"]["files"][1]["index"] = json!("deleted");
        assert!(
            render(&s, &data).contains("Untracked"),
            "staged deletion with untracked replacement"
        );
        data["changes"]["files"] = json!([]);
        assert!(!render(&s, &data).contains("No changes"));
        data["changes"]["omitted"] = json!(0);
        assert!(render(&s, &data).contains("No changes listed"));
    }

    #[test]
    fn conflict_sides_are_not_staged_changes_or_assumed_authors() {
        let s = desktop();
        let q = query(&s).unwrap();
        let render = |v: &Value| receipt(&s.chat, &q, v, "now").map(Html::into_string);
        let mut v = sample(&q);
        let mixed = render(&v).unwrap();
        assert!(
            mixed.contains("Type unavailable")
                && mixed.contains("Unstaged")
                && !mixed.contains("Unmerged")
        );
        let mut conflicts = v.clone();
        conflicts["changes"]["files"] = json!([v["changes"]["files"][2]]);
        let unmerged = render(&conflicts).unwrap();
        assert!(
            unmerged.contains("Unmerged")
                && !unmerged.contains("Staged")
                && !unmerged.contains("Unstaged")
        );
        for (code, label) in [
            ("DD", "Both deleted"),
            ("AU", "Added on side 2"),
            ("UD", "Deleted on side 3"),
            ("UA", "Added on side 3"),
            ("DU", "Deleted on side 2"),
            ("AA", "Both added"),
            ("UU", "Both modified"),
        ] {
            v["changes"]["files"][2]["conflict"] = json!(code);
            let html = render(&v).unwrap();
            assert!(
                html.contains(&format!("Conflict · {code}"))
                    && html.contains(label)
                    && html.contains("rebase")
            );
            assert!(!html.contains("your changes") && !html.contains("data-action"));
        }
        for bad in [
            json!("ZZ"),
            json!("U"),
            json!("AA <img>"),
            json!(true),
            Value::Null,
        ] {
            v["changes"]["files"][2]["conflict"] = bad;
            assert!(render(&v).is_none());
        }
        let mut regular = sample(&q);
        regular["changes"]["files"][0]["conflict"] = json!("UU");
        assert!(render(&regular).is_none());
        regular["changes"]["files"].as_array_mut().unwrap().clear();
        assert!(!render(&regular).unwrap().contains("Conflict"));
    }

    #[test]
    fn reject_ambiguous_or_mismatched_status_instead_of_partial_rows() {
        let s = desktop();
        let q = query(&s).unwrap();
        let invalid = |v: &Value| assert!(receipt(&s.chat, &q, v, "now").is_none());
        for key in ["projectId", "revision", "workspaceStatusScope"] {
            let mut data = sample(&q);
            data[key] = json!("other");
            invalid(&data);
        }
        let mut data = sample(&q);
        for path in [
            "../beta.rs",
            "beta.rs",
            "/etc/test",
            "C:\\temp",
            "a/./b",
            "a//b",
            "a\nb",
            "a\u{202e}b",
            &"β".repeat(121),
        ] {
            data["changes"]["files"][1]["path"] = json!(path);
            invalid(&data);
        }
        for (a, b) in [
            ("unchanged", "unchanged"),
            ("untracked", "modified"),
            ("added", "untracked"),
            ("conflict", "added"),
            ("bogus", "modified"),
        ] {
            let mut data = sample(&q);
            data["changes"]["files"][0]["index"] = json!(a);
            data["changes"]["files"][0]["worktree"] = json!(b);
            invalid(&data);
        }
        let mut data = sample(&q);
        data["changes"]["omitted"] = json!(65537);
        invalid(&data);
    }
    #[test]
    fn compare_explicit_observations_without_attributing_edits_or_claiming_clean() {
        let s = desktop();
        let mut q = query(&s).unwrap();
        q["previousCheck"] = json!("a".repeat(64));
        let mut data = sample(&q);
        data["checkId"] = json!("b".repeat(64));
        let render = |d: &Value| receipt(&s.chat, &q, d, "now").map(Html::into_string);
        let withheld = render(&data).unwrap();
        assert!(withheld.contains("Cannot compare") && !withheld.contains("Since last"));
        data["comparison"] = json!({"newlyListed":[1],"statusChanged":[2],"noLongerListed":1});
        assert!(render(&data).is_none(), "partial comparison");
        data["changes"]["omitted"] = json!(0);
        let html = render(&data).unwrap();
        assert!(html.contains("Since last check: 1 newly listed · 1 status changed · 1 no longer listed. Contents not compared."));
        assert!(html.contains("open &lt;img&gt;.rs</bdi><small>New</small>"));
        assert!(html.contains("other.rs</bdi><small>Status changed</small>"));
        assert!(
            !html.contains(&"b".repeat(64)),
            "no opaque labels in visible receipt"
        );
        for value in [
            json!([1]),
            json!([2, 2]),
            json!([3]),
            json!([null]),
            json!([-1]),
            json!([4294967296_u64]),
        ] {
            data["comparison"]["statusChanged"] = value;
            assert!(render(&data).is_none());
        }
        data["comparison"] = Value::Null;
        assert!(render(&data)
            .unwrap()
            .contains("Previous check no longer applies"));
        data["checkId"] = json!("unverified");
        assert!(render(&data).is_none());
    }

    #[test]
    fn optional_staged_mode_only_labels_ignore_invalid_tokens_and_mismatched_rows() {
        let s = desktop();
        let q = query(&s).unwrap();
        let mut data = sample(&q);
        let render = |d: &Value| receipt(&s.chat, &q, d, "now").unwrap().into_string();
        let baseline = render(&data);
        assert!(!baseline.contains("Staged mode only"));
        for (token, direction) in [
            ("executableBitAdded", "added"),
            ("executableBitRemoved", "removed"),
        ] {
            data["changes"]["files"][0]["stagedModeOnly"] = json!(token);
            let html = render(&data);
            let expected = format!("Staged mode only · executable bit {direction} (vs HEAD)");
            assert_eq!(html.matches(&expected).count(), 1);
            // The staged cell keeps its legacy status and adds the direction.
            assert!(html.contains(&format!("<td>Modified<br><small>{expected}</small></td>")));
            assert!(html.contains("<td>Deleted</td>"));
            assert!(html.contains("Listed statuses: 1 staged · 1 unstaged tracked · 1 untracked · 1 conflicted."));
        }
        for bad in [
            json!(null), json!(false), json!(1), json!({}), json!([]),
            json!("ExecutableBitAdded"), json!("executableBitRemoved "),
            json!("executableBitAddeԁ"), json!("<img>"),
        ] {
            data["changes"]["files"][0]["stagedModeOnly"] = bad;
            assert_eq!(render(&data), baseline);
        }
        data["changes"]["files"][0].as_object_mut().unwrap().remove("stagedModeOnly");
        // A known token on a non-modified index or conflict is ignored.
        for i in [1, 2] {
            data["changes"]["files"][i]["stagedModeOnly"] = json!("executableBitAdded");
            assert_eq!(render(&data), baseline);
            data["changes"]["files"][i].as_object_mut().unwrap().remove("stagedModeOnly");
        }
        for index in ["added", "deleted", "unchanged"] {
            data["changes"]["files"][0]["index"] = json!(index);
            let legacy = render(&data);
            data["changes"]["files"][0]["stagedModeOnly"] = json!("executableBitRemoved");
            assert_eq!(render(&data), legacy);
            data["changes"]["files"][0].as_object_mut().unwrap().remove("stagedModeOnly");
        }
    }
}
