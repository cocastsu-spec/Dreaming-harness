//! Protocol fixtures, not live Cockpit captures or evidence of provider access.
use dreaming_cockpit::*;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::num::NonZeroU64;

const SLOT: CredentialSlot = CredentialSlot(NonZeroU64::MIN);
const ID: &str = "demo%3AΩ-v1";

#[derive(Default)]
struct Replay(VecDeque<(Resource, u16, Value)>);

impl Replay {
    fn read(&mut self, resource: Resource, status: u16, body: Value) {
        self.0.push_back((resource, status, body));
    }

    fn catalog(&mut self, id: &str) {
        self.read(Resource::Connection, 200, connection(id));
        self.read(Resource::Models, 200, models(id));
    }

    fn pass(&mut self, id: &str, now: u64) {
        self.catalog(id);
        self.read(Resource::Quota, 200, quota(now));
        self.read(Resource::WeeklyUsage, 200, usage(now));
    }

    fn router(self) -> Router<Self> {
        Router::new("instance-a".into(), SLOT, 60, self).unwrap()
    }
}

impl Transport for Replay {
    fn get(
        &mut self,
        credential: CredentialSlot,
        resource: Resource,
    ) -> Result<(u16, Vec<u8>), Error> {
        assert!(credential == SLOT);
        let (expected, status, value) = self.0.pop_front().expect("unexpected read");
        assert_eq!(resource.path(), expected.path());
        Ok((status, serde_json::to_vec(&value).unwrap()))
    }
}

fn connection(id: &str) -> Value {
    json!({"product":"cockpit-tools", "protocolVersion":1, "keyLabel":"private-fixture", "serviceId":"service-a",
           "status":"active", "models":[id], "capabilities":{"usage":true}})
}

fn models(id: &str) -> Value {
    json!({"object":"list", "data":[{
        "object":"model","id":id,"display_name":"Example model", "owned_by":"configured-upstream",
        "capabilities":["completion","thinking"], "model_info":{
            "supported_reasoning_efforts":["high","ultra"], "context_length":150000
        }
    }]})
}

fn quota(now: u64) -> Value {
    json!({"version":1,"scope":"api_key_account_pool","accountCount":3,
        "missingAccountCount":1, "stale":false, "updatedAt":now,
        "weeklyRemainingPercent":150,"weeklyCapacityPercent":200,
        "fiveHourRemainingPercent":45,"fiveHourCapacityPercent":100})
}

fn usage(now: u64) -> Value {
    json!({"product":"cockpit-tools","protocolVersion":1, "range":"week",
        "updatedAt":now*1000,"usage":{"totalTokens":175,"estimatedCostUsd":0.05}})
}

fn codex() -> RuntimeModel<'static> {
    RuntimeModel {
        instance_id: "instance-a",
        execution: Execution::NativeCodex,
        model_id: ID,
        reasoning_efforts: &["high"],
    }
}

#[test]
fn refresh_add_remove_and_pin_without_fallback() {
    let mut transport = Replay::default();
    transport.pass(ID, 1_000);
    transport.pass("new-id", 1_060);
    let mut router = transport.router();
    assert_eq!(router.pin(999, ID, None, &codex()), Err(Error::Stale));
    let first = router.refresh(1_000);
    assert_eq!(first.refresh_at, Some(1_060));
    let model = &first.catalog.data.as_ref().unwrap()[0];
    assert_eq!(model.id, ID);
    assert_eq!(model.context_length, Some(150_000));
    assert_eq!(model.display_name.as_deref(), Some("Example model"));
    assert_eq!(first, router.refresh(1_059));
    let pin = router.pin(1_059, ID, Some("high"), &codex()).unwrap();
    assert_eq!(router.pin(1_060, ID, None, &codex()), Err(Error::Stale));
    assert!(router.snapshot(1_060).catalog.stale);
    assert_eq!(router.refresh(1_060).catalog.data.unwrap()[0].id, "new-id");
    assert_eq!(
        router.pin(1_060, ID, None, &codex()),
        Err(Error::ModelUnavailable)
    );
    assert_eq!(pin.effective, ID);
    assert_eq!(pin.requested, ID);
    assert_eq!(pin.reasoning.as_deref(), Some("high"));
}

