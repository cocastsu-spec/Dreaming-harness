//! Read-only owner projection from the private desktop's current project
//! store. No file contents, transcript, provider, write grant, or caller path.
pub(crate) mod inventory;

use crate::Host;
use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{header, HeaderMap, StatusCode},
    response::Response,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub(crate) const ROUTE: &str = "/api/v1/project-knowledge";
const MAX_REQUEST: usize = 2048;
const PAGE_SIZE: usize = 32;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Query {
    project_id: String,
    expected_revision: u64,
    #[serde(default, deserialize_with = "present")]
    query: Option<String>,
    #[serde(default, deserialize_with = "present")]
    offset: Option<usize>,
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn request(bytes: &[u8]) -> Result<Query, StatusCode> {
    if bytes.len() > MAX_REQUEST {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    // A derived Serde struct also accepts positional arrays. Do not parse to
    // Value first, which would discard duplicate field names.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(StatusCode::BAD_REQUEST);
    }
    let input: Query = serde_json::from_slice(bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
    if input
        .offset
        .is_some_and(|offset| input.query.is_some() || !offset.is_multiple_of(PAGE_SIZE))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(input)
}

fn current_root(path: &Path, pinned: &same_file::Handle) -> bool {
    path.canonicalize().is_ok_and(|p| p == path)
        && same_file::Handle::from_path(path).is_ok_and(|p| p == *pinned)
}

fn encode(
    project_id: &str,
    revision: u64,
    mode: &'static str,
    result: impl Serialize,
) -> Result<Vec<u8>, StatusCode> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply<'a, T> {
        project_id: &'a str,
        revision: u64,
        mode: &'static str,
        result: T,
    }
    serde_json::to_vec(&Reply {
        project_id,
        revision,
        mode,
        result,
    })
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn knowledge_status(error: crate::Error) -> StatusCode {
    match error {
        crate::Error::Conflict => StatusCode::CONFLICT,
        // A bounded producer can reject a persisted corpus without the
        // underlying desktop service having failed. A 5xx would retire it.
        crate::Error::Invalid | crate::Error::Rejected(_) => StatusCode::UNPROCESSABLE_ENTITY,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

#[derive(Serialize)]
struct InventoryPage {
    offset: usize,
    #[serde(flatten)]
    page: inventory::Page,
}

fn inventory_page(
    inventory: &inventory::Inventory,
    offset: usize,
) -> Result<InventoryPage, StatusCode> {
    let page = inventory
        .list(offset, PAGE_SIZE)
        .map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)?;
    // Page zero is also the only valid page for an empty snapshot. Never
    // clamp an out-of-range request to a different page or revision.
    if offset != 0 && offset >= page.total {
        return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    Ok(InventoryPage { offset, page })
}

fn checked(host: &Host, input: Query) -> Result<Vec<u8>, StatusCode> {
    let pinned = host
        .knowledge_root
        .as_deref()
        .filter(|_| host.origin == crate::embedded::ORIGIN)
        .ok_or(StatusCode::FORBIDDEN)?;
    let service = host.service.try_lock().map_err(|_| StatusCode::CONFLICT)?;
    let root = Path::new(&service.path);
    if service.id != input.project_id
        || *host.revisions.borrow() != input.expected_revision
        || !current_root(root, pinned)
    {
        return Err(StatusCode::CONFLICT);
    }
    // The single-owner store and the service mutex keep workspace revision
    // fixed through serialization. This is not a filesystem snapshot or a
    // promise about the current revision when a renderer later paints it.
    let (revision, rows) = service.knowledge_records().map_err(knowledge_status)?;
    if revision != input.expected_revision {
        return Err(StatusCode::CONFLICT);
    }
    let invalid = |_| StatusCode::UNPROCESSABLE_ENTITY;
    let inventory = inventory::Inventory::build(rows).map_err(invalid)?;
    let bytes = match input.query {
        Some(query) => encode(
            &service.id,
            revision,
            "search",
            inventory.search(&query, PAGE_SIZE).map_err(invalid)?,
        )?,
        None => encode(
            &service.id,
            revision,
            "inventory",
            inventory_page(&inventory, input.offset.unwrap_or_default())?,
        )?,
    };
    if !current_root(root, pinned) {
        return Err(StatusCode::CONFLICT);
    }
    Ok(bytes)
}

pub(crate) async fn read(State(host): State<Host>, headers: HeaderMap, body: Bytes) -> Response {
    if crate::unique(&headers, header::CONTENT_TYPE) != Some("application/json") {
        return crate::problem(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    let input = match request(&body) {
        Ok(input) => input,
        Err(status) => return crate::problem(status),
    };
    static ONE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let Ok(slot) = ONE.try_acquire() else {
        return crate::problem(StatusCode::TOO_MANY_REQUESTS);
    };
    let pairing = host.pairing.clone();
    let result = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        checked(&host, input)
    })
    .await;
    // Embedded::handle holds its native credential lease over this response.
    // Still fail closed if a long operation crosses the authorization deadline.
    if !pairing.lock().is_ok_and(|p| p.authorized(&headers)) {
        return crate::problem(StatusCode::UNAUTHORIZED);
    }
    match result {
        Ok(Ok(bytes)) => {
            let mut response = Response::new(Body::from(bytes));
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                header::HeaderValue::from_static("application/json"),
            );
            response
        }
        Ok(Err(status)) => crate::problem(status),
        Err(_) => crate::problem(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_refusal_does_not_retire_the_desktop_host() {
        assert_eq!(
            knowledge_status(crate::Error::Invalid),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            knowledge_status(crate::Error::Rejected("not projected")),
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            knowledge_status(crate::Error::Conflict),
            StatusCode::CONFLICT
        );
        assert_eq!(
            knowledge_status(crate::Error::File(std::io::Error::other("not emitted"))),
            StatusCode::INTERNAL_SERVER_ERROR
        );
    }

    #[test]
    fn object_only_exact_query_and_bounded_input() {
        let parsed = request(br#"{ "projectId": "owner", "expectedRevision": 7 }"#).unwrap();
        assert_eq!(
            (parsed.project_id.as_str(), parsed.expected_revision),
            ("owner", 7)
        );
        assert!(parsed.query.is_none());
        let parsed =
            request(br#"{ "projectId": "owner", "expectedRevision": 7, "query": "goal" }"#)
                .unwrap();
        assert_eq!(parsed.query.as_deref(), Some("goal"));
        for body in [
            r#"["owner",7,"goal"]"#,
            r#"{"projectId":"owner","expectedRevision":7,"path":"."}"#,
            r#"{"projectId":"owner","expectedRevision":7,"expectedRevision":7}"#,
            r#"{"projectId":"owner","expectedRevision":7,"query":null}"#,
            r#"{"projectId":"owner","expectedRevision":"7"}"#,
            r#"{"projectId":"owner"}"#,
            r#"{"projectId":"owner","expectedRevision":7} {}"#,
        ] {
            assert_eq!(
                request(body.as_bytes()).err(),
                Some(StatusCode::BAD_REQUEST)
            );
        }
        assert_eq!(
            request(&[b' '; MAX_REQUEST + 1]).err(),
            Some(StatusCode::PAYLOAD_TOO_LARGE)
        );
    }

    #[test]
    fn offset_is_strict_and_inventory_only() {
        for (offset, expected) in [("0", 0), ("32", 32)] {
            let body = format!(r#"{{"projectId":"owner","expectedRevision":7,"offset":{offset}}}"#);
            assert_eq!(request(body.as_bytes()).unwrap().offset, Some(expected));
        }
        for suffix in [
            r#""offset":null"#,
            r#""offset":"32""#,
            r#""offset":-32"#,
            r#""offset":32.0"#,
            r#""offset":31"#,
            r#""offset":0,"query":"needle""#,
            r#""offset":32,"offset":32"#,
        ] {
            let body = format!(r#"{{"projectId":"owner","expectedRevision":7,{suffix}}}"#);
            assert_eq!(
                request(body.as_bytes()).err(),
                Some(StatusCode::BAD_REQUEST)
            );
        }
    }

    #[test]
    fn inventory_echoes_page_offset_and_refuses_the_empty_tail() {
        let rows = (0..PAGE_SIZE + 1)
            .map(|i| {
                let mission_id = format!("sha256:{i:064x}");
                inventory::Record {
                    source_id: format!("mission:{mission_id}"),
                    mission_id,
                    task_id: None,
                    text: format!("Objective {i}"),
                    kind: inventory::Kind::MissionObjective,
                }
            })
            .collect();
        let inventory = inventory::Inventory::build(rows).unwrap();
        let first = inventory_page(&inventory, 0).unwrap();
        let last = inventory_page(&inventory, PAGE_SIZE).unwrap();
        assert_eq!(first.page.items.len(), PAGE_SIZE);
        assert_eq!(last.page.items.len(), 1);
        assert_eq!(
            last.page.items[0].display_line.as_deref(),
            Some("Objective 32")
        );
        let bytes = encode("owner", 7, "inventory", last).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["result"]["offset"], PAGE_SIZE);
        assert_eq!(value["result"]["total"], PAGE_SIZE + 1);
        assert_eq!(value["result"]["items"].as_array().unwrap().len(), 1);
        let empty = inventory::Inventory::build(vec![]).unwrap();
        assert_eq!(inventory_page(&empty, 0).unwrap().page.total, 0);
        for (data, offset) in [(&inventory, 64), (&inventory, 160), (&empty, 32)] {
            assert_eq!(
                inventory_page(data, offset).err(),
                Some(StatusCode::UNPROCESSABLE_ENTITY)
            );
        }
    }

    #[test]
    #[cfg(unix)]
    fn same_spelling_or_alias_cannot_replace_original_directory() {
        use std::{fs, os::unix::fs::symlink};
        let fixture = tempfile::tempdir().unwrap();
        let here = fixture.path().canonicalize().unwrap();
        let root = here.join("project");
        let moved = here.join("moved");
        fs::create_dir(&root).unwrap();
        let identity = same_file::Handle::from_path(&root).unwrap();
        assert!(current_root(&root, &identity));
        fs::rename(&root, &moved).unwrap();
        symlink(&moved, &root).unwrap();
        assert!(!current_root(&root, &identity));
        fs::remove_file(&root).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(!current_root(&root, &identity));
    }
}
