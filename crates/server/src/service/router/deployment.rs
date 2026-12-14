//! One operator-supplied project grant. No endpoint or credential in the wire contract.
use super::{Error, Installed, Service, OWNER};
use crate::Host;
use axum::{extract::State, http::StatusCode, response::Response, routing::post, Json, Router};
use dreaming_cockpit::{
    https::{CredentialStore, Https},
    CredentialSlot, Pin, ReadGrant, RouterFeed,
};
use dreaming_providers::process::CodexRoute;
use serde::Deserialize;
use std::{
    num::NonZeroU64,
    sync::{mpsc, Arc},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::oneshot;

const SLOT: CredentialSlot = CredentialSlot(NonZeroU64::MIN);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Grant {
    project_id: String,
    origin: String,
    service_id: String,
    credential_ref: String,
    expires_at: u64,
    ttl_seconds: u64,
    #[serde(default)]
    codex: bool,
}

struct Secret {
    origin: String,
    token: String,
}
struct Store(Arc<Secret>);
impl CredentialStore for Store {
    fn bearer_for(&self, slot: CredentialSlot, origin: &str) -> Option<&str> {
        (slot == SLOT && self.0.origin == origin).then_some(&self.0.token)
    }
}

pub(super) struct Deployment {
    secret: Arc<Secret>,
    pub(super) codex: bool,
    retry: mpsc::SyncSender<oneshot::Sender<()>>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Grant {
    fn install(self, project: &str) -> Option<Installed> {
        let name = self.credential_ref.strip_prefix("DREAMING_COCKPIT_KEY_")?;
        if self.project_id != project
            || self.expires_at <= now()
            || !(5..=3600).contains(&self.ttl_seconds)
            || name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            || self.service_id.trim().is_empty()
            || self.service_id.len() > 256
        {
            return None;
        }
        let token = std::env::var(&self.credential_ref).ok()?;
        if token.is_empty() || token.len() > 4096 || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return None;
        }
        let secret = Arc::new(Secret {
            origin: self.origin,
            token,
        });
        let transport = Https::approved(&secret.origin, SLOT, Store(secret.clone())).ok()?;
        let instance = dreaming_slp::sha256(
            &serde_json::to_vec(&(
                project,
                &secret.origin,
                &self.service_id,
                &self.credential_ref,
            ))
            .ok()?,
        );
        let (mut feed, reader) = RouterFeed::bind(
            &ReadGrant {
                owner_id: OWNER,
                project_id: project,
                instance_id: &instance,
                slot: SLOT,
                expires_at: self.expires_at,
            },
            self.ttl_seconds,
            transport,
        )
        .ok()?;
        feed.expect_service(&self.service_id).ok()?;
        let (retry, rx) = mpsc::sync_channel::<oneshot::Sender<()>>(1);
        std::thread::Builder::new()
            .name("cockpit-feed".into())
            .spawn(move || {
                let mut next = feed.refresh(None);
                while let Ok(Some(until)) = next {
                    let wait =
                        Duration::from_secs(until.min(self.expires_at).saturating_sub(now()));
                    next = match rx.recv_timeout(wait) {
                        Ok(done) => {
                            let result = feed.retry();
                            let _ = done.send(());
                            result
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => feed.refresh(None),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                }
            })
            .ok()?;
        Some(Installed {
            reader: Some(reader),
            deployment: Some(Deployment {
                secret,
                codex: self.codex,
                retry,
            }),
        })
    }
}

impl Service {
    pub(crate) fn configure_cockpit(&mut self) -> Result<(), Error> {
        let Some(raw) = std::env::var_os("DREAMING_COCKPIT_GRANT") else {
            return Ok(());
        };
        if self.router.is_some() {
            return Err(Error::Rejected("router already configured"));
        }
        self.router = Some(
            raw.to_str()
                .and_then(|s| serde_json::from_str::<Grant>(s).ok())
                .and_then(|grant| grant.install(&self.id))
                .unwrap_or(Installed {
                    reader: None,
                    deployment: None,
                }),
        );
        Ok(())
    }

    pub(crate) fn cockpit_launch(
        &self,
        instance: &str,
        model: &str,
        effort: Option<&str>,
    ) -> Result<(Pin, CodexRoute), Error> {
        let pin = self.router_view().codex_pin(instance, model, effort).map_err(|_| Error::Rejected(
            "Cockpit route, quota or model unavailable. Refresh Cockpit and choose a supported model."
        ))?;
        let deployment = self
            .router
            .as_ref()
            .and_then(|i| i.deployment.as_ref())
            .ok_or(Error::Conflict)?;
        Ok((
            pin,
            CodexRoute {
                base_url: format!("{}/v1", deployment.secret.origin),
                bearer: deployment.secret.token.clone(),
                // The wire digest includes a colon, which is reserved on Windows.
                home: self
                    .data
                    .join("cockpit-codex")
                    .join(pin_directory(instance).ok_or(Error::Conflict)?),
            },
        ))
    }
}

fn pin_directory(instance: &str) -> Option<&str> {
    instance
        .strip_prefix("sha256:")
        .filter(|id| id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(crate) fn routes() -> Router<Host> {
    Router::new().route("/api/v1/cockpit/refresh", post(refresh))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Refresh {
    project_id: String,
}

async fn refresh(State(host): State<Host>, Json(req): Json<Refresh>) -> Response {
    let wait = {
        let Ok(service) = host.service.lock() else {
            return crate::problem(StatusCode::INTERNAL_SERVER_ERROR);
        };
        if service.id != req.project_id {
            return crate::problem(StatusCode::CONFLICT);
        }
        service
            .router
            .as_ref()
            .and_then(|i| i.deployment.as_ref())
            .and_then(|d| {
                let (tx, rx) = oneshot::channel();
                d.retry.try_send(tx).ok().map(|_| rx)
            })
    };
    // An already queued request coalesces. Never hold the service lock over I/O.
    if let Some(wait) = wait {
        let _ = tokio::time::timeout(Duration::from_secs(21), wait).await;
    }
    crate::respond(host, |s| Ok(s.router_view())).await
}
