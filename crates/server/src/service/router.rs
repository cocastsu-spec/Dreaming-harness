//! Host-only observation. Never resolve a credential or contact the router
//! while reading the workspace, handling Stop, or applying a command.
use super::{Error, Service, OWNER};
use dreaming_cockpit::{RouterReader, RouterView};
mod deployment;
pub(crate) use deployment::routes;
use deployment::Deployment;

pub(super) struct Installed {
    reader: Option<RouterReader>,
    deployment: Option<Deployment>,
}

impl Service {
    pub fn install_router(&mut self, reader: RouterReader) -> Result<(), Error> {
        if self.router.is_some() {
            return Err(Error::Rejected("router already configured"));
        }
        reader
            .view(OWNER, &self.id)
            .map_err(|_| Error::Rejected("router grant unavailable"))?;
        self.router = Some(Installed {
            reader: Some(reader),
            deployment: None,
        });
        Ok(())
    }

    pub fn clear_router(&mut self) {
        self.router = None;
    }

    pub(super) fn router_view(&self) -> RouterView {
        match &self.router {
            Some(installed) => installed
                .reader
                .as_ref()
                .and_then(|reader| reader.view(OWNER, &self.id).ok())
                .map(|v| {
                    v.with_codex_grant(
                        installed.deployment.as_ref().is_some_and(|d| d.codex)
                            && self.runtime.available(dreaming_providers::Provider::Codex),
                    )
                })
                .unwrap_or_else(RouterView::authorization_required),
            None => RouterView::unconfigured(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dreaming_cockpit::{CredentialSlot, ReadGrant, Resource, RouterFeed, Transport};
    use serde_json::json;
    use std::{
        num::NonZeroU64,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Fixture(Arc<AtomicUsize>);
    impl Transport for Fixture {
        fn get(
            &mut self,
            _: CredentialSlot,
            r: Resource,
        ) -> Result<(u16, Vec<u8>), dreaming_cockpit::Error> {
            self.0.fetch_add(1, Ordering::SeqCst);
            let body = match r {
                Resource::Connection => {
                    json!({"product":"cockpit-tools","protocolVersion":1,"serviceId":"private-service","status":"active","models":["advertised%3Aβ"],"capabilities":{"usage":false},"keyLabel":"private-label"})
                }
                Resource::Models => json!({"data":[{"id":"advertised%3Aβ","owned_by":"fixture"}]}),
                Resource::Quota => return Ok((404, Vec::new())),
                Resource::WeeklyUsage => panic!("usage not granted"),
            };
            Ok((200, body.to_string().into_bytes()))
        }
    }

    #[test]
    fn owner_workspace_is_read_only_scoped_and_ephemeral() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("state");
        let project = tmp.path().join("example");
        std::fs::create_dir(&project).unwrap();
        let mut host = Service::open(&data, &project).unwrap();
        let initial = host.view().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let bind = |owner: &str, project: &str| {
            RouterFeed::bind(
                &ReadGrant {
                    owner_id: owner,
                    project_id: project,
                    instance_id: "fixture",
                    slot: CredentialSlot(NonZeroU64::MIN),
                    expires_at: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_secs()
                        + 120,
                },
                60,
                Fixture(calls.clone()),
            )
            .unwrap()
        };
        for (owner, project_id) in [("other", initial.project_id.as_str()), (OWNER, "other")] {
            let (mut writer, reader) = bind(owner, project_id);
            assert!(host.install_router(reader).is_err());
            assert!(writer.refresh(None).is_err());
        }
        let (mut writer, reader) = bind(OWNER, &initial.project_id);
        host.install_router(reader).unwrap();
        assert_eq!(host.view().unwrap().router.unwrap()["status"], "pending");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        writer.refresh(None).unwrap();
        let view = host.view().unwrap();
        assert_eq!(view.revision, initial.revision);
        assert_eq!(view.capabilities, initial.capabilities);
        assert!(view.missions.is_empty());
        let projected = view.router.unwrap();
        assert_eq!(projected["catalog"]["data"][0]["id"], "advertised%3Aβ");
        assert_eq!(projected["status"], "partial");
        assert!(!projected.to_string().contains("private-"));
        assert!(projected["usage"]["data"].is_null());
        assert!(projected["quota"]["data"].is_null());
        let (mut duplicate, second) = bind(OWNER, &initial.project_id);
        assert!(host.install_router(second).is_err());
        assert!(duplicate.refresh(None).is_err());
        let mut second = host.view().unwrap().router.unwrap();
        let budget = projected["displayForMs"].as_u64().unwrap();
        assert!(budget > 0 && budget <= 3_600_000);
        assert!(second["displayForMs"].as_u64().unwrap() <= budget);
        // Time can only reduce the display window. Every other field,
        // including the original observations and authority, is identical.
        second["displayForMs"] = projected["displayForMs"].clone();
        assert_eq!(second, projected);
        drop(writer);
        let revoked = host.view().unwrap().router.unwrap();
        assert_eq!(revoked["status"], "authorization_required");
        assert!(revoked.get("catalog").is_none());
        assert!(revoked.get("displayForMs").is_none());
        host.clear_router();
        assert_eq!(host.view().unwrap().router, initial.router);
        let (mut writer, reader) = bind(OWNER, &initial.project_id);
        host.install_router(reader).unwrap();
        host.clear_router();
        assert!(writer.refresh(None).is_err());
        let (mut writer, reader) = bind(OWNER, &initial.project_id);
        host.install_router(reader).unwrap();
        drop(host);
        assert!(writer.refresh(None).is_err());
        assert_eq!(
            Service::open(&data, &project)
                .unwrap()
                .view()
                .unwrap()
                .router,
            initial.router
        );
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }
}
