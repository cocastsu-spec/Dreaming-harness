//! Local path-status inspection is not a chat tool. It is never available on
//! the browser router and accepts no paths, provider output, arguments or refs.
use super::*;
use axum::http::HeaderMap;
use std::path::Path;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Query {
    project_id: String,
    expected_revision: u64,
    expected_status_scope: String,
}

impl Chat {
    /// Set before the private host can be observed, never by a web request.
    pub(crate) fn configure_status(&self, selected: bool) {
        if let Ok(mut h) = self.state.lock() {
            h.status_supported = Some(selected);
        }
    }

    pub(crate) fn set_status_grant(&self, grant: Option<Arc<same_file::Handle>>) -> bool {
        let Ok(mut h) = self.state.try_lock() else {
            return false;
        };
        // Revocation must also work while the view is busy. The generation
        // change and the second check discard any inspection already underway.
        if h.status_supported != Some(true) || (grant.is_some() && !h.active.is_empty()) {
            return false;
        }
        let ok = grant.is_none() || self.same_project(grant.as_deref());
        h.status_grant = grant.filter(|_| ok);
        self.invalidate_readbacks();
        self.changes.send_replace(());
        ok
    }

    // Opaque comparison label, never an authorization token. Every request
    // independently checks both the desktop session and native menu grant.
    pub(super) fn status_scope(&self, h: &History) -> Option<String> {
        let allowed =
            h.status_supported == Some(true) && self.same_project(h.status_grant.as_deref());
        let generation = self.read_generation.load(Ordering::Relaxed);
        (allowed && generation != u64::MAX).then(|| {
            dreaming_slp::sha256(
                format!("local-status:{}:{generation}", self.prefix_scope).as_bytes(),
            )
        })
    }
}

fn verify(host: &Host, input: &Query) -> Result<(), Error> {
    let chat = &host.native;
    let h = chat.state.try_lock().map_err(|_| Error::Conflict)?;
    if host.origin != crate::embedded::ORIGIN
        || chat.project != input.project_id
        || !h.active.is_empty()
        || chat.status_scope(&h).as_ref() != Some(&input.expected_status_scope)
    {
        return Err(Error::Conflict);
    }
    let service = host.service.try_lock().map_err(|_| Error::Conflict)?;
    if service.id != input.project_id
        || chat.cwd != Path::new(&service.path)
        || *host.revisions.borrow() != input.expected_revision
        || !service.can_rebind()
    {
        return Err(Error::Conflict);
    }
    Ok(())
}

fn checked(
    host: &Host,
    input: Query,
    inspect: impl FnOnce(&Path, &Path) -> ResultView,
) -> ResultView {
    let _writer = host
        .worktree_writer
        .try_lock()
        .map_err(|_| Error::Conflict)?;
    let watch = host.native.changes();
    verify(host, &input)?;
    // Do not hold the service, history, approval or credential lock over I/O.
    // Never turn an unavailable inspection into a clean report. An ordinary
    // unsupported checkout must not retire the desktop's active service.
    let changes = inspect(&host.native.cwd, &host.native.scratch)
        .map_err(|_| Error::Rejected("Status unavailable."))?;
    verify(host, &input)?;
    if watch.has_changed().unwrap_or(true) {
        return Err(Error::Conflict);
    }
    Ok(json!({
        "projectId": input.project_id,
        "revision": input.expected_revision,
        "workspaceStatusScope": input.expected_status_scope,
        "changes":changes,
    }))
}

