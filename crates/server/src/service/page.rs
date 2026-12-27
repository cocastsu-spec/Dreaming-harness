//! Revision-anchored Mission readback. The detached private Desktop route
//! uses the existing trusted adapter and paired owner guard; no browser
//! route or UI capability consumes it yet. A cursor only positions a read.
use super::*;
use std::collections::BTreeSet;

const MAX_MISSION_PAGE: usize = 64;

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MissionPageCursor {
    pub(crate) project_id: String,
    pub(crate) revision: u64,
    pub(crate) before_mission_id: String,
}

#[derive(Clone, Debug)]
pub(crate) struct MissionPageQuery {
    pub(crate) project_id: String,
    pub(crate) limit: usize,
    // The private route always supplies an exact observed revision, even
    // for page one. Internal historical diagnostics may establish a revision.
    pub(crate) expected_revision: Option<u64>,
    pub(crate) cursor: Option<MissionPageCursor>,
}

#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MissionPage {
    pub(crate) workspace: Workspace,
    pub(crate) total_missions: usize,
    pub(crate) next: Option<MissionPageCursor>,
}

fn valid_anchor(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= 4096 && !id.contains('\0')
}

// The legacy owner's criterion association budget is all-or-none across
// the entire Workspace, not per visible Mission/page. Recheck the same
// borrowed history rows in the exact legacy newest-first/task order.
// A successful complete preflight needs a fresh budget for actual row
// projection. On overflow pass the latch so even an earlier/later slice
// omits all new associations. No omitted row is cloned or serialized.
fn global_criterion_budget(missions: &[Mission]) -> ReviewCriterionBudget {
    let mut budget = ReviewCriterionBudget::default();
    'all: for mission in missions.iter().rev() {
        for task in mission.tasks().values() {
            for line in task.review_history() {
                if let Some(pairs) = line.criterion_receipts() {
                    budget.reserve(pairs.iter().map(|p| (p.criterion_id, p.receipt_digest)));
                    if budget.exceeded() {
                        break 'all;
                    }
                }
            }
        }
        for line in mission.integration_history() {
            if let Some(pairs) = line.criterion_receipts() {
                budget.reserve(pairs.iter().map(|p| (p.criterion_id, p.receipt_digest)));
                if budget.exceeded() {
                    break 'all;
                }
            }
        }
    }
    if budget.exceeded() {
        budget
    } else {
        ReviewCriterionBudget::default()
    }
}

impl Service {
    /// The existing Service is already bound to one local-owner Store.
    /// First page establishes a fresh revision. Continuation is exclusive,
    /// exact and rejected on any revision change. The revision only pins
    /// membership/order; live runtime eligibility, claim and supervisor
    /// fields are evaluated by the original projection on every page.
    pub(crate) fn mission_page(&self, query: MissionPageQuery) -> Result<MissionPage, Error> {
        if query.project_id != self.id {
            return Err(Error::Rejected("wrong project"));
        }
        if !(1..=MAX_MISSION_PAGE).contains(&query.limit) {
            return Err(Error::Invalid);
        }
        if let Some(cursor) = &query.cursor {
            if cursor.project_id != self.id {
                return Err(Error::Rejected("wrong project"));
            }
            if !valid_anchor(&cursor.before_mission_id) {
                return Err(Error::Invalid);
            }
        }

        // Never cache typed state, truncate the Project, or skip Store
        // deserialization. execution_row and all other authority witnesses
        // still observe the complete snapshot, not just the visible slice.
        let snapshot = self.store.read::<Project>()?;
        if query.expected_revision.is_some_and(|r| r != snapshot.revision)
            || query.cursor.as_ref().is_some_and(|c| c.revision != snapshot.revision)
        {
            return Err(Error::Conflict);
        }
        let missions = &snapshot.state.missions;
        let total_missions = missions.len();
        let mut identities = BTreeSet::new();
        let mut anchor = None;
        for (i, mission) in missions.iter().enumerate() {
            if !valid_anchor(mission.id()) || !identities.insert(mission.id()) {
                // No cursor can skip over an ambiguous persisted identity.
                return Err(Error::Conflict);
            }
            if query.cursor.as_ref().is_some_and(|c| c.before_mission_id == mission.id()) {
                anchor = Some(i);
            }
        }
        drop(identities);
        let end = if query.cursor.is_some() {
            anchor.ok_or(Error::Conflict)?
        } else {
            total_missions
        };
        let start = end.saturating_sub(query.limit);
        let next = (start > 0).then(|| MissionPageCursor {
            project_id: self.id.clone(),
            revision: snapshot.revision,
            before_mission_id: missions[start].id().to_owned(),
        });
        let budget = global_criterion_budget(missions);
        let workspace = self.project_view_range(snapshot, start..end, budget)?;
        Ok(MissionPage { workspace, total_missions, next })
    }
}


#[cfg(feature = "desktop")]
mod route {
    use super::*;
    use crate::{problem, respond, unique, Host};
    use axum::{body::Bytes, extract::State, http::{header, HeaderMap, StatusCode}, response::Response};

    pub(crate) const ROUTE: &str = "/api/v1/mission-page";