#[test]
fn presence_is_not_a_native_grant() {
    let mut transport = Replay::default();
    transport.pass(ID, 100);
    let mut router = transport.router();
    router.refresh(100);
    let other = RuntimeModel {
        instance_id: "instance-b",
        ..codex()
    };
    let unsupported = RuntimeModel {
        model_id: "different",
        ..codex()
    };
    for cap in [other, unsupported] {
        assert_eq!(
            router.pin(100, ID, None, &cap),
            Err(Error::RuntimeUnavailable)
        );
    }
    assert_eq!(
        router.pin(100, ID, Some("ultra"), &codex()),
        Err(Error::UnsupportedReasoning)
    );
    let mislabeled = RuntimeModel {
        reasoning_efforts: &["new-effort"],
        ..codex()
    };
    assert_eq!(
        router.pin(100, ID, Some("new-effort"), &mislabeled),
        Err(Error::UnsupportedReasoning)
    );
}

#[test]
fn quota_is_window_scoped_and_tokens_are_not_money_or_subscription_remaining() {
    let mut transport = Replay::default();
    transport.pass(ID, 1_000);
    let snapshot = transport.router().refresh(1_000);
    let wire = serde_json::to_string(&snapshot).unwrap();
    assert!(!wire.contains("private-fixture"));
    assert!(!wire.contains("keyLabel"));
    let pool = snapshot.quota.data.unwrap();
    assert_eq!(pool.scope, "api_key_account_pool");
    assert_eq!(pool.weekly.remaining_percent, Some(150));
    assert_eq!(pool.weekly.remaining_basis_points, Some(7500));
    assert_eq!(pool.five_hour.remaining_basis_points, Some(4500));
    assert_eq!(pool.missing_account_count, Some(1));
    assert!(!snapshot.quota.stale);
    let usage = snapshot.usage.data.unwrap();
    assert_eq!(usage.total_tokens, Some(175));
    assert_eq!(usage.estimated_cost_usd, Some(0.05));
    assert_eq!(usage.input_tokens, None);
    assert_eq!(usage.updated_at_ms, Some(1_000_000));
}

#[test]
fn zero_missing_and_invalid_capacity_never_fabricate_percentages() {
    for (remaining, capacity, ratio) in [
        (Some(0), Some(0), None),
        (None, Some(100), None),
        (Some(150), None, None),
        (Some(180), Some(100), None),
        (Some(0), Some(100), Some(0)),
    ] {
        let mut q = quota(1_000);
        q["weeklyRemainingPercent"] = json!(remaining);
        q["weeklyCapacityPercent"] = json!(capacity);
        let mut transport = Replay::default();
        transport.catalog(ID);
        transport.read(Resource::Quota, 200, q);
        transport.read(Resource::WeeklyUsage, 404, Value::Null);
        let snapshot = transport.router().refresh(1_000);
        assert_eq!(
            snapshot.quota.data.unwrap().weekly.remaining_basis_points,
            ratio
        );
        assert_eq!(snapshot.usage.error, Some(Error::Unsupported));
        assert!(snapshot.usage.data.is_none());
    }
}

#[test]
fn upstream_stale_time_or_local_expiry_is_not_fresh() {
    for (at, stale) in [(1_000, true), (99, false), (1_001, false), (0, false)] {
        let mut q = quota(at);
        q["stale"] = json!(stale);
        let mut transport = Replay::default();
        transport.catalog(ID);
        transport.read(Resource::Quota, 200, q);
        transport.read(Resource::WeeklyUsage, 403, Value::Null);
        let snapshot = transport.router().refresh(1_000);
        assert!(snapshot.quota.stale);
        assert_eq!(snapshot.usage.error, Some(Error::Forbidden));
        assert!(!snapshot.catalog.stale);
    }
}

#[test]
fn stale_cache_and_timed_recovery_after_offline() {
    let mut transport = Replay::default();
    transport.pass(ID, 100);
    transport.read(
        Resource::Connection,
        503,
        json!({"detail":"private-fixture"}),
    );
    transport.pass("after-restart", 175);
    let mut router = transport.router();
    router.refresh(100);
    let outage = router.refresh(160);
    assert_eq!(outage.catalog.observed_at, Some(100));
    assert!(outage.catalog.stale);
    assert_eq!(outage.refresh_at, Some(175));
    assert_eq!(router.pin(160, ID, None, &codex()), Err(Error::Offline));
    assert_eq!(outage, router.refresh(174));
    assert_eq!(
        router.refresh(175).catalog.data.unwrap()[0].id,
        "after-restart"
    );
}

