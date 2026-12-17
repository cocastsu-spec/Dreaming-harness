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
        Cow::Owned(
            trimmed
                .split_ascii_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        )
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
