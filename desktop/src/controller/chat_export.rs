//! Private native selected-view adapter, not an export action or save grant.
//! A real menu/window/dialog caller is deliberately absent in Stage B.
use super::{chat_export_text as text, Controller};
use crate::local::Desktop;
use dreaming_providers::Provider;
use dreaming_server::embedded::{
    chat_export::{ExportIdentity, ExportProposal, ExportRole, ExportRow, VerifiedChatExport},
    Embedded,
};
use std::{path::{Path, PathBuf}, sync::{Arc, Weak}};

pub(super) const PULL: &str = include_str!("../shell/chat_export/pull.js");
const FRAME_CAP: usize = 512 * 1024;
const POSITIVE_BYTES: usize = 64 * 1024;

#[derive(Clone, PartialEq, Eq)]
struct View {
    uuid: String,
    pairing: u32,
    navigation: u32,
}

struct Input {
    view: View,
    proposal: ExportProposal,
    raw_count: usize,
}

#[derive(PartialEq, Eq)]
struct Stamp {
    view: View,
    identity: ExportIdentity,
    read_epoch: String,
    raw_count: usize,
    positive_count: usize,
}

impl Input {
    fn stamp(&self) -> Stamp {
        // Every native pull independently requires a current renderer GET.
        // Benign focus refresh may mint a different local GET sequence.
        // Retain just view/selection/host epoch/count, not duplicate raw
        // transcript; Stage A independently revalidates all literal rows
        // against the retained positive host proof and full custody.
        Stamp {
            view:self.view.clone(),identity:self.proposal.identity.clone(),
            read_epoch:self.proposal.read_epoch.clone(),raw_count:self.raw_count,
            positive_count:self.proposal.rows.len(),
        }
    }
}