#[test]
fn auth_loss_clears_old_cache_and_stops_optional_probes() {
    let mut transport = Replay::default();
    transport.pass(ID, 100);
    transport.catalog(ID);
    transport.read(Resource::Quota, 401, Value::Null);
    let mut router = transport.router();
    router.refresh(100);
    let expired = router.refresh(160);
    assert_eq!(expired.catalog.error, Some(Error::Unauthorized));
    assert!(
        expired.catalog.data.is_none()
            && expired.quota.data.is_none()
            && expired.usage.data.is_none()
    );
    assert_eq!(
        router.pin(160, ID, None, &codex()),
        Err(Error::Unauthorized)
    );
}

#[test]
fn independent_optional_routes_do_not_imply_unlimited_usage() {
    let mut transport = Replay::default();
    let mut conn = connection(ID);
    conn["capabilities"]["usage"] = json!(false);
    transport.read(Resource::Connection, 200, conn);
    transport.read(Resource::Models, 200, models(ID));
    transport.read(Resource::Quota, 404, Value::Null);
    let snapshot = transport.router().refresh(100);
    assert_eq!(snapshot.quota.error, Some(Error::Unsupported));
    assert_eq!(snapshot.usage.error, Some(Error::Unsupported));
    assert!(snapshot.quota.data.is_none() && snapshot.usage.data.is_none());
    assert!(snapshot.catalog.data.is_some());
}

#[test]
fn incompatible_protocol_exhausted_key_and_disabled_router_are_distinct() {
    for (status, version, expected) in [
        ("active", 2, Error::Incompatible),
        ("disabled", 1, Error::Disabled),
        ("token_limit_reached", 1, Error::QuotaExhausted),
        ("budget_limit_reached", 1, Error::QuotaExhausted),
        ("unknown", 1, Error::Incompatible),
    ] {
        let mut transport = Replay::default();
        let mut conn = connection(ID);
        conn["protocolVersion"] = json!(version);
        conn["status"] = json!(status);
        transport.read(Resource::Connection, 200, conn);
        let snapshot = transport.router().refresh(100);
        assert_eq!(snapshot.catalog.error, Some(expected));
    }
}

#[test]
fn permission_changes_cannot_leave_previous_capabilities_launchable() {
    let mut transport = Replay::default();
    transport.pass(ID, 100);
    transport.read(Resource::Connection, 200, connection("new"));
    transport.read(Resource::Models, 503, Value::Null);
    let mut router = transport.router();
    router.refresh(100);
    let view = router.refresh(160);
    assert!(view.catalog.data.unwrap().is_empty());
    assert_eq!(router.pin(160, ID, None, &codex()), Err(Error::Offline));
}

#[test]
fn reject_malformed_catalog_and_mismatched_scope() {
    let mut transport = Replay::default();
    transport.read(Resource::Connection, 200, connection(ID));
    transport.read(Resource::Models, 200, json!({"data":[{"id":ID},{"id":ID}]}));
    transport.catalog(ID);
    transport.read(
        Resource::Quota,
        200,
        json!({"scope":"other","version":1,"stale":false}),
    );
    transport.read(
        Resource::WeeklyUsage,
        200,
        json!({"protocolVersion":1,"range":"week","usage":{}}),
    );
    let mut router = transport.router();
    assert_eq!(router.refresh(100).catalog.error, Some(Error::Incompatible));
    let view = router.refresh(115);
    assert_eq!(view.quota.error, Some(Error::Incompatible));
    assert_eq!(view.usage.error, Some(Error::Incompatible));
}

#[test]
fn service_replacement_requires_new_grant_even_when_model_ids_match() {
    let mut transport = Replay::default();
    transport.pass(ID, 100);
    let mut replacement = connection(ID);
    replacement["serviceId"] = json!("service-b");
    transport.read(Resource::Connection, 200, replacement);
    let mut router = transport.router();
    router.refresh(100);
    let view = router.refresh(160);
    assert_eq!(view.catalog.error, Some(Error::ServiceChanged));
    assert!(view.catalog.data.is_none() && view.quota.data.is_none() && view.usage.data.is_none());
    assert_eq!(
        router.pin(160, ID, None, &codex()),
        Err(Error::ServiceChanged)
    );
}

