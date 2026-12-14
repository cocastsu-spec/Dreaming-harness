//! Synthetic HTTP loopback exercises production request selection, status handling,
//! byte limits and projection. Only the private fixture permits plaintext traffic.
use super::*;
use crate::Router;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    num::NonZeroU64,
    thread,
};

const SLOT: CredentialSlot = CredentialSlot(NonZeroU64::MIN);

struct TestStore(String);
impl CredentialStore for TestStore {
    fn bearer_for(&self, credential: CredentialSlot, origin: &str) -> Option<&str> {
        (credential == SLOT && origin == self.0).then_some("synthetic-only")
    }
}

#[test]
fn production_accepts_only_explicit_https_origin_bound_to_a_slot() {
    for invalid in [
        "http://localhost:123",
        "http://127.0.0.1:0",
        "http://127.0.0.1:01",
        "http://127.0.0.1:123/path",
        "http://127.0.0.1:443@other",
        "http://10.0.0.1:123",
    ] {
        assert!(Https::approved(invalid, SLOT, TestStore(String::new())).is_err());
    }
    for invalid in [
        "http://router.invalid",
        "https://user@router.invalid",
        "https://router.invalid/",
        "https://router.invalid/path",
        "https://router.invalid:0",
        "https://router.invalid:99999",
        "https://router.invalid?mode=admin",
        "https://router.invalid#ignored",
        "https://:1234",
    ] {
        assert!(matches!(
            Https::new(invalid, SLOT, TestStore(String::new())),
            Err(Error::InvalidConfiguration)
        ));
    }
    let mut transport = Https::new(
        "https://router.invalid:8443",
        SLOT,
        TestStore(String::new()),
    )
    .unwrap();
    let config = transport.agent.config();
    assert!(config.https_only());
    assert_eq!(config.max_redirects(), 0);
    assert!(config.proxy().is_none());
    let wrong_slot = CredentialSlot(NonZeroU64::new(2).unwrap());
    assert_eq!(
        transport.get(wrong_slot, Resource::Connection),
        Err(Error::Forbidden)
    );
    // The credential store did not grant access for this origin. No DNS or I/O.
    assert_eq!(
        transport.get(SLOT, Resource::Connection),
        Err(Error::Unauthorized)
    );
}

type Reply = (&'static str, u16, String);

fn serve(replies: Vec<Reply>) -> (Https<TestStore>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        for (expected, status, payload) in replies {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut lines = BufReader::new(&socket).lines().map(Result::unwrap);
            assert_eq!(lines.next().unwrap(), format!("GET {expected} HTTP/1.1"));
            let headers: Vec<_> = lines
                .take_while(|l| !l.is_empty())
                .map(|l| l.to_lowercase())
                .collect();
            assert!(headers
                .iter()
                .any(|l| l == "authorization: bearer synthetic-only"));
            assert!(headers.iter().any(|l| l == "accept: application/json"));
            let extra = if status == 302 {
                "Location: /redirect-not-permitted\r\n"
            } else {
                ""
            };
            write!(socket, "HTTP/1.1 {status} Test\r\n{extra}X-Test: private-header\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", payload.len()).unwrap();
            // A rejected or oversized response need not be consumed.
            let _ = socket.write_all(payload.as_bytes());
        }
    });
    let transport = Https::approved(&origin, SLOT, TestStore(origin.clone())).unwrap();
    (transport, worker)
}

#[test]
fn loopback_reads_exact_routes_then_revocation_wipes_data_and_filters_error() {
    let (transport, worker) = serve(vec![
        ("/v1/cockpit/connection", 200, r#"{"serviceId":"id","status":"active","product":"cockpit-tools","protocolVersion":1,"capabilities":{"usage":true},"models":["synthetic"]}"#.into()),
        ("/v1/models", 200, r#"{"data":[{"id":"synthetic"}]}"#.into()),
        ("/v1/cockpit/quota", 200, r#"{"version":1,"scope":"api_key_account_pool","stale":false,"weeklyRemainingPercent":180,"weeklyCapacityPercent":300,"updatedAt":1000}"#.into()),
        ("/v1/cockpit/usage?range=week", 200, r#"{"product":"cockpit-tools","protocolVersion":1,"range":"week","usage":{"totalTokens":7}}"#.into()),
        ("/v1/cockpit/connection", 403, "private-body".into()),
    ]);
    let mut router = Router::new("test".into(), SLOT, 5, transport).unwrap();
    let ok = router.refresh(1000);
    let wire = serde_json::to_string(&ok).unwrap();
    assert!(!wire.contains("synthetic-only") && !wire.contains("private-header"));
    assert_eq!(ok.catalog.data.unwrap()[0].id, "synthetic");
    assert_eq!(
        ok.quota.data.unwrap().weekly.remaining_basis_points,
        Some(6000)
    );
    assert_eq!(ok.usage.data.unwrap().total_tokens, Some(7));
    let denied = router.refresh(1005);
    assert_eq!(denied.catalog.error, Some(Error::Forbidden));
    assert!(
        denied.catalog.data.is_none() && denied.quota.data.is_none() && denied.usage.data.is_none()
    );
    assert!(!serde_json::to_string(&denied).unwrap().contains("private-"));
    worker.join().unwrap();
}

#[test]
fn loopback_does_not_follow_redirect_or_read_oversized_response() {
    let (mut transport, worker) = serve(vec![
        ("/v1/models", 302, "private-redirect-body".into()),
        ("/v1/models", 200, "x".repeat(MAX_BODY_BYTES + 1)),
    ]);
    assert_eq!(transport.get(SLOT, Resource::Models), Ok((302, vec![])));
    assert_eq!(
        transport.get(SLOT, Resource::Models),
        Err(Error::Incompatible)
    );
    worker.join().unwrap();
}
