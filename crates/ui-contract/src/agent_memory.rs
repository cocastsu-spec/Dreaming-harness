//! Closed private desktop owner-memory management wire, not a provider
//! context or recall API. No raw Store Stamp, physical identity, private
//! transport session/tip, credential, grant or recipient is representable.
use crate::agent_enrollment::{Identity,Selection};
use serde::{de::{MapAccess,Visitor,value::MapAccessDeserializer},Deserialize,Deserializer,Serialize};
use std::fmt;

pub use crate::agent_enrollment::{parse_workspace_revision,valid_project_id};
pub const ROUTE:&str="/api/v1/agent-memory";
pub const MAX_REQUEST_BYTES:usize=32*1024;
pub const MAX_RESPONSE_BYTES:usize=256*1024;
pub const MAX_LIVE:usize=128;
pub const MAX_BODY_BYTES:usize=4096;
pub const MAX_PREVIEW_BYTES:usize=256;

fn lower_hex(value:&str,n:usize)->bool {
    value.len()==n && value.bytes().all(|b|b.is_ascii_digit() || matches!(b,b'a'..=b'f'))
}
pub fn valid_manage_ticket(value:&str)->bool {
    value.len()==73 && value.strip_prefix("amt-v1-m-").is_some_and(|v|lower_hex(v,64))
}
pub fn valid_revoke_ticket(value:&str)->bool {
    value.len()==73 && value.strip_prefix("amt-v1-r-").is_some_and(|v|lower_hex(v,64))
}
pub fn parse_memory_revision(value:&str)->Option<i64> {
    i64::try_from(parse_workspace_revision(value)?).ok()
}
pub fn note_ordinals(value:&str)->Option<(i64,i64)> {
    if value.len()!=104 {return None;}
    let (epoch,rest)=value.strip_prefix("am-v1-")?.split_once('-')?;
    let (ordinal,digest)=rest.split_once('-')?;
    if !lower_hex(epoch,16) || !lower_hex(ordinal,16) || !lower_hex(digest,64) {return None;}
    let e=i64::from_str_radix(epoch,16).ok()?;
    let n=i64::from_str_radix(ordinal,16).ok()?;
    (e>0 && e%2==1 && e.checked_add(1).is_some() && n>0).then_some((e,n))
}
fn valid_note_id(value:&str,identity:&Identity)->bool {
    note_ordinals(value).is_some_and(|(e,_)|identity.epoch()==Some(e))
}
fn supported_char(c:char)->bool {
    !((c.is_control() && !matches!(c,'\n'|'\t'))
        || matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'
            |'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
pub fn valid_body(body:&str)->bool {
    body.len()<=MAX_BODY_BYTES && !body.trim().is_empty() && body.chars().all(supported_char)
}
fn valid_counts(revision:i64,count:usize)->bool {
    revision>=0 && count<=MAX_LIVE && revision>=count as i64
        && revision%2==(count%2) as i64 && revision.checked_add(count as i64).is_some()
}
fn can_fit_save(revision:i64,count:usize)->bool {
    revision.checked_add(1).zip(count.checked_add(1))
        .is_some_and(|(revision,count)|valid_counts(revision,count))
}

#[derive(Clone,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Summary {
    pub id:String,
    pub preview:String,
    pub body_bytes:usize,
    pub preview_truncated:bool,
}
impl<'de> Deserialize<'de> for Summary {
    fn deserialize<D:Deserializer<'de>>(deserializer:D)->Result<Self,D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all="camelCase",deny_unknown_fields)]
        struct Fields {id:String,preview:String,body_bytes:usize,preview_truncated:bool}
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value=Summary;
            fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {
                f.write_str("a closed private memory summary object")
            }
            fn visit_map<A:MapAccess<'de>>(self,map:A)->Result<Summary,A::Error> {
                let f=Fields::deserialize(MapAccessDeserializer::new(map))?;
                Ok(Summary{id:f.id,preview:f.preview,body_bytes:f.body_bytes,preview_truncated:f.preview_truncated})
            }
        }
        deserializer.deserialize_map(Object)
    }
}

