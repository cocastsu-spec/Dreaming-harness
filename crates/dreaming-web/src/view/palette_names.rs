//! Distinguish duplicate visible names in the owner-scoped Quick switch.
//! No new host fields: rank follows the existing newest-turn-first order.
use std::{borrow::Cow, collections::BTreeMap};

#[derive(Default)]
struct Group {
    count: usize,
    seen: usize,
}

pub(super) struct Names<'a>(BTreeMap<Cow<'a, str>, Group>);

fn visible(title: &str) -> Cow<'_, str> {
    let trimmed = title.trim_matches(|c: char| c.is_ascii_whitespace());
    if trimmed
        .bytes()
        .any(|b| b.is_ascii_whitespace() && b != b' ')
        || trimmed.as_bytes().windows(2).any(|p| p == b"  ")
    {
        // Measure the joined bytes using borrowed words, then allocate the
        // normalized title once instead of collecting a temporary word list.
        let mut words = trimmed.split_ascii_whitespace();
        let first = words.next().unwrap_or_default();
        let bytes = words
            .clone()
            .fold(first.len(), |n, word| n + 1 + word.len());
        let mut normalized = String::with_capacity(bytes);
        normalized.push_str(first);
        for word in words {
            normalized.push(' ');
            normalized.push_str(word);
        }
        Cow::Owned(normalized)
    } else {
        Cow::Borrowed(trimmed)
    }
}

impl<'a> Names<'a> {
    pub(super) fn collect(names: impl Iterator<Item = &'a str>) -> Self {
        let mut groups = BTreeMap::<_, Group>::new();
        for title in names {
            groups.entry(visible(title)).or_default().count += 1;
        }
        Self(groups)
    }

    pub(super) fn caption(&mut self, title: &str, id: &str, current: bool) -> Option<String> {
        let group = self.0.get_mut(visible(title).as_ref())?;
        if group.count < 2 {
            return None;
        }
        group.seen += 1;
        let mut caption = if current {
            "Current chat".into()
        } else if group.seen == 1 {
            "Most recent turn".into()
        } else {
            format!("Earlier chat {}", group.seen)
        };
        // A partial display reference, never a credential or a routing key.
        // Keep readable positional context even if references share a prefix.
        // Do not expose arbitrary/legacy IDs in the caption.
        if id.len() == 64
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            caption.push_str(" · Ref ");
            caption.push_str(&id[..8]);
        }
        Some(caption)
    }
}

#[cfg(test)]
mod tests {
    use super::*;


    // Retain the former collection/join as the exact semantic oracle.
    fn joined_reference(title: &str) -> Cow<'_, str> {
        let trimmed = title.trim_matches(|c: char| c.is_ascii_whitespace());
        if trimmed
            .bytes()
            .any(|b| b.is_ascii_whitespace() && b != b' ')
            || trimmed.as_bytes().windows(2).any(|p| p == b"  ")
        {
            Cow::Owned(trimmed.split_ascii_whitespace().collect::<Vec<_>>().join(" "))
        } else {
            Cow::Borrowed(trimmed)
        }
    }

    #[test]
    fn measured_whitespace_join_matches_previous_titles_and_cow_path() {
        let long = "  β\t🦀  title\r\n".repeat(4096);
        for title in [
            "",
            " \t\r\n",
            "One",
            "  One  ",
            "Two words",
            "Two  words",
            "a\tb\nc\rd\x0ce",
            "a\x0bb",
            "\u{a0}T3\u{2003}code\u{a0}",
            "  β  🦀\t café\u{301}  ",
            long.as_str(),
        ] {
            let actual = visible(title);
            let previous = joined_reference(title);
            assert_eq!(actual.as_ref(), previous.as_ref());
            assert_eq!(actual.len(), previous.len());
            assert_eq!(
                matches!(&actual, Cow::Borrowed(_)),
                matches!(&previous, Cow::Borrowed(_))
            );
        }
    }

    #[test]
    fn normalized_space_variants_keep_duplicate_order_and_non_ascii_separation() {
        let mut names = Names::collect(
            ["  α  β ", "α\tβ", "α β", "α\u{a0}β"].into_iter(),
        );
        assert_eq!(
            names.caption("α  β", "unvalidated", false).as_deref(),
            Some("Most recent turn")
        );
        assert_eq!(
            names.caption("α\tβ", "unvalidated", true).as_deref(),
            Some("Current chat")
        );
        assert_eq!(
            names.caption("α β", "unvalidated", false).as_deref(),
            Some("Earlier chat 3")
        );
        assert_eq!(names.caption("α\u{a0}β", "unvalidated", false), None);
    }

    #[test]
    fn only_duplicate_rendered_names_have_context_even_with_ref_collision() {
        let fake = "1234abcd".repeat(8);
        let other = format!("1234abcd{}", "c".repeat(56));
        let mut names =
            Names::collect(["One", "Demo  title", "Demo title", "Demo\ttitle"].into_iter());
        assert_eq!(names.caption("One", &fake, false), None);
        let recent = names.caption("Demo  title", &fake, false).unwrap();
        let current = names.caption("Demo title", &other, true).unwrap();
        let earlier = names
            .caption("Demo\ttitle", "unvalidated private id", false)
            .unwrap();
        assert_eq!(recent, "Most recent turn · Ref 1234abcd");
        assert_eq!(current, "Current chat · Ref 1234abcd");
        assert_eq!(earlier, "Earlier chat 3");
    }
}
