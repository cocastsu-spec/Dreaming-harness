//! Read only settled direct messages. No transcript index, routing state,
//! provider output, drafts or query saved alongside the conversation.
use super::*;

pub(crate) fn allowed(c: &Chat, w: &Workspace) -> bool {
    c.open
        && !c.pending
        && c.error.is_none()
        && c.snapshot
            .as_ref()
            .is_some_and(|s| s.project_id == w.project_id)
        && c.thread().is_some_and(|t| {
            t.cockpit_pin.is_none()
                && matches!(t.mode.as_str(), "read-only" | "workspace-write")
                && matches!(t.status.as_str(), "completed" | "failed" | "interrupted")
                && !t.stopping
                && t.approval.is_none()
        })
}

#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn fold(value: &str) -> String {
    if value.is_ascii() {
        value.to_ascii_lowercase()
    } else {
        value.chars().flat_map(char::to_lowercase).collect()
    }
}

// Locate one hit without retaining all matches. Work in source UTF-8 bytes,
// not lowered byte offsets (İ expands, ẞ shrinks), to keep text exact.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn locate(text: &str, needle: &str, hit: usize) -> (usize, Option<(usize, usize)>) {
    if needle.is_empty() {
        return (0, None);
    }
    let folded = fold(text);
    let mut hits = folded.match_indices(needle);
    let mut total = 0;
    let mut found = None;
    for (start, _) in hits.by_ref() {
        if total == hit {
            found = Some(start);
            total += 1 + hits.count();
            break;
        }
        total += 1;
    }
    let range = found.and_then(|start| {
        let end = start + needle.len();
        if text.is_ascii() {
            return Some((start, end));
        }
        let mut lower = 0;
        let mut first = None;
        for (i, c) in text.char_indices() {
            lower += c.to_lowercase().map(char::len_utf8).sum::<usize>();
            if lower > start && first.is_none() {
                first = Some(i);
            }
            if lower >= end {
                return Some((first?, i + c.len_utf8()));
            }
        }
        None
    });
    (total, range)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_unicode_offsets_match_original_bytes() {
        let s = "İ ẞß 💡 PhIÊN Bản ß";
        for (q, n, count, want) in [
            ("I", 0, 2, "İ"),
            ("ß", 0, 3, "ẞ"),
            ("ß", 2, 3, "ß"),
            ("💡", 0, 1, "💡"),
            ("PHIÊN BẢN", 0, 1, "PhIÊN Bản"),
        ] {
            let (total, hit) = locate(s, &fold(q), n);
            assert_eq!(total, count, "{q}");
            let (a, b) = hit.unwrap();
            assert_eq!(&s[a..b], want);
        }
        assert_eq!(locate("<x>.*", ".*", 0), (1, Some((3, 5))));
        assert_eq!(locate(s, "", 0), (0, None));
        assert_eq!(
            locate(&"a".repeat(65536), "a", 65535),
            (65536, Some((65535, 65536)))
        );
    }

    #[test]
    fn only_an_admitted_settled_direct_thread() {
        let snapshot = serde_json::from_value(json!({
            "projectId":"p", "providers":[],
            "threads":[{"id":"c", "turnId":"t", "provider":"claude",
                "title":"chat", "status":"completed", "stopping":false, "messages":[]}]
        }))
        .unwrap();
        let mut c = Chat {
            open: true,
            selected: Some("c".into()),
            snapshot: Some(snapshot),
            ..Chat::default()
        };
        let mut w = Workspace {
            project_id: "p".into(),
            ..Default::default()
        };
        assert!(allowed(&c, &w));
        w.project_id = "other".into();
        assert!(!allowed(&c, &w));
        w.project_id = "p".into();
        for status in ["running", "approval", "unknown"] {
            c.snapshot.as_mut().unwrap().threads[0].status = status.into();
            assert!(!allowed(&c, &w));
        }
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        t.status = "completed".into();
        t.cockpit_pin = Some(json!({}));
        assert!(!allowed(&c, &w));
        let t = &mut c.snapshot.as_mut().unwrap().threads[0];
        t.cockpit_pin = None;
        t.supervisor_for = Some("mission".into());
        assert!(!allowed(&c, &w));
    }
}