#[derive(Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
pub enum Provenance {
    #[serde(rename="owner-statement")]
    OwnerStatement,
}

#[derive(Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="operation",rename_all="camelCase",rename_all_fields="camelCase",deny_unknown_fields)]
pub enum Query {
    List{project_id:String,expected_revision:String,enrollment:Identity,selection:Option<Selection>},
    Read{project_id:String,expected_revision:String,enrollment:Identity,ticket:String,note_id:String},
    Save{project_id:String,expected_revision:String,enrollment:Identity,ticket:String,selection:Selection,body:String},
    Withdraw{project_id:String,expected_revision:String,enrollment:Identity,ticket:String,note_id:String},
    PrepareRevoke{project_id:String,expected_revision:String,enrollment:Identity,ticket:String},
    RevokeWithMemory{project_id:String,expected_revision:String,enrollment:Identity,ticket:String,confirmed_live_count:usize},
}
impl Query {
    pub fn project_id(&self)->&str {
        match self {
            Self::List{project_id,..}|Self::Read{project_id,..}|Self::Save{project_id,..}
            |Self::Withdraw{project_id,..}|Self::PrepareRevoke{project_id,..}
            |Self::RevokeWithMemory{project_id,..}=>project_id,
        }
    }
    pub fn expected_revision(&self)->&str {
        match self {
            Self::List{expected_revision,..}|Self::Read{expected_revision,..}|Self::Save{expected_revision,..}
            |Self::Withdraw{expected_revision,..}|Self::PrepareRevoke{expected_revision,..}
            |Self::RevokeWithMemory{expected_revision,..}=>expected_revision,
        }
    }
    pub fn enrollment(&self)->&Identity {
        match self {
            Self::List{enrollment,..}|Self::Read{enrollment,..}|Self::Save{enrollment,..}
            |Self::Withdraw{enrollment,..}|Self::PrepareRevoke{enrollment,..}
            |Self::RevokeWithMemory{enrollment,..}=>enrollment,
        }
    }
    pub fn valid(&self)->bool {
        valid_project_id(self.project_id()) && parse_workspace_revision(self.expected_revision()).is_some()
            && self.enrollment().epoch().is_some() && match self {
                Self::List{selection,..}=>selection.as_ref().is_none_or(Selection::valid),
                Self::Read{ticket,note_id,enrollment,..}|Self::Withdraw{ticket,note_id,enrollment,..}=>
                    valid_manage_ticket(ticket) && valid_note_id(note_id,enrollment),
                Self::Save{ticket,selection,body,..}=>valid_manage_ticket(ticket) && selection.valid() && valid_body(body),
                Self::PrepareRevoke{ticket,..}=>valid_manage_ticket(ticket),
                Self::RevokeWithMemory{ticket,confirmed_live_count,..}=>valid_revoke_ticket(ticket)
                    && (1..=MAX_LIVE).contains(confirmed_live_count),
            }
    }
}