    // Derived struct deserialization also accepts positional sequences in
    // JSON. Require a map at both object boundaries without first decoding
    // to Value (which would erase duplicate keys before validation).
    struct ExactObject<T>(T);

    impl<'de, T: Deserialize<'de>> Deserialize<'de> for ExactObject<T> {
        fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
            struct ObjectVisitor<T>(std::marker::PhantomData<T>);
            impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for ObjectVisitor<T> {
                type Value = ExactObject<T>;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a JSON object")
                }
                fn visit_map<M: serde::de::MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                    T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(ExactObject)
                }
            }
            de.deserialize_map(ObjectVisitor(std::marker::PhantomData))
        }
    }

    // Wire revisions are canonical decimal strings, never JavaScript
    // floating-point numbers. The request carries no actor, action or grant.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct WireRequest {
        project_id: String,
        expected_revision: String,
        limit: usize,
        cursor: Option<ExactObject<WireCursor>>,
    }

    #[derive(Deserialize, Serialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct WireCursor {
        project_id: String,
        revision: String,
        before_mission_id: String,
    }

    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct WireReply {
        project_id: String,
        revision: String,
        total_missions: usize,
        rows: Vec<MissionRow>,
        next: Option<WireCursor>,
    }

    fn revision(raw: &str) -> Option<u64> {
        if raw.len() > 20 {
            return None;
        }
        let value = raw.parse::<u64>().ok()?;
        (value.to_string() == raw).then_some(value)
    }

    impl WireRequest {
        fn query(self) -> Option<MissionPageQuery> {
            if !valid_anchor(&self.project_id) || !(1..=MAX_MISSION_PAGE).contains(&self.limit) {
                return None;
            }
            let expected_revision = revision(&self.expected_revision)?;
            let cursor = match self.cursor {
                Some(ExactObject(c)) => {
                    if !valid_anchor(&c.project_id) || !valid_anchor(&c.before_mission_id) {
                        return None;
                    }
                    Some(MissionPageCursor {
                        project_id: c.project_id,
                        revision: revision(&c.revision)?,
                        before_mission_id: c.before_mission_id,
                    })
                }
                None => None,
            };
            Some(MissionPageQuery {
                project_id: self.project_id, limit: self.limit,
                expected_revision: Some(expected_revision), cursor,
            })
        }
    }

    impl From<MissionPage> for WireReply {
        fn from(page: MissionPage) -> Self {
            let Workspace { project_id, revision, missions, .. } = page.workspace;
            Self {
                project_id, revision: revision.to_string(), total_missions: page.total_missions,
                rows: missions,
                next: page.next.map(|c| WireCursor {
                    project_id: c.project_id,
                    revision: c.revision.to_string(),
                    before_mission_id: c.before_mission_id,
                }),
            }
        }
    }

    pub(crate) async fn read(State(host): State<Host>, headers: HeaderMap, body: Bytes) -> Response {
        // Only Embedded's private router registers this route. Recheck its
        // origin and exact MIME, then use the ordinary authenticated owner
        // read lock. Unlike workspace run(), this never attaches a scheduler.
        if host.origin != crate::embedded::ORIGIN {
            return problem(StatusCode::FORBIDDEN);
        }
        if unique(&headers, header::CONTENT_TYPE) != Some("application/json") {
            return problem(StatusCode::UNSUPPORTED_MEDIA_TYPE);
        }
        let Some(query) = serde_json::from_slice::<ExactObject<WireRequest>>(&body)
            .ok()
            .and_then(|ExactObject(input)| input.query())
        else {
            return problem(StatusCode::BAD_REQUEST);
        };
        let pairing = host.pairing.clone();
        let reply = respond(host, move |service| service.mission_page(query).map(WireReply::from)).await;
        // Embedded holds its native credential lease over this response.
        // Do not return owner rows if a long read crosses the session TTL.
        if !pairing.lock().is_ok_and(|p| p.authorized(&headers)) {
            return problem(StatusCode::UNAUTHORIZED);
        }
        reply
    }
}

