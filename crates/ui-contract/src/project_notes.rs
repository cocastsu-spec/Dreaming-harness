//! Private desktop project notes presentation only. No persisted Stamp,
//! physical-root digest, owner key, native credential, provider or grant.
use serde::{Deserialize, Serialize};

pub const ROUTE: &str = "/api/v1/project-notes";
pub const MAX_LIVE: usize = 128;
pub const MAX_BODY_BYTES: usize = 4096;
pub const MAX_PREVIEW_BYTES: usize = 256;
pub const MAX_REQUEST_BYTES: usize = 32 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 256 * 1024;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag="operation", rename_all="camelCase", rename_all_fields="camelCase", deny_unknown_fields)]
pub enum Query {
    List {
        project_id: String,
        expected_revision: String,
    },
    Read {
        project_id: String,
        expected_revision: String,
        ticket: String,
        note_id: String,
    },
    Save {
        project_id: String,
        expected_revision: String,
        ticket: String,
        body: String,
    },
    Withdraw {
        project_id: String,
        expected_revision: String,
        ticket: String,
        note_id: String,
    },
}

impl Query {
    pub fn project_id(&self) -> &str {
        match self {
            Self::List { project_id, .. } | Self::Read { project_id, .. }
            | Self::Save { project_id, .. } | Self::Withdraw { project_id, .. } => project_id,
        }
    }

    pub fn expected_revision(&self) -> &str {
        match self {
            Self::List { expected_revision, .. } | Self::Read { expected_revision, .. }
            | Self::Save { expected_revision, .. } | Self::Withdraw { expected_revision, .. } => expected_revision,
        }
    }

    pub fn valid(&self) -> bool {
        valid_project_id(self.project_id())
            && parse_workspace_revision(self.expected_revision()).is_some()
            && match self {
                Self::List { .. } => true,
                Self::Read { ticket, note_id, .. } | Self::Withdraw { ticket, note_id, .. } =>
                    valid_ticket(ticket) && valid_note_id(note_id),
                Self::Save { ticket, body, .. } => valid_ticket(ticket) && valid_body(body),
            }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="camelCase", deny_unknown_fields)]
pub struct Summary {
    pub id: String,
    pub preview: String,
    pub body_bytes: usize,
    pub preview_truncated: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provenance {
    #[serde(rename="owner-statement")]
    OwnerStatement,
}

/// Read may retain the exact presented ticket. Mutation echoes the consumed
/// ticket only: it is never a new actionable ticket. An explicit List is
/// required before another read/write. Revisions are canonical decimal
/// strings, not floating-point JS values and not independent authorization.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag="operation", rename_all="camelCase", rename_all_fields="camelCase", deny_unknown_fields)]
pub enum Reply {
    List {
        project_id: String,
        revision: String,
        note_revision: String,
        ticket: String,
        notes: Vec<Summary>,
    },
    Read {
        project_id: String,
        revision: String,
        note_revision: String,
        ticket: String,
        note_id: String,
        body: String,
        provenance: Provenance,
    },
    Save {
        project_id: String,
        revision: String,
        note_revision: String,
        ticket: String,
        note_id: String,
    },
    Withdraw {
        project_id: String,
        revision: String,
        note_revision: String,
        ticket: String,
        note_id: String,
    },
}

fn lower_hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit() || matches!(b,b'a'..=b'f'))
}

pub fn valid_project_id(s: &str) -> bool {
    s.len() == 71 && s.strip_prefix("sha256:").is_some_and(|v| lower_hex(v,64))
}

pub fn valid_ticket(s: &str) -> bool {
    lower_hex(s,64)
}

pub fn valid_note_id(s: &str) -> bool {
    if s.len() != 87 { return false; }
    s.strip_prefix("pn-v1-").and_then(|suffix| suffix.split_once('-'))
        .is_some_and(|(ordinal,digest)| {
            lower_hex(ordinal,16) && lower_hex(digest,64)
                && i64::from_str_radix(ordinal,16).is_ok_and(|n| n>0)
        })
}

pub fn parse_workspace_revision(s: &str) -> Option<u64> {
    if s.is_empty() || s.len() > 20 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n=s.parse::<u64>().ok()?;
    (s==n.to_string()).then_some(n)
}