/// All decimal revisions and opaque IDs are presentation correlation only.
/// List issues one manage token, Read retains it. Save/Withdraw consume it.
/// PrepareRevoke consumes the manage token and issues one revoke-only token
/// for an exact current positive count; no content mutation occurs there.
/// The destructive confirmation consumes that token, with no replacement.
#[derive(Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="operation",rename_all="camelCase",rename_all_fields="camelCase",deny_unknown_fields)]
pub enum Reply {
    List{project_id:String,revision:String,enrollment:Identity,enrollment_epoch:String,
        memory_revision:String,live_count:usize,selection:Option<Selection>,ticket:String,notes:Vec<Summary>,can_save:bool},
    Read{project_id:String,revision:String,enrollment:Identity,enrollment_epoch:String,
        memory_revision:String,live_count:usize,ticket:String,note_id:String,body:String,provenance:Provenance},
    Save{project_id:String,revision:String,enrollment:Identity,enrollment_epoch:String,
        memory_revision:String,live_count:usize,ticket:String,note_id:String,selection:Selection},
    Withdraw{project_id:String,revision:String,enrollment:Identity,enrollment_epoch:String,
        memory_revision:String,live_count:usize,ticket:String,note_id:String},
    PrepareRevoke{project_id:String,revision:String,enrollment:Identity,enrollment_epoch:String,
        memory_revision:String,live_count:usize,consumed_ticket:String,ticket:String},
    RevokeWithMemory{project_id:String,revision:String,enrollment:Identity,enrollment_epoch:String,
        memory_revision:String,live_count:usize,ticket:String,withdrawn_count:usize},
}