#[cfg(feature = "desktop")]
pub(crate) use route::{read, ROUTE};

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_slp::{Artifact, Criterion, Evidence, ManifestPin, TaskSpec, Verdict};
    use std::{fs, path::PathBuf, time::Instant};

    fn isolated() {
        for key in [
            "DREAMING_CODEX_BIN", "DREAMING_CLAUDE_BIN", "DREAMING_COCKPIT_GRANT",
            "DREAMING_PEER_BIN", "DREAMING_TERMINAL_BIN",
        ] {
            assert!(std::env::var_os(key).is_none(), "controlled local fixture only");
        }
    }

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, Service) {
        isolated();
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let data = dir.path().join("data");
        fs::create_dir(&project).unwrap();
        let service = Service::open(&data, &project).unwrap();
        (dir, project, data, service)
    }

    fn query(service: &Service, limit: usize, cursor: Option<MissionPageCursor>) -> MissionPageQuery {
        MissionPageQuery { project_id: service.id.clone(), limit, expected_revision: None, cursor }
    }

    fn start(service: &mut Service, i: usize, revision: u64) -> Workspace {
        let cmd = Command {
            request_id: format!("page-start-{i:04}"),
            action: "start".into(),
            project_id: service.id.clone(),
            mission_id: None,
            generation: None,
            expected_revision: Some(revision),
            payload: json!({"objective":format!("Planning page {i}"),"profileId":"local-planning","profileVersion":1}),
        };
        service.command(cmd).unwrap()
    }

    // Compare complete rows *and* every existing Workspace header field,
    // not just lengths or selected IDs. Stable local snapshots only.
    fn flatten_parity(service: &Service, limit: usize) {
        let mut header = service.view().unwrap();
        let expected = std::mem::take(&mut header.missions);
        let mut offset = 0;
        let mut cursor = None;
        loop {
            let mut page = service.mission_page(query(service, limit, cursor)).unwrap();
            assert_eq!(page.total_missions, expected.len());
            let rows = std::mem::take(&mut page.workspace.missions);
            let end = offset + rows.len();
            assert!(rows.len() <= limit);
            assert_eq!(rows, expected[offset..end]);
            assert_eq!(serde_json::to_vec(&rows).unwrap(), serde_json::to_vec(&expected[offset..end]).unwrap());
            assert_eq!(page.workspace, header);
            assert_eq!(serde_json::to_vec(&page.workspace).unwrap(), serde_json::to_vec(&header).unwrap());
            offset = end;
            cursor = page.next;
            if let Some(ref next) = cursor {
                assert!(offset > 0 && offset < expected.len());
                assert_eq!(next.project_id, header.project_id);
                assert_eq!(next.revision, header.revision);
                assert_eq!(next.before_mission_id, expected[offset-1].id);
            } else {
                assert_eq!(offset, expected.len());
                break;
            }
        }
    }

    #[test]
    fn page_cursor_exclusive_exact_and_stale_after_committed_change() {
        let (_dir, project, data, mut host) = fixture();
        flatten_parity(&host, 64);
        let mut revision = host.view().unwrap().revision;
        for i in 0..70 {
            revision = start(&mut host, i, revision).revision;
        }
        flatten_parity(&host, 64);
        let first = host.mission_page(query(&host, 12, None)).unwrap();
        let cursor = first.next.unwrap();
        assert_eq!(first.workspace.missions.len(), 12);
        assert_eq!(cursor.revision, revision);
        assert_eq!(cursor.before_mission_id, first.workspace.missions[11].id);

        let mut wrong_project = query(&host, 64, None);
        wrong_project.project_id = "foreign".into();
        assert!(matches!(host.mission_page(wrong_project), Err(Error::Rejected("wrong project"))));
        let mut foreign = cursor.clone();
        foreign.project_id = "foreign".into();
        assert!(matches!(host.mission_page(query(&host, 64, Some(foreign))), Err(Error::Rejected("wrong project"))));
        for limit in [0, 65, usize::MAX] {
            assert!(matches!(host.mission_page(query(&host, limit, None)), Err(Error::Invalid)));
        }
        let mut missing = cursor.clone();
        missing.before_mission_id = "missing-mission".into();
        assert!(matches!(host.mission_page(query(&host, 64, Some(missing))), Err(Error::Conflict)));
        for value in ["", " ", "bad\0anchor"] {
            let mut invalid = cursor.clone();
            invalid.before_mission_id = value.into();
            assert!(matches!(host.mission_page(query(&host, 64, Some(invalid))), Err(Error::Invalid)));
        }
        let view = host.view().unwrap();
        let mut terminal = cursor.clone();
        terminal.before_mission_id = view.missions.last().unwrap().id.clone();
        let end = host.mission_page(query(&host, 64, Some(terminal))).unwrap();
        assert!(end.workspace.missions.is_empty() && end.next.is_none());
        assert_eq!(host.view().unwrap(), view);

        assert_eq!(start(&mut host, 70, revision).revision, revision+1);
        assert!(matches!(host.mission_page(query(&host, 64, Some(cursor.clone()))), Err(Error::Conflict)));
        drop(host);
        let host = Service::open(&data, &project).unwrap();
        assert!(matches!(host.mission_page(query(&host, 64, Some(cursor))), Err(Error::Conflict)));
        flatten_parity(&host, 64);
    }

    #[test]
    fn page_rejects_ambiguous_persisted_identity_without_retiring_or_writing() {
        let (_dir, _project, _data, mut host) = fixture();
        host.store.mutate(OWNER, "synthetic-ambiguous", &"duplicate fixture",
            |s: &mut Snapshot<Project>, _tx| {
                for _ in 0..2 {
                    s.state.missions.push(Mission::new("same-id".into(), "Goal".into(), "lead".into(), 1).unwrap());
                }
                Ok(())
            }).unwrap();
        let before = serde_json::to_vec(&host.store.read::<Project>().unwrap().state).unwrap();
        assert!(matches!(host.mission_page(query(&host, 1, None)), Err(Error::Conflict)));
        assert_eq!(serde_json::to_vec(&host.store.read::<Project>().unwrap().state).unwrap(), before);
    }

    // Synthetic domain history, same public domain transitions as existing
    // owner review tests. No provider, reviewer runtime, or acceptance grant.
    fn reviewed(id: &str, criterion: String) -> Mission {
        let mut m = Mission::new(id.into(), "Goal".into(), "lead".into(), 2).unwrap();
        let pin = ManifestPin { profile_id:"private-pin".into(), profile_version:1,
            manifest_digest:sha256(b"pin") };
        let task = "scope%3A一".to_string();
        let checks = vec![Criterion { id:criterion.clone(), oracle:"private-oracle".into(), expected:"ok".into() }];
        let artifact = Artifact { commit:"a".repeat(40), digest:sha256(b"tree") };
        let apply = |m: &mut Mission, actor, action| { m.apply(actor, m.revision(), action).unwrap(); };
        apply(&mut m,"lead",Action::Start {manifest:pin.clone()});
        apply(&mut m,"lead",Action::Plan {
            tasks:vec![TaskSpec {id:task.clone(), objective:"Work".into(), dependencies:vec![], criteria:checks.clone()}],
            integration:checks
        });
        apply(&mut m,"lead",Action::Assign {task:task.clone(), engineer:"eng".into(),
            worktree:"wt".into(), manifest:pin.clone()});
        let attempt_id=m.task(&task).unwrap().attempt_id.clone();
        apply(&mut m,"eng",Action::Submit {task:task.clone(), attempt_id:attempt_id.clone(), artifact:artifact.clone()});
        apply(&mut m,"lead",Action::RequestReview {task:task.clone(), reviewer:"reviewer/β".into(),
            checkout:"private-checkout".into(), manifest:pin, artifact:artifact.clone()});
        apply(&mut m,"reviewer/β",Action::Review {task, attempt_id, artifact:artifact.clone(),
            verdict:Verdict::Pass {evidence:vec![Evidence {criterion, artifact, receipt:sha256(b"receipt")}] }});
        m
    }

    #[test]
    fn page_preserves_workspace_wide_criterion_overflow_outside_slice() {
        let (_dir, project, data, mut host) = fixture();
        for i in 0..4 {
            let criterion = format!("{}{}", "界".repeat(1365), i);
            assert_eq!(criterion.len(), 4096);
            let mission = reviewed(&format!("review-page-{i}"), criterion);
            host.store.mutate(OWNER, &format!("review-page-{i}"), &"review fixture",
                |s: &mut Snapshot<Project>, tx| {
                    tx.begin(mission.id())?;
                    s.state.missions.push(mission);
                    Ok(())
                }).unwrap();
            let full = host.view().unwrap();
            assert_eq!(full.missions.len(), i+1);
            assert!(full.missions.iter().all(|m| m.tasks[0].reviews[0].criterion_receipts.is_some() == (i < 3)));
            flatten_parity(&host, 1);
            let page = host.mission_page(query(&host, 1, None)).unwrap();
            assert_eq!(page.workspace.missions, full.missions[..1]);
            assert_eq!(page.workspace.missions[0].tasks[0].reviews[0].criterion_receipts.is_none(), i == 3);
        }
        drop(host);
        let host = Service::open(&data, &project).unwrap();
        flatten_parity(&host, 1);
        // The selected page contains fewer than the new association cap.
        // The other Missions' evidence must still suppress every page.
        assert!(host.mission_page(query(&host,1,None)).unwrap().workspace.missions[0]
            .tasks[0].reviews[0].criterion_receipts.is_none());
    }


    // Exact persisted byte and revision witnesses. A readback must not
    // retire a claim, repair a malformed scope or create a command receipt.
    fn persisted(host: &Service) -> (u64, Vec<u8>, Vec<u8>) {
        let snapshot = host.store.read::<Project>().unwrap();
        (snapshot.revision, serde_json::to_vec(&snapshot.state).unwrap(),
         fs::read(host.data.join("dreaming.sqlite3")).unwrap())
    }

    fn restored_rounds(id: &str, count: usize) -> Mission {
        let mut raw = serde_json::to_value(reviewed(id, "rounds".into())).unwrap();
        let reviews = &mut raw["tasks"]["scope%3A一"]["reviews"];
        let first = reviews[0].clone();
        *reviews = json!(vec![first; count]);
        serde_json::from_value(raw).unwrap()
    }

    fn seeded_pair(host: &mut Service, oldest: Mission, newest: Mission) {
        host.store.mutate(OWNER, "integrity-fixture-pair", &"synthetic restored rows",
            |s: &mut Snapshot<Project>, tx| {
                tx.begin(oldest.id())?;
                tx.begin(newest.id())?;
                s.state.missions.extend([oldest, newest]);
                Ok(())
            }).unwrap();
    }

    fn terminal_cursor(host: &Service, id: &str, revision: u64) -> MissionPageCursor {
        MissionPageCursor { project_id: host.id.clone(), revision, before_mission_id: id.into() }
    }

    #[test]
    fn omitted_review_round_overflow_fails_like_full_view_and_255_is_unchanged() {
        for count in [255, 256] {
            let (_dir, _project, _data, mut host) = fixture();
            let older = restored_rounds("oldest", count);
            assert_eq!(older.tasks().values().next().unwrap().review_rounds(), count);
            let newer = Mission::new("newest".into(), "New".into(), "lead".into(), 1).unwrap();
            seeded_pair(&mut host, older, newer);
            let before = persisted(&host);
            if count == 255 {
                let full = host.view().unwrap();
                assert_eq!(full.missions[1].tasks[0].review_rounds, Some(255));
                assert_eq!(full.missions[1].tasks[0].reviews.len(), 255);
                flatten_parity(&host,1);
                let terminal = terminal_cursor(&host, "oldest", before.0);
                assert!(host.mission_page(query(&host,1,Some(terminal))).unwrap().workspace.missions.is_empty());
            } else {
                assert!(matches!(host.view(),Err(Error::Invalid)));
                for cursor in [None,Some(terminal_cursor(&host,"newest",before.0)),Some(terminal_cursor(&host,"oldest",before.0))] {
                    assert!(matches!(host.mission_page(query(&host,1,cursor)),Err(Error::Invalid)));
                }
            }
            assert_eq!(persisted(&host),before);
        }
    }

    fn install_attachment(host: &mut Service, target: &str, variant: &str) {
        let project = host.id.clone();
        host.store.mutate(OWNER,"integrity-attachment-fixture",&variant,
            |s: &mut Snapshot<Project>, _tx| {
                let m = s.state.missions.iter().find(|m| m.id()==target).unwrap();
                let thread = format!("mission:{}",sha256(m.id().as_bytes()));
                let attach = Command {
                    request_id:"attach".into(), action:"supervisor.attach".into(),
                    project_id:project.clone(), mission_id:Some(m.id().into()),
                    generation:Some(0),expected_revision:Some(m.revision()),
                    payload:json!({"threadId":thread,"profileId":dreaming_slp::LOCAL_SUPERVISOR}),
                };
                s.state.advisor.execute(OWNER,&project,&s.state.profiles,Some(m),&attach)?;
                let mut raw = serde_json::to_value(&s.state.advisor)?;
                let chat = &mut raw["registry"]["chats"][0];
                assert!(chat["enabled"].as_bool().unwrap());
                match variant {
                    "stale" => chat["profile"]["profileVersion"]=json!(999),
                    "foreign-grant" => chat["grants"]=json!([{
                        "target":{"threadId":"foreign-thread","agentId":"slp.local","missionId":"foreign-mission"},
                        "observe":true,"send":false
                    }]),
                    "duplicate-grant" => {
                        let grant=json!({
                            "target":{"threadId":thread,"agentId":"slp.local","missionId":m.id()},
                            "observe":true,"send":false
                        });
                        chat["grants"]=json!([grant.clone(),grant]);
                    },
                    "foreign-key" => chat["key"]["projectId"]=json!("other-project"),
                    "disabled-stale" => {
                        chat["profile"]["profileVersion"]=json!(999);
                        chat["enabled"]=json!(false);
                        chat["grants"]=json!([]);
                    },
                    _ => panic!("unexpected restored fixture")
                }
                s.state.advisor=serde_json::from_value(raw)?;
                Ok(())
            }).unwrap();
    }

    #[test]
    fn omitted_supervisor_rejects_same_stale_or_unauthorized_scope_as_full_view() {
        for variant in ["stale","foreign-grant","duplicate-grant","foreign-key","disabled-stale"] {
            let (_dir, _project, _data, mut host)=fixture();
            let oldest=Mission::new("oldest".into(),"Old".into(),"lead".into(),1).unwrap();
            let newest=Mission::new("newest".into(),"New".into(),"lead".into(),1).unwrap();
            seeded_pair(&mut host,oldest,newest);
            install_attachment(&mut host,"oldest",variant);
            let before=persisted(&host);
            if matches!(variant,"foreign-key"|"disabled-stale") {
                let full=host.view().unwrap();
                assert_eq!(full.missions[1].supervisor.as_ref().unwrap()["attached"],variant=="disabled-stale");
                flatten_parity(&host,1);
            } else {
                let expect= "Supervisor action unavailable for this chat or profile";
                assert!(matches!(host.view(),Err(Error::Rejected(e)) if e==expect),"{variant}");
                for cursor in [None,Some(terminal_cursor(&host,"newest",before.0)),Some(terminal_cursor(&host,"oldest",before.0))] {
                    assert!(matches!(host.mission_page(query(&host,1,cursor)),Err(Error::Rejected(e)) if e==expect),"{variant}");
                }
            }
            assert_eq!(persisted(&host),before);
        }
    }

    #[test]
    fn omitted_and_selected_error_order_matches_legacy_newest_first() {
        // A newer task count failure precedes an older invalid attachment;
        // reverse their positions to prove the opposite result as well.
        for newest_invalid_rounds in [true,false] {
            let (_dir,_project,_data,mut host)=fixture();
            let other=Mission::new("good-rounds".into(),"Goal".into(),"lead".into(),1).unwrap();
            let rounds=restored_rounds("bad-rounds",256);
            if newest_invalid_rounds {seeded_pair(&mut host,other,rounds);}
            else {seeded_pair(&mut host,rounds,other);}
            install_attachment(&mut host,"good-rounds","stale");
            let before=persisted(&host);
            let expected=if newest_invalid_rounds {"invalid data root, authority or schema"} else {"rejected operation: Supervisor action unavailable for this chat or profile"};
            assert_eq!(host.view().unwrap_err().to_string(),expected);
            let newest=if newest_invalid_rounds {"bad-rounds"} else {"good-rounds"};
            for cursor in [None,Some(terminal_cursor(&host,newest,before.0))] {
                assert_eq!(host.mission_page(query(&host,1,cursor)).unwrap_err().to_string(),expected);
            }
            assert_eq!(persisted(&host),before);
        }
    }

    #[test]
    fn native_claim_change_without_workspace_revision_is_read_fresh_and_never_retired() {
        let (_dir,project,_data,mut host)=fixture();
        let mut native=Mission::new("native-old".into(),"Goal".into(),"lead%3A1".into(),2).unwrap();
        let mut profiles=ProfileService::default();
        for role in ["lead","engineer","reviewer"] {
            let mut grants=vec![json!({"capability":"read","resource":"tracked:sample.txt"})];
            if role=="engineer" {grants.push(json!({"capability":"write","resource":"tracked:sample.txt"}));}
            profiles.apply("profile.create",json!({"id":role,"name":role,"profileVersion":0,
                "profile":{"role":role,"runtime":"codex","provider_instance":"codex","model":"fixture",
                "reasoning":null,"mode":"ask","system_prompt":"fixture","skills":[],"grants":grants,
                "worktree":"mission","environment":"project","supervisor_default":false}})).unwrap();
        }
        let plan=crate::orchestration::start(&mut native,&profiles,"lead",1,&project,&host.data).unwrap();
        let newest=Mission::new("newest".into(),"New".into(),"lead".into(),1).unwrap();
        host.store.mutate(OWNER,"integrity-native-fixture",&"controlled native claim",
            |s: &mut Snapshot<Project>,tx| {
                tx.begin(native.id())?;
                tx.begin(newest.id())?;
                let exec=worker::Execution::begin(tx,&native,plan)?;
                s.state.executions.insert(native.id().into(),exec);
                s.state.profiles=profiles;
                s.state.missions.extend([native,newest]);
                Ok(())
            }).unwrap();
        let full=host.view().unwrap();
        assert_eq!(full.missions[1].execution.as_ref().unwrap().phase,"lead.plan");
        let first=host.mission_page(query(&host,1,None)).unwrap();
        let cursor=first.next.unwrap();
        assert_eq!(cursor.revision,full.revision);
        assert_eq!(host.mission_page(query(&host,1,Some(cursor.clone()))).unwrap().workspace.missions,full.missions[1..]);
        let (id, stream)=host.store.next_queued("native.slp.step.v1").unwrap().unwrap();
        assert_eq!(stream,"native-old");
        // Actual durable controlled claim; closure launches no child or provider.
        host.store.dispatch(&id,|claim| assert_eq!(claim.id,id)).unwrap();
        let before=persisted(&host);
        assert_eq!(before.0,cursor.revision);
        let refreshed=host.view().unwrap();
        assert_eq!(refreshed.revision,full.revision);
        assert_eq!(refreshed.missions[1].execution.as_ref().unwrap().phase,"recovery");
        let next=host.mission_page(query(&host,1,Some(cursor))).unwrap();
        assert_eq!(next.workspace.missions,refreshed.missions[1..]);
        let new_first=host.mission_page(query(&host,1,None)).unwrap();
        assert_eq!(new_first.workspace.missions,refreshed.missions[..1]);
        assert_eq!(host.store.outstanding("native-old").unwrap(),[id]);
        assert_eq!(persisted(&host),before);
    }


    #[cfg(unix)]
    #[test]
    fn page_preserves_configured_invalid_off_and_legacy_saved_budget_exactly() {
        use dreaming_providers::{Provider,process::{LocalImage,NativeRuntime}};
        use std::os::unix::fs::PermissionsExt;

        isolated();
        let root=tempfile::tempdir().unwrap();
        let root_path=root.path().canonicalize().unwrap();
        let project=root_path.join("project");
        let data=root_path.join("data");
        fs::create_dir(&project).unwrap();
        // The same controlled runtime policy as the existing Budget owner
        // fixture. A real owner Start pins policy but no scheduler/child is
        // attached. Any unexpected launch would leave this sentinel.
        let inert=root_path.join("never-launch");
        fs::write(&inert,b"#!/bin/sh\nprintf launched > \"$0.was-run\"\nexit 41\n").unwrap();
        fs::set_permissions(&inert,fs::Permissions::from_mode(0o700)).unwrap();
        let runtime=NativeRuntime::from_env()
            .with_image(Provider::Codex,LocalImage::inspect(&inert))
            .with_image(Provider::Claude,None);
        assert!(runtime.available(Provider::Codex));
        let mut host=Service::open_with_runtime(&data,&project,runtime.clone()).unwrap();
        for role in ["lead","engineer","reviewer"] {
            let mut grants=vec![json!({"capability":"read","resource":"tracked:sample.txt"})];
            if role=="engineer" {grants.push(json!({"capability":"write","resource":"tracked:sample.txt"}));}
            let before=host.view().unwrap();
            host.command(Command {
                action:"profile.create".into(),request_id:format!("page-budget-profile-{role}"),
                project_id:before.project_id,expected_revision:Some(before.revision),
                mission_id:None,generation:None,
                payload:json!({"id":role,"name":role,"profileVersion":0,"profile":{
                    "role":role,"runtime":"codex","provider_instance":"codex","model":"fixture",
                    "reasoning":null,"mode":"supervised","system_prompt":"fixture","skills":[],
                    "grants":grants,"worktree":"mission","environment":"project","supervisor_default":false}}),
            }).unwrap();
        }
        let a_limits=json!({"version":1,"maxElapsedMs":60001,"maxTurns":12,"maxDepth":3,
            "parallelMissions":true,"cost":{"maxUnits":u64::MAX,"lead":2,"engineer":5,"reviewer":4}});
        let b_limits=json!({"version":1,"maxElapsedMs":120003,"maxTurns":8,"maxDepth":1,
            "parallelMissions":false});
        let native_start=|host:&mut Service,id:&str,limits:Option<Value>| {
            let before=host.view().unwrap();
            let mut payload=json!({"objective":"Same local objective","profileId":"lead","profileVersion":1});
            if let Some(limits)=limits {payload["budget"]=limits;}
            let after=host.command(Command {action:"start".into(),request_id:id.into(),
                project_id:before.project_id,expected_revision:Some(before.revision),
                mission_id:None,generation:None,payload}).unwrap();
            assert_eq!(after.missions.len(),before.missions.len()+1);
            after.missions[0].id.clone()
        };
        let a=native_start(&mut host,"page-budget-a",Some(a_limits.clone()));
        let b=native_start(&mut host,"page-budget-b",Some(b_limits.clone()));
        let invalid=native_start(&mut host,"page-budget-invalid",Some(b_limits.clone()));
        let off=native_start(&mut host,"page-budget-off",None);
        let revision=host.view().unwrap().revision;
        let legacy=start(&mut host,0,revision).missions[0].id.clone();

        // Synthetic restored invalid policy, not a new admitted action.
        // The actual typed execution and its durable queue identity remain
        // intact. Use the owner Store transaction rather than raw SQLite.
        host.store.mutate(OWNER,"page-restored-invalid-budget",&"controlled legacy corruption",
            |s:&mut Snapshot<Project>,_tx| {
                let execution=s.state.executions.get_mut(&invalid).ok_or(Error::Invalid)?;
                let mut raw=serde_json::to_value(&*execution)?;
                assert_eq!(raw["budget"]["limits"]["maxTurns"],8);
                raw["budget"]["limits"]["maxTurns"]=json!(0);
                *execution=serde_json::from_value(raw)?;
                Ok(())
            }).unwrap();

        let verify=|host:&Service| {
            let before=persisted(host);
            let queued=host.store.next_queued("native.slp.step.v1").unwrap();
            assert!(queued.is_some());
            let full=host.view().unwrap();
            let projection=|id:&str| {
                let row=full.missions.iter().find(|row| row.id==id).unwrap();
                serde_json::to_value(row.execution.as_ref().unwrap()).unwrap()["missionBudgetReadback"].clone()
            };
            assert_eq!(projection(&a),json!({"state":"configured","limits":a_limits}));
            assert_eq!(projection(&b),json!({"state":"configured","limits":b_limits}));
            assert_eq!(projection(&invalid),json!({"state":"unavailable"}));
            assert_eq!(projection(&off),json!({"state":"noOptionalBudget"}));
            assert!(full.missions.iter().find(|row|row.id==legacy).unwrap().execution.is_none());
            assert_eq!(full.missions.len(),5);

            // Every one of the configured/invalid/off rows is omitted by
            // other pages. Full typed and serialized row/header parity is
            // checked through the real Service read path for all positions.
            flatten_parity(host,1);
            flatten_parity(host,2);
            flatten_parity(host,64);
            let page=host.mission_page(MissionPageQuery {
                project_id:full.project_id.clone(),limit:2,
                expected_revision:Some(full.revision),cursor:None,
            }).unwrap();
            assert_eq!(page.workspace.missions,full.missions[..2]);
            assert_eq!(host.store.next_queued("native.slp.step.v1").unwrap(),queued);
            for id in [&a,&b,&invalid,&off] {
                assert!(host.store.outstanding(id).unwrap().is_empty());
            }
            assert_eq!(persisted(host),before);
            assert!(!root_path.join("never-launch.was-run").exists());
            full
        };
        let before_reopen=verify(&host);
        drop(host);
        let host=Service::open_with_runtime(&data,&project,runtime).unwrap();
        assert_eq!(verify(&host),before_reopen);
        assert!(!root_path.join("never-launch.was-run").exists());
    }

    fn rss_kib() -> Option<u64> {
        #[cfg(target_os = "linux")]
        {
            let text = fs::read_to_string("/proc/self/status").ok()?;
            return text.lines().find(|line| line.starts_with("VmRSS:"))?
                .split_whitespace().nth(1)?.parse().ok();
        }
        #[cfg(not(target_os = "linux"))]
        { None }
    }

    fn p95(values: &mut Vec<u128>) -> u128 {
        values.sort_unstable();
        let idx=(values.len()*95).div_ceil(100)-1;
        values[idx]
    }

    #[test]
    #[ignore = "explicit synthetic prepared-snapshot readback diagnostic, not a 10k durable command benchmark"]
    fn prepared_snapshot_page_readback_scale_diagnostic() {
        for n in [100usize, 1000, 10_000] {
            let (_dir, project, data, mut host) = fixture();
            // Bulk synthetic seed in one real owner transaction, not n
            // real command admissions/receipts. All Mission state and
            // planning pending rows are real domain/Store representations.
            let seed_started = Instant::now();
            host.store.mutate(OWNER,&format!("prepared-page-{n}"),&"synthetic bulk readback fixture",
                |s: &mut Snapshot<Project>, tx| {
                    let pin=s.state.profiles.pin("local-planning",1).unwrap();
                    for i in 0..n {
                        let id=sha256(format!("prepared-mission-{i:05}").as_bytes());
                        let prefix=format!("Synthetic local planning objective {i:05}: ");
                        let objective=format!("{prefix}{}", "x".repeat(128-prefix.len()));
                        let mut mission=Mission::new(id.clone(),objective,format!("lead:{id}"),1).unwrap();
                        tx.begin(mission.id())?;
                        let intents=mission.apply_as(Principal::Operator,0,Action::Start {manifest:pin.clone()}).unwrap();
                        assert_eq!(intents.len(),1);
                        let item=&intents[0];
                        tx.enqueue(mission.id(),item.generation,&item.id,dreaming_store::PLANNING_PENDING,&item.payload)?;
                        s.state.missions.push(mission);
                    }
                    Ok(())
                }).unwrap();
            let seed_ms=seed_started.elapsed().as_millis();
            drop(host);
            let host=Service::open(&data,&project).unwrap();
            let warm_full=host.view().unwrap();
            assert_eq!(warm_full.missions.len(),n);
            let expected_top=warm_full.missions[..64].to_vec();
            let rev=warm_full.revision;
            assert_eq!(rev,1,"prepared fixture is one committed transaction");
            drop(warm_full);
            let warmed=host.mission_page(query(&host,64,None)).unwrap();
            assert_eq!(warmed.workspace.missions,expected_top);
            drop(warmed);
            let warm_rss=rss_kib();
            let (mut full_ns,mut page_ns,mut full_read,mut page_read)=(vec![],vec![],vec![],vec![]);
            let (mut full_bytes,mut page_bytes)=(0,0);
            let (mut full_rss,mut page_rss)=(None,None);
            for sample in 0..20 {
                // Alternating warm samples; serialize each actual response.
                for paged in if sample%2==0 {[false,true]} else {[true,false]} {
                    let started=Instant::now();
                    if paged {
                        let page=host.mission_page(query(&host,64,None)).unwrap();
                        page_read.push(started.elapsed().as_nanos());
                        let bytes=serde_json::to_vec(&page).unwrap();
                        page_ns.push(started.elapsed().as_nanos());
                        assert_eq!(page.workspace.missions,expected_top);
                        assert_eq!(page.total_missions,n);
                        assert_eq!(page.workspace.revision,rev);
                        if page_bytes!=0 {assert_eq!(page_bytes,bytes.len());}
                        page_bytes=bytes.len();
                        page_rss=std::cmp::max(page_rss,rss_kib());
                        drop(bytes);
                        drop(page);
                    } else {
                        let full=host.view().unwrap();
                        full_read.push(started.elapsed().as_nanos());
                        let bytes=serde_json::to_vec(&full).unwrap();
                        full_ns.push(started.elapsed().as_nanos());
                        assert_eq!(full.missions.len(),n);
                        assert_eq!(full.missions[..64],expected_top);
                        assert_eq!(full.revision,rev);
                        if full_bytes!=0 {assert_eq!(full_bytes,bytes.len());}
                        full_bytes=bytes.len();
                        full_rss=std::cmp::max(full_rss,rss_kib());
                        drop(bytes);
                        drop(full);
                    }
                }
            }

            for sample in 0..20 {
                println!("PAGE_PREPARED_SAMPLE records={n} sample={sample} first={} full_read_ns={} page_read_ns={} full_serialized_ns={} page_serialized_ns={}",
                    if sample%2==0 {"full"} else {"page"},
                    full_read[sample],page_read[sample],full_ns[sample],page_ns[sample]);
            }
            // Traverse every persisted identity using actual readback, with
            // complete legacy projected row/header parity. This is outside
            // timed/RSS single-page samples and may decode full state many
            // times. No claim of a consistent live multi-page snapshot.
            let parity_started=Instant::now();
            flatten_parity(&host,64);
            let flatten_ms=parity_started.elapsed().as_millis();
            assert_eq!(host.store.read::<Project>().unwrap().revision,rev);
            assert!(host.store.next_queued(dreaming_store::PLANNING_PENDING).unwrap().is_none());
            println!("PAGE_PREPARED_BASELINE records={n} prepared_transactions=1 seed_ms={seed_ms} samples=20 limit=64 full_count={n} page_count=64 full_read_p95_ns={} page_read_p95_ns={} full_serialized_p95_ns={} page_serialized_p95_ns={} full_bytes={full_bytes} page_bytes={page_bytes} warm_test_rss_kib={warm_rss:?} full_sample_peak_rss_kib={full_rss:?} page_sample_peak_rss_kib={page_rss:?} flatten_ms={flatten_ms}",
                p95(&mut full_read),p95(&mut page_read),p95(&mut full_ns),p95(&mut page_ns));
        }
    }
}