pub fn parse_note_revision(s: &str) -> Option<i64> {
    i64::try_from(parse_workspace_revision(s)?).ok()
}

/// Mirrors the Store's supported presentation domain. The Store is still
/// the authoritative validator; a renderer check never grants access.
pub fn valid_body(s: &str) -> bool {
    s.len() <= MAX_BODY_BYTES && !s.trim().is_empty()
        && !s.chars().any(|c| {
            (c.is_control() && !matches!(c,'\n' | '\t'))
                || matches!(c,'\u{061c}' | '\u{200e}' | '\u{200f}'
                    | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn notes_wire_has_only_the_closed_operation_fields_and_exact_receipts() {
        let project=format!("sha256:{}","a".repeat(64));
        let ticket="b".repeat(64);
        let id=format!("pn-v1-0000000000000001-{}","c".repeat(64));
        let list=json!({"operation":"list","projectId":project,"expectedRevision":"0"});
        let read=json!({"operation":"read","projectId":project,"expectedRevision":"0","ticket":ticket,"noteId":id});
        let save=json!({"operation":"save","projectId":project,"expectedRevision":"0","ticket":ticket,"body":"  Tiếng Việt 🧪\n"});
        let withdraw=json!({"operation":"withdraw","projectId":project,"expectedRevision":"0","ticket":ticket,"noteId":id});
        for value in [list.clone(),read.clone(),save.clone(),withdraw.clone()] {
            let q:Query=serde_json::from_value(value.clone()).unwrap();
            assert!(q.valid());
            assert_eq!(serde_json::to_value(q).unwrap(),value);
        }
        for (mut value,key,new_value) in [
            (list.clone(),"ticket",json!(ticket)),
            (read.clone(),"scope",json!("foreign")),
            (save.clone(),"noteId",json!(id)),
            (withdraw.clone(),"body",json!("unexpected")),
            (list.clone(),"expectedRevision",json!(0)),
            (read.clone(),"ticket",serde_json::Value::Null),
        ] {
            value[key]=new_value;
            assert!(serde_json::from_value::<Query>(value).is_err());
        }
        let read_reply=json!({"operation":"read","projectId":project,"revision":"0","noteRevision":"1",
            "ticket":ticket,"noteId":id,"body":"exact note","provenance":"owner-statement"});
        let reply:Reply=serde_json::from_value(read_reply.clone()).unwrap();
        assert!(matches!(&reply,Reply::Read {provenance:Provenance::OwnerStatement,..}));
        assert_eq!(serde_json::to_value(reply).unwrap(),read_reply);
        let mut mutation=json!({"operation":"save","projectId":project,"revision":"0","noteRevision":"2",
            "ticket":ticket,"noteId":id});
        assert!(matches!(serde_json::from_value::<Reply>(mutation.clone()).unwrap(),Reply::Save {..}));
        mutation["stamp"]=json!("must not cross the wire");
        assert!(serde_json::from_value::<Reply>(mutation).is_err());
    }

    #[test]
    fn notes_wire_validates_exact_decimal_and_literal_text_without_numeric_coercion() {
        assert_eq!(parse_workspace_revision("0"),Some(0));
        assert_eq!(parse_workspace_revision("18446744073709551615"),Some(u64::MAX));
        assert_eq!(parse_note_revision("9223372036854775807"),Some(i64::MAX));
        for s in ["","00","01","-1","+1","1.0","1e0"," 1","18446744073709551616"] {
            assert!(parse_workspace_revision(s).is_none());
        }
        assert!(parse_note_revision("9223372036854775808").is_none());
        let exact=format!("{}x","ệ".repeat(1365));
        assert_eq!(exact.len(),MAX_BODY_BYTES);
        assert!(valid_body(&exact));
        assert!(!valid_body(&format!("{exact}x")));
        assert!(valid_body("  Tiếng Việt\t\n🧪  "));
        for s in [""," \t\n","a\0b","a\u{202e}b","a\rb"] {
            assert!(!valid_body(s));
        }
        assert!(!valid_ticket(&"A".repeat(64)));
        assert!(!valid_note_id(&format!("pn-v1-0000000000000000-{}","b".repeat(64))));
        assert!(valid_note_id(&format!("pn-v1-7fffffffffffffff-{}","b".repeat(64))));
    }
}
