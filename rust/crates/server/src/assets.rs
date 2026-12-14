//! Only owner-independent, fixed-URL generated code is eligible. Revalidate
//! every use against the bytes held by this process, including after restart.
use super::{
    problem, Bytes, Error, HeaderMap, HeaderName, HeaderValue, IntoResponse, Response, StatusCode,
};
use axum::http::header;

pub(super) fn eligible(path: &str) -> bool {
    matches!(
        path,
        "/boot.js" | "/dreaming_web.js" | "/dreaming_web_bg.wasm"
    )
}

pub(super) struct Asset {
    mime: &'static str,
    bytes: Bytes,
    tag: Option<HeaderValue>,
}

impl Asset {
    pub(super) fn new(path: &str, mime: &'static str, bytes: Bytes) -> Result<Self, Error> {
        let tag = if eligible(path) {
            let digest = dreaming_slp::sha256(&bytes);
            Some(HeaderValue::from_str(&format!("\"{digest}\"")).map_err(|_| Error::Invalid)?)
        } else {
            None
        };
        Ok(Self { mime, bytes, tag })
    }

    // Called only on GET/HEAD, after the normal Host and Origin checks.
    pub(super) fn response(&self, headers: &HeaderMap) -> Response {
        let full = || ([(header::CONTENT_TYPE, self.mime)], self.bytes.clone()).into_response();
        let Some(tag) = &self.tag else {
            return full();
        };
        if headers.contains_key(header::IF_MATCH) && !matches_tag(headers, header::IF_MATCH, tag) {
            return problem(StatusCode::PRECONDITION_FAILED);
        }
        let mut res = if matches_tag(headers, header::IF_NONE_MATCH, tag) {
            let mut unchanged = StatusCode::NOT_MODIFIED.into_response();
            // A 304 carries no body. If a length is present it must be the
            // full representation length, not an inferred zero (RFC 9110 §8.6).
            unchanged
                .headers_mut()
                .insert(header::CONTENT_LENGTH, self.bytes.len().into());
            unchanged
        } else {
            full()
        };
        res.headers_mut().insert(header::ETAG, tag.clone());
        res
    }
}

// RFC 9110 §§8.8.3 and 13.1: weak comparison only for If-None-Match.
// Quoted opaque tags can contain commas. Validate the entire list, including
// repeated field lines, before using a match. Malformed input never yields 304.
fn matches_tag(headers: &HeaderMap, name: HeaderName, current: &HeaderValue) -> bool {
    let weak_ok = name == header::IF_NONE_MATCH;
    let fields = headers.get_all(name);
    let mut found = false;
    for field in &fields {
        let mut list = field.as_bytes().trim_ascii();
        if list == b"*" {
            return fields.iter().count() == 1;
        }
        while !list.is_empty() {
            if let Some(next) = list.strip_prefix(b",") {
                list = next.trim_ascii_start();
                continue;
            }
            let weak = list.starts_with(b"W/");
            if weak {
                list = &list[2..];
            }
            let Some(rest) = list.strip_prefix(b"\"") else {
                return false;
            };
            let Some(end) = rest.iter().position(|&b| b == b'"') else {
                return false;
            };
            if rest[..end].iter().any(|&b| b < 0x21 || b == 0x7f) {
                return false;
            }
            let (tag, tail) = list.split_at(end + 2);
            found |= (weak_ok || !weak) && tag == current.as_bytes();
            list = tail.trim_ascii_start();
            if !list.is_empty() && !list.starts_with(b",") {
                return false;
            }
        }
    }
    found
}