#[test]
fn revoked_usage_not_retained_on_subsequent_model_read_error() {
    let mut transport = Replay::default();
    transport.pass(ID, 100);
    let mut reduced = connection(ID);
    reduced["capabilities"]["usage"] = json!(false);
    transport.read(Resource::Connection, 200, reduced);
    transport.read(Resource::Models, 503, Value::Null);
    let mut router = transport.router();
    assert!(router.refresh(100).usage.data.is_some());
    let view = router.refresh(160);
    assert!(view.usage.data.is_none());
    assert_eq!(view.catalog.error, Some(Error::Offline));
}

fn read_grant() -> ReadGrant<'static> {
    ReadGrant {
        owner_id: "owner-private",
        project_id: "project-private",
        instance_id: "instance-a",
        slot: SLOT,
        expires_at: 1000,
    }
}

fn active(pin: &Pin) -> ActiveModel<'_> {
    ActiveModel {
        owner_id: "owner-private",
        project_id: "project-private",
        slot: SLOT,
        pin,
    }
}

fn read_view(r: &Router<Replay>, at: u64, pin: Option<&Pin>) -> Value {
    let view = RouterView::for_actor(
        "owner-private",
        "project-private",
        &read_grant(),
        r,
        pin.map(active),
        at,
    )
    .unwrap();
    let wire = serde_json::to_string(&view).unwrap();
    assert!(!wire.contains("private") && !wire.contains("slot") && !wire.contains("service-a"));
    serde_json::from_str(&wire).unwrap()
}

#[test]
fn unconfigured_and_unobserved_are_not_live_or_zero_usage() {
    assert_eq!(
        serde_json::to_value(RouterView::unconfigured()).unwrap(),
        json!({
            "schemaVersion":1, "source":"cockpit-tools", "status":"unconfigured", "pin":null
        })
    );
    let pending = read_view(&Replay::default().router(), 0, None);
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["instanceId"], "instance-a");
    for key in ["catalog", "quota", "usage"] {
        assert!(pending[key]["data"].is_null() && pending[key]["observedAt"].is_null());
    }
}

#[test]
fn workspace_requires_current_owner_project_router_and_slot_even_for_active_pins() {
    let mut transport = Replay::default();
    transport.pass(ID, 100);
    let mut r = transport.router();
    r.refresh(100);
    let pin = r.pin(100, ID, None, &codex()).unwrap();
    let other_slot = CredentialSlot(NonZeroU64::new(2).unwrap());
    for grant in [
        ReadGrant {
            owner_id: "other",
            ..read_grant()
        },
        ReadGrant {
            project_id: "other",
            ..read_grant()
        },
        ReadGrant {
            instance_id: "other",
            ..read_grant()
        },
        ReadGrant {
            slot: other_slot,
            ..read_grant()
        },
        ReadGrant {
            expires_at: 100,
            ..read_grant()
        },
    ] {
        assert!(matches!(
            RouterView::for_actor(
                "owner-private",
                "project-private",
                &grant,
                &r,
                Some(active(&pin)),
                100
            ),
            Err(Error::Forbidden)
        ));
    }
    let foreign = Pin {
        instance_id: "other".into(),
        ..pin.clone()
    };
    for run in [
        ActiveModel {
            owner_id: "other",
            ..active(&pin)
        },
        ActiveModel {
            project_id: "other",
            ..active(&pin)
        },
        ActiveModel {
            slot: other_slot,
            ..active(&pin)
        },
        active(&foreign),
    ] {
        assert!(matches!(
            RouterView::for_actor(
                "owner-private",
                "project-private",
                &read_grant(),
                &r,
                Some(run),
                100
            ),
            Err(Error::Forbidden)
        ));
    }
}