pub(crate) async fn read(
    State(host): State<Host>,
    headers: HeaderMap,
    Json(input): Json<Query>,
) -> Response {
    static ONE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let Ok(slot) = ONE.try_acquire() else {
        return crate::problem(StatusCode::TOO_MANY_REQUESTS);
    };
    let pairing = host.pairing.clone();
    let result = tokio::task::spawn_blocking(move || {
        // Retain the slot even if the WebView drops its response.
        let _slot = slot;
        checked(&host, input, crate::changes::inspect)
    })
    .await;
    if !pairing.lock().is_ok_and(|p| p.authorized(&headers)) {
        return crate::problem(StatusCode::UNAUTHORIZED);
    }
    crate::response(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture() -> (tempfile::TempDir, Host, Query) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("demo");
        fs::create_dir(&path).unwrap();
        let service = Service::open(&tmp.path().join("data"), &path).unwrap();
        let host = crate::host(
            service,
            "dreaming.localhost".into(),
            crate::embedded::ORIGIN.into(),
            None,
            |_, _| Ok(crate::Bytes::from_static(b"static")),
        )
        .unwrap();
        let chat = &host.native;
        chat.configure_status(true);
        assert!(chat.set_status_grant(Some(Arc::new(same_file::Handle::from_path(&path).unwrap()))));
        let query = Query {
            project_id: chat.project.clone(),
            expected_revision: *host.revisions.borrow(),
            expected_status_scope: chat.status_scope(&chat.state.lock().unwrap()).unwrap(),
        };
        (tmp, host, query)
    }

    #[test]
    fn stale_session_or_regrant_cannot_release_a_previous_result() {
        let (_tmp, host, input) = fixture();
        let result = checked(&host, input, |path, _| {
            assert_eq!(path, host.native.cwd);
            assert!(host.native.set_status_grant(None));
            assert!(host
                .native
                .set_status_grant(Some(Arc::new(same_file::Handle::from_path(path).unwrap()))));
            Ok(json!({"private":"discard"}))
        });
        assert!(matches!(result, Err(Error::Conflict)));
        let (_tmp, host, input) = fixture();
        host.native.invalidate_readbacks();
        assert!(matches!(
            checked(&host, input, |_, _| panic!("rotated session")),
            Err(Error::Conflict)
        ));
    }

    #[test]
    fn changes_during_inspection_cancel_the_result() {
        let (_tmp, host, q) = fixture();
        let result = checked(&host, q, |_, _| {
            host.native.changes.send_replace(());
            Ok(json!({"private":"discard"}))
        });
        assert!(matches!(result, Err(Error::Conflict)));
        let (_tmp, host, q) = fixture();
        let _busy = host.worktree_writer.lock().unwrap();
        assert!(matches!(
            checked(&host, q, |_, _| panic!("writer busy")),
            Err(Error::Conflict)
        ));
    }

    #[test]
    fn scope_only_selects_the_current_granted_folder() {
        let (_tmp, host, mut q) = fixture();
        let exact = checked(
            &host,
            Query {
                project_id: q.project_id.clone(),
                expected_revision: q.expected_revision,
                expected_status_scope: q.expected_status_scope.clone(),
            },
            |path, data| {
                assert_eq!(path, host.native.cwd);
                assert_eq!(data, host.native.scratch);
                assert!(!data.starts_with(path) && !path.starts_with(data));
                Ok(json!({"files":[],"omitted":0}))
            },
        )
        .unwrap();
        assert_eq!(exact["workspaceStatusScope"], q.expected_status_scope);
        assert!(!exact.to_string().contains(&host.native.prefix_scope));
        assert!(!exact
            .to_string()
            .contains(host.native.cwd.to_str().unwrap()));
        q.expected_revision += 1;
        assert!(matches!(
            checked(&host, q, |_, _| panic!("stale revision")),
            Err(Error::Conflict)
        ));
        let (_tmp, host, mut q) = fixture();
        q.project_id.push('x');
        assert!(matches!(
            checked(&host, q, |_, _| panic!("different project")),
            Err(Error::Conflict)
        ));
        let (_tmp, host, q) = fixture();
        assert!(host.native.set_status_grant(None));
        assert!(matches!(
            checked(&host, q, |_, _| panic!("no grant")),
            Err(Error::Conflict)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn replaced_project_cannot_inherit_read_authority() {
        let (tmp, host, q) = fixture();
        let result = checked(&host, q, |path, _| {
            fs::rename(path, tmp.path().join("old")).unwrap();
            fs::create_dir(path).unwrap();
            Ok(json!({"private":"discard"}))
        });
        assert!(matches!(result, Err(Error::Conflict)));
    }
}