fn hex_id(id: &str) -> bool {
    id.len()==64 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn digest(value: &str) -> bool { value.strip_prefix("sha256:").is_some_and(hex_id) }

fn uuid(s: &str) -> bool {
    s.len()==36 && s.bytes().enumerate().all(|(i,b)| match i {
        8|13|18|23 => b==b'-',14=>b==b'4',19=>matches!(b,b'8'|b'9'|b'a'|b'b'),
        _=>b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
    })
}

fn decimal<T: std::str::FromStr + ToString>(raw: &str) -> Option<T> {
    if raw.is_empty() || raw.len()>20 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value:T=raw.parse().ok()?;
    (value.to_string()==raw).then_some(value)
}

fn body_ok(value: &str) -> bool {
    !value.chars().any(|c|
        (c.is_control() && !matches!(c,'\t'|'\n'))
        || matches!(c,'\u{061c}'|'\u{200e}'..='\u{200f}'|'\u{2028}'..='\u{202e}'
            |'\u{2066}'..='\u{2069}'|'\u{feff}'))
}

fn parse(raw: &str) -> Option<Input> {
    if raw.len()>FRAME_CAP { return None; }
    // Closed tuple, no fields for path, authority, hidden roles or grants.
    // Do not deserialize host proof or formatter's positive owner witness.
    type Frame = (String,String,String,String,String,String,String,String,String,String,String,String,Vec<[String;2]>);
    let (tag,id,pair,nav,project,revision,thread,turn,archive,epoch,count,positives,rows):Frame =
        serde_json::from_str(raw).ok()?;
    if tag!="dreaming-chat-export-v1" || !uuid(&id) || !digest(&project)
        || !hex_id(&thread) || !hex_id(&turn) || !digest(&epoch) {
        return None;
    }
    let raw_count:usize=decimal(&count)?;
    let positive:usize=decimal(&positives)?;
    if raw_count==0 || raw_count>4096 || positive==0 || positive>512
        || positive>raw_count || rows.len()!=positive {
        return None;
    }
    let mut bytes=0usize;
    let mut accepted=Vec::with_capacity(positive);
    for [role,text] in rows {
        let role=match role.as_str() {
            "user"=>ExportRole::User,
            "assistant"=>ExportRole::Assistant,
            _=>return None,
        };
        bytes=bytes.checked_add(text.len())?;
        if bytes>POSITIVE_BYTES || !body_ok(&text) { return None; }
        accepted.push(ExportRow {role,text});
    }
    Some(Input {
        view:View {uuid:id,pairing:decimal(&pair)?,navigation:decimal(&nav)?},
        proposal:ExportProposal {
            identity:ExportIdentity {
                project_id:project,thread_id:thread,turn_id:turn,
                workspace_revision:decimal(&revision)?,archive_revision:decimal(&archive)?,
            },
            read_epoch:epoch,rows:accepted,
        },
        raw_count,
    })
}

// Move-only, external project and live exact host. A path spelling cannot
// recreate a retired host. No renderer input constructs this handle.
pub(super) struct Open {
    project: PathBuf,
    host: Weak<Embedded>,
}
impl Open {
    pub(super) fn project(&self) -> &Path { &self.project }
    fn current(&self, desktop: &Desktop) -> Option<Arc<Embedded>> {
        let host=desktop.current()?;
        (Weak::ptr_eq(&self.host,&Arc::downgrade(&host)) &&
            desktop.status_target()?.project()==self.project).then_some(host)
    }
}

pub(super) struct Preview {
    open: Open,
    stamp: Stamp,
    proof: VerifiedChatExport,
    body: text::ExportText,
}
impl Preview {
    pub(super) fn project(&self) -> &Path { self.open.project() }
    pub(super) fn title(&self) -> Option<&str> { self.proof.title() }
    pub(super) fn body(&self) -> &text::ExportText { &self.body }
}

fn format(proof: &VerifiedChatExport) -> Option<text::ExportText> {
    let id=proof.identity();
    let identity=text::Identity {
        project:&id.project_id,thread:&id.thread_id,turn:&id.turn_id,
        workspace_revision:id.workspace_revision,archive_revision:id.archive_revision,
    };
    // The nonserde move-only host proof is the *only* source of a positive
    // owner_history. Never pass a renderer bool or reconstruct a proof.
    let view=text::Readback {
        selected:identity,observed:identity,identity_matches:1,native_owner:true,fresh:true,
        owner_history:text::OwnerHistory::VerifiedDirectOwnerOnly(identity),
        provider:match proof.provider() { Provider::Codex=>"codex",Provider::Claude=>"claude" },
        mode:proof.mode(),status:proof.status(),profile_bound:false,supervisor_bound:false,
        cockpit_bound:false,archived:false,stopping:false,pending_approval:false,active_turn:false,
    };
    let rows:Vec<_>=proof.rows().iter().map(|r|text::Row {role:r.role.as_str(),text:&r.text}).collect();
    text::prepare(view,&rows).ok()
}

impl Controller {
    pub(super) fn open_chat_export(&self) -> Option<Open> {
        let guard=self.owner.try_write().ok()?;
        let desktop=guard.as_ref()?;
        let project=desktop.status_target()?.project().to_owned();
        let host=desktop.current()?;
        Some(Open {project,host:Arc::downgrade(&host)})
    }

    // Invoke on a future bounded native worker, never a renderer call.
    pub(super) fn prepare_chat_export(&self,open:Open,raw:&str) -> Option<Preview> {
        let input=parse(raw)?;
        let guard=self.owner.try_write().ok()?;
        let host=open.current(guard.as_ref()?)?;
        let proof=host.prepare_chat_export(&input.proposal).ok()?;
        let body=format(&proof)?;
        Some(Preview {open,stamp:input.stamp(),proof,body})
    }

    // Require independently fresh current-view advisory and host readback
    // again. False means no further action; no retry or file operation here.
    pub(super) fn revalidate_chat_export(&self,preview:&Preview,raw:&str) -> bool {
        let Some(input)=parse(raw) else {return false;};
        if input.stamp()!=preview.stamp {return false;}
        let Ok(guard)=self.owner.try_write() else {return false;};
        let Some(host)=guard.as_ref().and_then(|d|preview.open.current(d)) else {return false;};
        let Ok(proof)=host.revalidate_chat_export(&preview.proof,&input.proposal) else {return false;};
        format(&proof).is_some_and(|current|current==preview.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json,Value};

    const UUID:&str="03137a55-0d50-4b22-9a11-4ed710ab5bc9";
    fn sample()->Value {json!(["dreaming-chat-export-v1",UUID,"1","2",format!("sha256:{}","a".repeat(64)),
        u64::MAX.to_string(),"b".repeat(64),"c".repeat(64),u32::MAX.to_string(),
        format!("sha256:{}","d".repeat(64)),"3","2",[["user","Tiếng Việt\n🤖"],["assistant","  lời đáp  "]]])}
    fn input(v:&Value)->Option<Input> {parse(&v.to_string())}
    #[test]
    fn strict_native_tuple_and_unicode_decimal() {
        let i=input(&sample()).unwrap();
        assert_eq!(i.proposal.identity.workspace_revision,u64::MAX);
        assert_eq!(i.proposal.identity.archive_revision,u32::MAX);
        assert_eq!(i.proposal.rows[0].text,"Tiếng Việt\n🤖");
        assert_eq!(i.proposal.rows[1].text,"  lời đáp  ");
        assert_eq!(i.raw_count,3);
    }
    #[test]
    fn malformed_wrong_type_extra_scope_and_overflow_reject() {
        for (index,val) in [(0,json!("v2")),(1,json!("wrong uuid")),(2,json!(1)),(2,json!("4294967296")),
            (3,json!("02")),(4,json!("path")),(5,json!("18446744073709551616")),(6,json!("A".repeat(64))),
            (7,json!("")),(8,json!("-1")),(9,json!("old")),(10,json!("4097")),(11,json!("513")),
            (11,json!("0")),(11,json!("1")),(12,json!([["user","x","extra"]]))] {
            let mut v=sample();v[index]=val;assert!(input(&v).is_none());
        }
        let mut v=sample();v.as_array_mut().unwrap().push(json!({"nativeOwner":true,"path":"C:"}));
        assert!(input(&v).is_none());v.as_array_mut().unwrap().pop();v.as_array_mut().unwrap().pop();
        assert!(input(&v).is_none());
        assert!(parse(&" ".repeat(FRAME_CAP+1)).is_none());
        assert!(parse(r#"{"nativeOwner":true}"#).is_none());
    }
    #[test]
    fn reject_hidden_and_unsupported_body_without_truncation() {
        for role in ["tool","peer","context","system","unknown"] {
            let mut v=sample();v[12][0][0]=json!(role);assert!(input(&v).is_none());
        }
        for invalid in ["\r","\0","\u{202e}","\u{feff}"] {
            let mut v=sample();v[12][0][1]=json!(invalid);assert!(input(&v).is_none());
        }
        let mut v=sample();v[12][0][1]=json!("x".repeat(POSITIVE_BYTES));v[12][1][1]=json!("");
        assert!(input(&v).is_some());v[12][1][1]=json!("x");assert!(input(&v).is_none());
    }
    #[test]
    fn same_view_benign_new_get_but_not_new_uuid_navigation_or_host_epoch() {
        let a=input(&sample()).unwrap().stamp();
        // The protocol contains no local GET sequence: every new advisory
        // must be separately clean, but identical view bytes can revalidate.
        assert!(input(&sample()).unwrap().stamp()==a);
        for (index,val) in [(1,json!("13137a55-0d50-4b22-9a11-4ed710ab5bc9")),
            (2,json!("2")),(3,json!("3")),(5,json!("5")),(6,json!("e".repeat(64))),
            (7,json!("f".repeat(64))),(8,json!("0")),(9,json!(format!("sha256:{}","e".repeat(64)))),
            (10,json!("4"))] {
            let mut v=sample();v[index]=val;assert!(input(&v).unwrap().stamp()!=a);
        }
        // The non-authoritative stamp intentionally does not retain bodies.
        // Same counts/order metadata cannot authorize changed rows; the
        // required host revalidation independently compares them to custody.
        let original=input(&sample()).unwrap().proposal;
        let mut v=sample();v[12].as_array_mut().unwrap().reverse();
        let reordered=input(&v).unwrap();assert!(reordered.stamp()==a);assert!(reordered.proposal.rows!=original.rows);
        let mut v=sample();v[12][0][1]=json!("changed");
        let changed=input(&v).unwrap();assert!(changed.stamp()==a);assert!(changed.proposal.rows!=original.rows);
    }
    #[tokio::test]
    async fn home_busy_and_switch_back_retire_native_open() {
        let tmp=tempfile::tempdir().unwrap();
        let a=tmp.path().join("A");let b=tmp.path().join("B");
        std::fs::create_dir(&a).unwrap();std::fs::create_dir(&b).unwrap();
        let c=Controller::new(tmp.path().join("App"));
        *c.owner.try_write().unwrap()=Some(Desktop::new(&c.root).unwrap());
        assert!(c.open_chat_export().is_none());
        assert!(c.select(Some(a.clone())));
        let old=c.open_chat_export().unwrap();
        { let _busy=c.owner.try_write().unwrap();assert!(c.open_chat_export().is_none()); }
        assert!(c.select(Some(b)));assert!(c.select(Some(a)));
        let guard=c.owner.try_read().unwrap();assert!(old.current(guard.as_ref().unwrap()).is_none());drop(guard);
        let current=c.open_chat_export().unwrap();
        // An exact-shape synthetic proposal alone cannot mint host proof.
        assert!(c.prepare_chat_export(current,&sample().to_string()).is_none());
    }
}
