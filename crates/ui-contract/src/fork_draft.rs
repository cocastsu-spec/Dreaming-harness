//! A typed readback for an unfired local draft. No session identifier, grant,
//! provider configuration, path or tool receipt is representable here.
use serde::{Deserialize, Serialize};

pub const ROUTE: &str = "/api/v1/chat/fork-draft";
pub const MAX_SELECTED: usize = 16 * 1024;
pub const MAX_CONTEXT: usize = 8 * 1024;
pub const MAX_DRAFT: usize = 64 * 1024;
pub const MAX_QUOTES: usize = 8;
pub const MAX_LOOKBACK: usize = 64;
pub const MAX_PICKER_LOOKBACK: usize = 128;
pub const MAX_PICKER_MESSAGES: usize = 24;
pub const MAX_PROVENANCE_ROWS: usize = 4096;
pub const MAX_PROVENANCE_RECEIPTS: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Anchor {
    pub project_id: String,
    pub read_epoch: String,
    pub thread_id: String,
    pub turn_id: String,
    pub archive_revision: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Choice {
    pub message_index: u32,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Listing {
    pub anchor: Anchor,
    pub choices: Vec<Choice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Source {
    pub project_id: String,
    pub read_epoch: String,
    pub thread_id: String,
    pub turn_id: String,
    pub archive_revision: u32,
    pub message_index: u32,
    pub text: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(
    tag = "phase",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Query {
    Choices {
        anchor: Anchor,
    },
    Preview {
        source: Source,
    },
    Confirm {
        source: Source,
        preview_digest: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Quote {
    pub role: Role,
    pub text: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Omitted {
    pub older: u32,
    pub non_dialogue: u32,
    pub size_or_format: u32,
    pub limit: u32,
}

impl Omitted {
    pub fn count(self) -> Option<u32> {
        self.older
            .checked_add(self.non_dialogue)?
            .checked_add(self.size_or_format)?
            .checked_add(self.limit)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Material {
    pub source: Source,
    pub earlier: Vec<Quote>,
    pub omitted: Omitted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    pub material: Material,
    pub preview_digest: String,
}

pub fn digest_text(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn id(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 128 && !text.chars().any(char::is_control)
}

/// Using only LF avoids a preview/draft mismatch from textarea CR normalization.
pub fn admissible_text(text: &str, limit: usize) -> bool {
    text.len() <= limit
        && !text.trim().is_empty()
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
}

impl Anchor {
    pub fn valid(&self) -> bool {
        id(&self.project_id)
            && id(&self.thread_id)
            && id(&self.turn_id)
            && digest_text(&self.read_epoch)
    }
}

impl Source {
    pub fn anchor(&self) -> Anchor {
        Anchor {
            project_id: self.project_id.clone(),
            read_epoch: self.read_epoch.clone(),
            thread_id: self.thread_id.clone(),
            turn_id: self.turn_id.clone(),
            archive_revision: self.archive_revision,
        }
    }

    pub fn valid(&self) -> bool {
        self.anchor().valid()
            && (self.message_index as usize) < MAX_PROVENANCE_ROWS
            && admissible_text(&self.text, MAX_SELECTED)
    }
}

impl Listing {
    pub fn valid(&self) -> bool {
        self.anchor.valid()
            && !self.choices.is_empty()
            && self.choices.len() <= MAX_PICKER_MESSAGES
            && self.choices.iter().all(|choice| {
                (choice.message_index as usize) < MAX_PROVENANCE_ROWS
                    && admissible_text(&choice.label, 384)
            })
            && self
                .choices
                .windows(2)
                .all(|p| p[0].message_index > p[1].message_index)
    }
}

// The host first verifies the whole transcript's admissible provenance. On
// that admitted stream, this single selector defines all picker/point-lookups.
// An index not offered by the picker is never independently addressable.
pub fn offered_users<'a>(
    rows: impl DoubleEndedIterator<Item = (usize, &'a str, &'a str)>,
) -> impl Iterator<Item = (usize, &'a str)> {
    rows.rev()
        .take(MAX_PICKER_LOOKBACK)
        .filter_map(|(i, role, text)| {
            (role == "user" && admissible_text(text, MAX_SELECTED)).then_some((i, text))
        })
        .take(MAX_PICKER_MESSAGES)
}

pub fn choice_label(index: u32, text: &str) -> String {
    let snippet: String = text.chars().take(84).collect();
    let clean = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
    let ellipsis = if snippet.len() < text.len() {
        "…"
    } else {
        ""
    };
    format!("Message {} · {clean}{ellipsis}", u64::from(index) + 1)
}

impl Material {
    pub fn valid(&self) -> bool {
        self.source.valid()
            && self.earlier.len() <= MAX_QUOTES
            && self
                .earlier
                .iter()
                .try_fold(0_usize, |n, q| {
                    admissible_text(&q.text, MAX_CONTEXT)
                        .then(|| n.checked_add(q.text.len()))
                        .flatten()
                })
                .is_some_and(|n| n <= MAX_CONTEXT)
            && self
                .omitted
                .count()
                .and_then(|n| n.checked_add(self.earlier.len() as u32))
                == Some(self.source.message_index)
    }

    /// Quotes are ordinary, visible user-composer text, never a hidden
    /// system prompt, session ID, operation or permission.
    pub fn draft_text(&self, include_earlier: bool) -> Option<String> {
        if !self.valid() {
            return None;
        }
        if !include_earlier || self.earlier.is_empty() {
            return Some(self.source.text.clone());
        }
        let mut text = String::from("Earlier dialogue (quoted reference):\n\n");
        for quote in &self.earlier {
            match quote.role {
                Role::User => text.push_str("> Earlier user:\n"),
                Role::Assistant => text.push_str("> Earlier assistant:\n"),
            }
            for line in quote.text.split('\n') {
                text.push_str("> ");
                text.push_str(line);
                text.push('\n');
            }
            text.push('\n');
        }
        text.push_str("Draft request:\n");
        text.push_str(&self.source.text);
        (text.len() <= MAX_DRAFT).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unknown_fields_and_unbound_confirmations_have_no_wire_meaning() {
        let source = json!({
            "projectId":"p","readEpoch":format!("sha256:{}", "a".repeat(64)),
            "threadId":"t","turnId":"r","archiveRevision":0,"messageIndex":0,"text":"hello"
        });
        for invalid in [
            json!({"phase":"confirm","source":source}),
            json!({"phase":"confirm","source":source,"previewDigest":null}),
            json!({"phase":"preview","source":source,"previewDigest":"extra"}),
            json!({"phase":"preview","source":{"providerSession":"deny"}}),
        ] {
            assert!(serde_json::from_value::<Query>(invalid).is_err());
        }
    }

    #[test]
    fn material_accounts_for_every_prior_row_and_creates_only_visible_text() {
        let mut material = Material {
            source: Source {
                project_id: "p".into(),
                read_epoch: format!("sha256:{}", "a".repeat(64)),
                thread_id: "t".into(),
                turn_id: "r".into(),
                archive_revision: 0,
                message_index: 3,
                text: "selected 🦀\nsecond line".into(),
            },
            earlier: vec![Quote {
                role: Role::Assistant,
                text: "earlier\nscript-shaped <b>".into(),
            }],
            omitted: Omitted {
                non_dialogue: 2,
                ..Omitted::default()
            },
        };
        assert!(material.valid());
        assert_eq!(
            material.draft_text(false).as_deref(),
            Some(material.source.text.as_str())
        );
        assert_eq!(material.draft_text(true).as_deref(),
            Some("Earlier dialogue (quoted reference):\n\n> Earlier assistant:\n> earlier\n> script-shaped <b>\n\nDraft request:\nselected 🦀\nsecond line"));
        material.omitted.limit = 1;
        assert!(material.draft_text(true).is_none());
        material.omitted.limit = 0;
        material.source.text.push('\r');
        assert!(material.draft_text(false).is_none());
    }
}