#[test]
fn workspace_preserves_the_run_not_the_latest_model_and_suppresses_denied_data() {
    let mut transport = Replay::default();
    transport.pass(ID, 100);
    transport.catalog("new");
    transport.read(Resource::Quota, 404, Value::Null);
    transport.read(Resource::WeeklyUsage, 200, usage(160));
    transport.read(Resource::Connection, 503, Value::Null);
    transport.read(Resource::Connection, 401, Value::Null);
    let mut router = transport.router();
    router.refresh(100);
    let pin = router.pin(100, ID, Some("high"), &codex()).unwrap();
    let view = read_view(&router, 100, Some(&pin));
    assert_eq!(view["status"], "available");
    assert_eq!(
        view["quota"]["data"]["weekly"]["remainingBasisPoints"],
        7500
    );
    assert_eq!(view["usage"]["data"]["updatedAtMs"], 100_000);
    assert_eq!(read_view(&router, 160, Some(&pin))["status"], "stale");
    router.refresh(160);
    let partial = read_view(&router, 160, Some(&pin));
    assert_eq!(partial["status"], "partial");
    assert_eq!(partial["catalog"]["data"][0]["id"], "new");
    assert_eq!(partial["pin"]["requested"], ID);
    assert_eq!(partial["pin"]["effective"], ID);
    assert_eq!(partial["pin"]["execution"], "native_codex");
    router.refresh(220);
    let offline = read_view(&router, 220, Some(&pin));
    assert_eq!(offline["status"], "offline");
    assert_eq!(offline["pin"]["effective"], ID);
    assert_eq!(offline["catalog"]["stale"], true);
    router.refresh(235);
    let expired = read_view(&router, 235, Some(&pin));
    assert_eq!(expired["status"], "authorization_required");
    assert!(expired["pin"].is_null() && expired["catalog"]["data"].is_null());
    assert!(expired["quota"]["data"].is_null() && expired["usage"]["data"].is_null());
}

#[test]
fn denied_pin_stays_hidden_through_offline_until_reauthorized() {
    let mut transport = Replay::default();
    transport.pass(ID, 100);
    transport.read(Resource::Connection, 401, Value::Null);
    transport.read(Resource::Connection, 503, Value::Null);
    transport.pass("new", 190);
    let mut router = transport.router();
    router.refresh(100);
    let pin = router.pin(100, ID, None, &codex()).unwrap();
    for (at, status) in [(160, "authorization_required"), (175, "offline")] {
        router.refresh(at);
        let view = read_view(&router, at, Some(&pin));
        assert_eq!(view["status"], status);
        assert!(
            view["catalog"]["data"].is_null() && view["pin"].is_null(),
            "{status}"
        );
    }
    router.refresh(190);
    let restored = read_view(&router, 190, Some(&pin));
    assert_eq!(restored["pin"]["effective"], ID);
    assert_eq!(restored["catalog"]["data"][0]["id"], "new");
}

fn live_grant() -> ReadGrant<'static> {
    ReadGrant {
        expires_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 120,
        ..read_grant()
    }
}

#[test]
fn feed_is_owner_only_and_does_not_create_a_native_capability() {
    assert!(matches!(
        RouterFeed::bind(&read_grant(), 60, Replay::default()),
        Err(Error::Unauthorized)
    ));
    let now = live_grant().expires_at - 120;
    let mut replay = Replay::default();
    replay.pass(ID, now);
    let grant = live_grant();
    let (mut writer, reader) = RouterFeed::bind(&grant, 60, replay).unwrap();
    assert!(matches!(
        reader.view("other", grant.project_id),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        reader.view(grant.owner_id, "other"),
        Err(Error::Forbidden)
    ));
    let view =
        || serde_json::to_value(reader.view(grant.owner_id, grant.project_id).unwrap()).unwrap();
    assert_eq!(view()["status"], "pending");
    let next = writer.refresh(None).unwrap();
    assert_eq!(view()["status"], "available");
    assert!(view()["pin"].is_null());
    let pin = writer.pin(ID, Some("high"), &codex()).unwrap();
    assert_eq!(writer.refresh(Some(active(&pin))).unwrap(), next);
    let data = view();
    assert_eq!(data["pin"]["requested"], ID);
    assert_eq!(data["pin"]["effective"], ID);
    assert_eq!(
        data["quota"]["data"]["weekly"]["remainingBasisPoints"],
        7500
    );
    assert_eq!(data["usage"]["data"]["totalTokens"], 175);
    assert!(!data.to_string().contains("private"));
    let foreign = ActiveModel {
        owner_id: "other",
        ..active(&pin)
    };
    assert_eq!(writer.refresh(Some(foreign)), Err(Error::Forbidden));
    assert!(matches!(
        reader.view(grant.owner_id, grant.project_id),
        Err(Error::Unauthorized)
    ));
    assert_eq!(writer.pin(ID, None, &codex()), Err(Error::Unauthorized));
}