impl Reply {
    pub fn valid(&self)->bool {
        let (project,revision,enrollment,epoch,memory_revision,count)=match self {
            Self::List{project_id,revision,enrollment,enrollment_epoch,memory_revision,live_count,..}
            |Self::Read{project_id,revision,enrollment,enrollment_epoch,memory_revision,live_count,..}
            |Self::Save{project_id,revision,enrollment,enrollment_epoch,memory_revision,live_count,..}
            |Self::Withdraw{project_id,revision,enrollment,enrollment_epoch,memory_revision,live_count,..}
            |Self::PrepareRevoke{project_id,revision,enrollment,enrollment_epoch,memory_revision,live_count,..}
            |Self::RevokeWithMemory{project_id,revision,enrollment,enrollment_epoch,memory_revision,live_count,..}
                =>(project_id,revision,enrollment,enrollment_epoch,memory_revision,*live_count),
        };
        if !valid_project_id(project) || parse_workspace_revision(revision).is_none() {return false;}
        let (Some(epoch),Some(rev))=(parse_memory_revision(epoch),parse_memory_revision(memory_revision)) else {return false;};
        if let Self::RevokeWithMemory{ticket,withdrawn_count,..}=self {
            return enrollment.epoch().and_then(|old|old.checked_add(1))==Some(epoch)
                && rev==0 && count==0 && valid_revoke_ticket(ticket) && (1..=MAX_LIVE).contains(withdrawn_count);
        }
        if enrollment.epoch()!=Some(epoch) || !valid_counts(rev,count) {return false;}
        let valid_note=|id:&str|note_ordinals(id).is_some_and(|(e,n)|e==epoch && n<=rev);
        match self {
            Self::List{selection,ticket,notes,can_save,..}=>{
                if selection.as_ref().is_some_and(|s|!s.valid()) || !valid_manage_ticket(ticket)
                    || notes.len()!=count || (*can_save && (selection.is_none() || !can_fit_save(rev,count)))
                {return false;}
                let mut last=0;
                notes.iter().all(|note|{
                    let Some((e,n))=note_ordinals(&note.id) else {return false;};
                    if e!=epoch || n<=last || n>rev {return false;}
                    last=n;
                    (1..=MAX_BODY_BYTES).contains(&note.body_bytes)
                        && !note.preview.is_empty() && note.preview.len()<=MAX_PREVIEW_BYTES
                        && note.preview.len()<=note.body_bytes && !note.preview.contains('\n')
                        && note.preview.chars().all(supported_char)
                        && (note.preview_truncated==(note.preview.len()!=note.body_bytes))
                })
            }
            Self::Read{ticket,note_id,body,..}=>count>0 && valid_manage_ticket(ticket)
                && valid_note(note_id) && valid_body(body),
            Self::Save{ticket,note_id,selection,..}=>count>0 && valid_manage_ticket(ticket)
                && note_ordinals(note_id)==Some((epoch,rev)) && selection.valid(),
            Self::Withdraw{ticket,note_id,..}=>valid_manage_ticket(ticket)
                && note_ordinals(note_id).is_some_and(|(e,n)|e==epoch && n<rev),
            Self::PrepareRevoke{ticket,consumed_ticket,..}=>count>0
                && valid_manage_ticket(consumed_ticket) && valid_revoke_ticket(ticket),
            Self::RevokeWithMemory{..}=>false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn project()->String {format!("sha256:{}","a".repeat(64))}
    fn identity()->serde_json::Value {json!({"agentId":format!("ag-v1-0000000000000001-{}","b".repeat(64)),
        "lifetimeId":format!("al-v1-0000000000000001-{}","c".repeat(64))})}
    fn selection()->serde_json::Value {json!({"threadId":"d".repeat(64),"turnId":"e".repeat(64),"archiveRevision":4})}
    fn manage()->String {format!("amt-v1-m-{}","a".repeat(64))}
    fn revoke()->String {format!("amt-v1-r-{}","b".repeat(64))}
    fn note()->String {format!("am-v1-0000000000000001-0000000000000001-{}","c".repeat(64))}

    #[test]
    fn owner_memory_wire_exact_purpose_epoch_count_and_receipt() {
        let p=project();let id=identity();let sel=selection();let m=manage();let r=revoke();let n=note();
        let list=json!({"operation":"list","projectId":p,"expectedRevision":"0","enrollment":id,"selection":sel});
        let save=json!({"operation":"save","projectId":p,"expectedRevision":"0","enrollment":id,"ticket":m,"selection":sel,"body":" private 🧪\n"});
        let read=json!({"operation":"read","projectId":p,"expectedRevision":"0","enrollment":id,"ticket":m,"noteId":n});
        let withdraw=json!({"operation":"withdraw","projectId":p,"expectedRevision":"0","enrollment":id,"ticket":m,"noteId":n});
        let prepare=json!({"operation":"prepareRevoke","projectId":p,"expectedRevision":"0","enrollment":id,"ticket":m});
        let revoke=json!({"operation":"revokeWithMemory","projectId":p,"expectedRevision":"0","enrollment":id,"ticket":r,"confirmedLiveCount":1});
        for value in [list.clone(),save.clone(),read.clone(),withdraw.clone(),prepare.clone(),revoke.clone()] {
            let q:Query=serde_json::from_slice(&serde_json::to_vec(&value).unwrap()).unwrap();
            assert!(q.valid());
            assert_eq!(serde_json::to_value(q).unwrap(),value);
        }
        for (mut value,key,bad) in [(save.clone(),"ticket",json!(r)),(revoke.clone(),"ticket",json!(m)),
            (read.clone(),"ticket",json!("f".repeat(64))),(revoke.clone(),"confirmedLiveCount",json!(0)),
            (revoke.clone(),"confirmedLiveCount",json!(129)),
            (withdraw.clone(),"noteId",json!(format!("am-v1-0000000000000003-0000000000000001-{}","c".repeat(64))))]
        {
            value[key]=bad;
            assert!(!serde_json::from_value::<Query>(value).unwrap().valid());
        }
        let list=json!({"operation":"list","projectId":p,"revision":"0","enrollment":id,"enrollmentEpoch":"1",
            "memoryRevision":"1","liveCount":1,"selection":sel,"ticket":m,"notes":[{"id":n,"preview":"abc","bodyBytes":3,"previewTruncated":false}],"canSave":true});
        let saved=json!({"operation":"save","projectId":p,"revision":"0","enrollment":id,"enrollmentEpoch":"1",
            "memoryRevision":"1","liveCount":1,"ticket":m,"noteId":n,"selection":sel});
        let read=json!({"operation":"read","projectId":p,"revision":"0","enrollment":id,"enrollmentEpoch":"1",
            "memoryRevision":"1","liveCount":1,"ticket":m,"noteId":n,"body":"abc","provenance":"owner-statement"});
        let withdrawn=json!({"operation":"withdraw","projectId":p,"revision":"0","enrollment":id,"enrollmentEpoch":"1",
            "memoryRevision":"2","liveCount":0,"ticket":m,"noteId":n});
        let prepared=json!({"operation":"prepareRevoke","projectId":p,"revision":"0","enrollment":id,"enrollmentEpoch":"1",
            "memoryRevision":"1","liveCount":1,"consumedTicket":m,"ticket":r});
        let revoked=json!({"operation":"revokeWithMemory","projectId":p,"revision":"0","enrollment":id,"enrollmentEpoch":"2",
            "memoryRevision":"0","liveCount":0,"ticket":r,"withdrawnCount":1});
        for value in [list.clone(),saved.clone(),read.clone(),withdrawn.clone(),prepared.clone(),revoked.clone()] {
            let parsed:Reply=serde_json::from_slice(&serde_json::to_vec(&value).unwrap()).unwrap();
            assert!(parsed.valid());
            assert_eq!(serde_json::to_value(parsed).unwrap(),value);
        }
        for (mut value,key,bad) in [(list.clone(),"selection",serde_json::Value::Null),
            (list.clone(),"memoryRevision",json!("2")),(saved.clone(),"memoryRevision",json!("3")),
            (read.clone(),"liveCount",json!(0)),(withdrawn.clone(),"memoryRevision",json!("0")),
            (prepared.clone(),"ticket",json!(m)),(revoked.clone(),"enrollmentEpoch",json!("4"))]
        {
            value[key]=bad;
            assert!(!serde_json::from_value::<Reply>(value).unwrap().valid());
        }
    }

    #[test]
    fn owner_memory_wire_closed_nested_maps_unicode_bounds_and_duplicate_keys() {
        let p=project();let id=identity();let sel=selection();let m=manage();let n=note();
        let mut raw=json!({"operation":"save","projectId":p,"expectedRevision":"0","enrollment":id,"ticket":m,
            "selection":sel,"body":"x"});
        raw["selection"]=json!([sel["threadId"],sel["turnId"],4]);
        assert!(serde_json::from_slice::<Query>(&serde_json::to_vec(&raw).unwrap()).is_err());
        let raw=json!({"operation":"list","projectId":p,"expectedRevision":"0","enrollment":[id["agentId"],id["lifetimeId"]],"selection":null});
        assert!(serde_json::from_slice::<Query>(&serde_json::to_vec(&raw).unwrap()).is_err());
        let raw=json!({"operation":"list","projectId":p,"revision":"0","enrollment":id,"enrollmentEpoch":"1",
            "memoryRevision":"1","liveCount":1,"selection":null,"ticket":m,"notes":[[n,"abc",3,false]],"canSave":false});
        assert!(serde_json::from_slice::<Reply>(&serde_json::to_vec(&raw).unwrap()).is_err());
        let duplicate=format!(r#"{{"id":"{n}","id":"{n}","preview":"abc","bodyBytes":3,"previewTruncated":false}}"#);
        assert!(serde_json::from_slice::<Summary>(duplicate.as_bytes()).is_err());
        let unknown=json!({"id":n,"preview":"abc","bodyBytes":3,"previewTruncated":false,"rawSession":"no"});
        assert!(serde_json::from_slice::<Summary>(&serde_json::to_vec(&unknown).unwrap()).is_err());
        let exact="🧪".repeat(1024);
        assert!(valid_body(&exact));
        assert!(!valid_body(&("🧪".repeat(1025))));
        assert!(!valid_body("\u{202e}not allowed"));
        assert!(!valid_body("bad\0body"));
        assert!(valid_body("  Tiếng Việt\t\n"));
        assert_eq!(note_ordinals(&note()),Some((1,1)));
        assert!(!valid_manage_ticket(&revoke()));
        assert!(!valid_revoke_ticket(&manage()));
    }
}
