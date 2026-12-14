use super::*;
use dreaming_cockpit::{CredentialSlot, ReadGrant, Resource, RouterFeed, Transport};
use std::num::NonZeroU64;
use std::time::{SystemTime, UNIX_EPOCH};

struct Catalog;
impl Transport for Catalog {
    fn get(
        &mut self,
        _: CredentialSlot,
        resource: Resource,
    ) -> Result<(u16, Vec<u8>), dreaming_cockpit::Error> {
        let data = match resource {
            Resource::Connection => {
                json!({"product":"cockpit-tools","protocolVersion":1,"serviceId":"not-for-client","status":"active","models":["scoped%3Aβ"],"capabilities":{"usage":false}})
            }
            Resource::Models => json!({"data":[{"id":"scoped%3Aβ","owned_by":"fixture"}]}),
            Resource::Quota => return Ok((404, vec![])),
            Resource::WeeklyUsage => panic!("unexpected usage lookup"),
        };
        Ok((200, data.to_string().into_bytes()))
    }
}

#[tokio::test]
async fn same_revision_reads_observe_revocation_and_never_replay_a_catalog_after_restart() {
    let (dir, initial, _) = fixture();
    drop(initial);
    let open = || Service::open(&dir.path().join("data"), &dir.path().join("project")).unwrap();
    let mut host = open();
    let project = host.view().unwrap().project_id;
    let (mut source, reader) = RouterFeed::bind(
        &ReadGrant {
            owner_id: "local-owner",
            project_id: &project,
            instance_id: "fixture",
            slot: CredentialSlot(NonZeroU64::MIN),
            expires_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                + 120,
        },
        60,
        Catalog,
    )
    .unwrap();
    host.install_router(reader).unwrap();
    let (app, code) = application(host, dir.path(), 39123).unwrap();
    let cookie = pair(&app, &code).await;
    let initial = request(&app, WS, None, &cookie, HOST, "").await.2;
    assert_eq!(initial["router"]["status"], "pending");
    source.refresh(None).unwrap();
    let unauthorized = request(&app, WS, None, "", HOST, "").await;
    assert_eq!(unauthorized.0, 401);
    assert!(!unauthorized.2.to_string().contains("scoped%3Aβ"));
    let granted = request(&app, WS, None, &cookie, HOST, "").await.2;
    assert_eq!(granted["revision"], initial["revision"]);
    assert_eq!(granted["router"]["catalog"]["data"][0]["id"], "scoped%3Aβ");
    assert!(!granted.to_string().contains("not-for-client"));
    let choices = |revision: &Value| json!({"projectId":project,"expectedRevision":revision});
    let current = request(
        &app,
        "/api/v1/profile-options",
        Some(choices(&granted["revision"])),
        &cookie,
        HOST,
        ORIGIN,
    )
    .await;
    assert_eq!(current.0, 200);
    assert_eq!(current.2["router"], granted["router"]);
    let original = start(&granted["projectId"]);
    let recorded = post(&app, &cookie, original.clone()).await;
    assert_eq!(recorded.0, 200);
    assert_eq!(
        recorded.2["router"]["catalog"]["data"][0]["id"],
        "scoped%3Aβ"
    );
    drop(source);
    let revoked = request(&app, WS, None, &cookie, HOST, "").await.2;
    assert_eq!(revoked["revision"], recorded.2["revision"]);
    assert_eq!(revoked["router"]["status"], "authorization_required");
    assert!(revoked["router"].get("catalog").is_none());
    assert_eq!(revoked["capabilities"], initial["capabilities"]);
    let denied = request(
        &app,
        "/api/v1/profile-options",
        Some(choices(&revoked["revision"])),
        &cookie,
        HOST,
        ORIGIN,
    )
    .await;
    assert_eq!(denied.0, 200);
    assert_eq!(denied.2["router"], revoked["router"]);
    let forged = json!({"action":"router.refresh","requestId":"forged","projectId":project,
        "expectedRevision":revoked["revision"],"payload":{"instanceId":"fixture"}});
    assert_eq!(post(&app, &cookie, forged).await.0, 422);
    // A duplicate command is not a cached snapshot of the actor's former rights.
    let replay = post(&app, &cookie, original).await;
    assert_eq!(replay.0, 200);
    assert_eq!(replay.2, revoked);
    assert!(!replay.2.to_string().contains("scoped%3Aβ"));
    let mission = &revoked["missions"][0];
    let stop = json!({"action":"stop","requestId":"stop-after-revocation","projectId":project,
        "missionId":mission["id"],"expectedRevision":mission["revision"],
        "generation":mission["generation"],"payload":{}});
    let saved = post(&app, &cookie, stop).await;
    assert_eq!(saved.0, 200);
    assert_eq!(saved.2["missions"][0]["status"], "stopped");
    assert!(!saved.2.to_string().contains("scoped%3Aβ"));
    drop(app);
    let fresh = open().view().unwrap();
    assert_eq!(fresh.missions[0].status, "stopped");
    assert_eq!(fresh.missions.len(), 1);
    assert_eq!(fresh.router.unwrap()["status"], "unconfigured");
}
