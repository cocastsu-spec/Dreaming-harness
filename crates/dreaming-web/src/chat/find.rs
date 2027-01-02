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

// A Find pass visits every visible paragraph, even when the text is already
// folded. Borrow unchanged bytes (including uncased or lowercase Unicode),
// and report whether folded match offsets are also original byte offsets.
// Only allocate a folded buffer when a scalar actually changes.
#[cfg(any(test, target_arch = "wasm32"))]
fn folded_for_match(text: &str) -> (std::borrow::Cow<'_, str>, bool) {
    use std::borrow::Cow;

    let Some(first_special) = text
        .bytes()
        .position(|byte| byte.is_ascii_uppercase() || !byte.is_ascii())
    else {
        return (Cow::Borrowed(text), true);
    };
    // All earlier bytes are plain ASCII, so the first special byte is a
    // UTF-8 boundary. ASCII case conversion keeps all byte offsets intact.
    if text[first_special..].is_ascii() {
        return (Cow::Owned(text.to_ascii_lowercase()), true);
    }
    let Some((relative, _)) = text[first_special..].char_indices().find(|&(_, c)| {
        let mut lower = c.to_lowercase();
        lower.next() != Some(c) || lower.next().is_some()
    }) else {
        return (Cow::Borrowed(text), true);
    };
    // The prefix before the first changed scalar is already folded. Keep
    // its exact bytes; the Unicode suffix can expand or shrink.
    let start = first_special + relative;
    let mut folded = String::with_capacity(text.len());
    folded.push_str(&text[..start]);
    folded.extend(text[start..].chars().flat_map(char::to_lowercase));
    (Cow::Owned(folded), false)
}

// Locate one hit without retaining all matches. Work in source UTF-8 bytes,
// not lowered byte offsets (İ expands, ẞ shrinks), to keep text exact.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn locate(text: &str, needle: &str, hit: usize) -> (usize, Option<(usize, usize)>) {
    if needle.is_empty() {
        return (0, None);
    }
    let (folded, direct_offsets) = folded_for_match(text);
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
        if direct_offsets {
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
    fn folded_match_borrows_unchanged_text_and_preserves_offsets() {
        use std::borrow::Cow;

        let long = "tiếng việt 💡 <&> ".repeat(8192);
        let ascii = "a".repeat(1_048_576);
        for text in [
            "",
            "lowercase + 123",
            "β \u{0301}💡",
            long.as_str(),
            ascii.as_str(),
        ] {
            let (folded, direct) = folded_for_match(text);
            assert!(matches!(&folded, Cow::Borrowed(_)));
            assert!(direct);
            assert_eq!(folded.as_ref(), text);
            assert_eq!(folded.as_ptr(), text.as_ptr());
        }

        let late_change = format!("{}İ ẞ", "unchanged prefix ".repeat(4096));
        for text in [
            "already Folded",
            "Σ ς σ",
            "prefix β İ",
            "A 💡",
            late_change.as_str(),
        ] {
            let (folded, direct) = folded_for_match(text);
            assert!(matches!(&folded, Cow::Owned(_)));
            let expected = fold(text);
            assert_eq!(folded.as_ref(), expected.as_str());
            assert_eq!(direct, text.is_ascii());
        }
        let last = long.rfind('💡').unwrap();
        assert_eq!(
            locate(&long, "💡", 8191),
            (8192, Some((last, last + '💡'.len_utf8())))
        );
    }

    // Reference retained for the optimization test: fully allocate the
    // original fold, collect nonoverlapping match starts, and map each hit
    // back by the original scalar whose lowered bytes overlap the hit.
    fn previous_locate(text: &str, needle: &str, hit: usize) -> (usize, Option<(usize, usize)>) {
        if needle.is_empty() {
            return (0, None);
        }
        let folded = fold(text);
        let starts: Vec<_> = folded.match_indices(needle).map(|(index, _)| index).collect();
        let range = starts.get(hit).and_then(|&start| {
            let end = start + needle.len();
            let mut offset = 0;
            let mut first = None;
            let mut last = None;
            for (index, c) in text.char_indices() {
                let next = offset + c.to_lowercase().map(char::len_utf8).sum::<usize>();
                if offset < end && next > start {
                    first.get_or_insert(index);
                    last = Some(index + c.len_utf8());
                }
                offset = next;
            }
            first.zip(last)
        });
        (starts.len(), range)
    }

    #[test]
    fn borrowed_and_changed_folds_match_previous_literal_find_behavior() {
        for text in [
            "", "aaaaa", "AaAaA", "lowercase ββ 💡", "İ i\u{0307} I",
            "ẞß ςΣσ", "a\u{0301}í Í", "PhIÊN Bản", "💡<x>&\0", "\u{2028}\u{2029}β",
        ] {
            for needle in [
                "", "a", "aa", "A", "β", "ββ", "i", "\u{0307}", "i\u{0307}",
                "İ", "ß", "Σ", "σ", "ς", "💡", "\u{0301}", "phiên bản", ".",
                "<x>", "\0", "\u{2028}", "\u{2029}",
            ] {
                let count = previous_locate(text, needle, 0).0;
                for hit in (0..=count).chain([usize::MAX]) {
                    assert_eq!(
                        locate(text, needle, hit),
                        previous_locate(text, needle, hit),
                        "text={text:?}, needle={needle:?}, hit={hit}"
                    );
                }
            }
        }
    }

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