#[test]
fn revoking_a_reader_during_a_refresh_fences_the_next_request_and_publication() {
    use std::{sync::mpsc, thread, time::Duration};
    struct Pause(mpsc::Sender<()>, mpsc::Receiver<()>);
    impl Transport for Pause {
        fn get(&mut self, _: CredentialSlot, resource: Resource) -> Result<(u16, Vec<u8>), Error> {
            assert_eq!(resource, Resource::Connection);
            self.0.send(()).unwrap();
            self.1.recv_timeout(Duration::from_secs(5)).unwrap();
            Ok((200, connection(ID).to_string().into_bytes()))
        }
    }
    let (sent, arrived) = mpsc::channel();
    let (resume, wait) = mpsc::channel();
    let grant = live_grant();
    let (mut writer, reader) = RouterFeed::bind(&grant, 60, Pause(sent, wait)).unwrap();
    let job = thread::spawn(move || writer.refresh(None));
    arrived.recv_timeout(Duration::from_secs(5)).unwrap();
    // Workspace reads do not wait on the blocked transport.
    let projected = reader.view(grant.owner_id, grant.project_id).unwrap();
    assert_eq!(
        serde_json::to_value(projected).unwrap()["status"],
        "pending"
    );
    drop(reader);
    resume.send(()).unwrap();
    assert_eq!(job.join().unwrap(), Err(Error::Unauthorized));
}

#[test]
fn codex_execution_is_separate_from_catalog_visibility_and_rechecks_quota() {
    for (case, expected) in [
        ("ok", None),
        ("read-only", Some(Error::RuntimeUnavailable)),
        ("missing-responses", Some(Error::RuntimeUnavailable)),
        ("no-tools", Some(Error::RuntimeUnavailable)),
        ("upstream-stale", Some(Error::Stale)),
        ("missing-health", Some(Error::Stale)),
        ("empty-pool", Some(Error::QuotaExhausted)),
        ("weekly-zero", Some(Error::QuotaExhausted)),
        ("five-hour-zero", Some(Error::QuotaExhausted)),
        ("other-service", Some(Error::ServiceChanged)),
    ] {
        let mut transport = Replay::default();
        let mut conn = connection(ID);
        conn["capabilities"]["responses"] = json!(case != "missing-responses");
        transport.read(Resource::Connection, 200, conn);
        if case != "other-service" {
            let mut list = models(ID);
            if case != "no-tools" {
                list["data"][0]["capabilities"] = json!(["completion", "tools"]);
            }
            transport.read(Resource::Models, 200, list);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            let mut pool = quota(now);
            if case != "missing-health" {
                pool["availableAccountCount"] = json!(if case == "empty-pool" { 0 } else { 2 });
            }
            pool["stale"] = json!(case == "upstream-stale");
            if case == "weekly-zero" {
                pool["weeklyRemainingPercent"] = json!(0);
            }
            if case == "five-hour-zero" {
                pool["fiveHourRemainingPercent"] = json!(0);
            }
            transport.read(Resource::Quota, 200, pool);
            transport.read(Resource::WeeklyUsage, 501, Value::Null);
        }
        let grant = live_grant();
        let (mut writer, reader) = RouterFeed::bind(&grant, 60, transport).unwrap();
        writer
            .expect_service(if case == "other-service" {
                "other"
            } else {
                "service-a"
            })
            .unwrap();
        writer.refresh(None).unwrap();
        let view = reader
            .view(grant.owner_id, grant.project_id)
            .unwrap()
            .with_codex_grant(case != "read-only");
        let pin = view.codex_pin(grant.instance_id, ID, Some("high"));
        assert_eq!(pin.as_ref().err().copied(), expected, "{case}");
        if case == "ok" {
            assert_eq!(pin.unwrap().effective, ID);
            assert_eq!(
                view.codex_pin("other", ID, None),
                Err(Error::RuntimeUnavailable)
            );
            assert_eq!(
                view.codex_pin(grant.instance_id, ID, Some("ultra")),
                Err(Error::UnsupportedReasoning)
            );
        }
    }
}
