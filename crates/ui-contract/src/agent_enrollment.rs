//! Explicit private desktop owner enrollment presentation. No raw Store
//! Stamp, physical identity, owner key, provider session/turn proof, message
//! bodies, inferred agent memory, authorization or recipient is representable.
use serde::{de::{MapAccess,Visitor,value::MapAccessDeserializer},Deserialize,Deserializer,Serialize};
use std::fmt;

pub const ROUTE:&str="/api/v1/agent-enrollment";
pub const MAX_REQUEST_BYTES:usize=4096;
pub const MAX_RESPONSE_BYTES:usize=4096;

// These are neutral wire syntax checks, never a shared presentation ticket
// or an inference of Project Notes capability/authority.
pub use crate::project_notes::{parse_workspace_revision,valid_project_id,valid_ticket};

fn lower_hex(value:&str,n:usize)->bool {
    value.len()==n && value.bytes().all(|b|b.is_ascii_digit() || matches!(b,b'a'..=b'f'))
}

pub fn parse_enrollment_epoch(value:&str)->Option<i64> {
    i64::try_from(parse_workspace_revision(value)?).ok()
}

#[derive(Clone,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Selection {
    pub thread_id:String,
    pub turn_id:String,
    pub archive_revision:u32,
}

// Nested positional arrays are not alternate encodings of this closed
// wire. Deserialize a map explicitly, then reuse a closed field decoder
// so missing, duplicate and unknown object fields still fail unchanged.
impl<'de> Deserialize<'de> for Selection {
    fn deserialize<D:Deserializer<'de>>(deserializer:D)->Result<Self,D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all="camelCase",deny_unknown_fields)]
        struct Fields {thread_id:String,turn_id:String,archive_revision:u32}
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value=Selection;
            fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {
                f.write_str("a closed enrollment selection object")
            }
            fn visit_map<A:MapAccess<'de>>(self,map:A)->Result<Selection,A::Error> {
                let f=Fields::deserialize(MapAccessDeserializer::new(map))?;
                Ok(Selection{thread_id:f.thread_id,turn_id:f.turn_id,archive_revision:f.archive_revision})
            }
        }
        deserializer.deserialize_map(Object)
    }
}

impl Selection {
    pub fn valid(&self)->bool {
        lower_hex(&self.thread_id,64) && lower_hex(&self.turn_id,64)
    }
}

#[derive(Clone,PartialEq,Eq,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Identity {
    pub agent_id:String,
    pub lifetime_id:String,
}

impl<'de> Deserialize<'de> for Identity {
    fn deserialize<D:Deserializer<'de>>(deserializer:D)->Result<Self,D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all="camelCase",deny_unknown_fields)]
        struct Fields {agent_id:String,lifetime_id:String}
        struct Object;
        impl<'de> Visitor<'de> for Object {
            type Value=Identity;
            fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {
                f.write_str("a closed enrollment identity object")
            }
            fn visit_map<A:MapAccess<'de>>(self,map:A)->Result<Identity,A::Error> {
                let f=Fields::deserialize(MapAccessDeserializer::new(map))?;
                Ok(Identity{agent_id:f.agent_id,lifetime_id:f.lifetime_id})
            }
        }
        deserializer.deserialize_map(Object)
    }
}

fn issued_ordinal(value:&str,prefix:&str)->Option<i64> {
    if value.len()!=87 {return None;}
    let (ordinal,digest)=value.strip_prefix(prefix)?.split_once('-')?;
    if !lower_hex(ordinal,16) || !lower_hex(digest,64) {return None;}
    let epoch=i64::from_str_radix(ordinal,16).ok()?;
    (epoch>0 && epoch%2==1 && epoch.checked_add(1).is_some()).then_some(epoch)
}

impl Identity {
    pub fn epoch(&self)->Option<i64> {
        let epoch=issued_ordinal(&self.agent_id,"ag-v1-")?;
        (issued_ordinal(&self.lifetime_id,"al-v1-")==Some(epoch)).then_some(epoch)
    }
}

#[derive(Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="operation",rename_all="camelCase",rename_all_fields="camelCase",deny_unknown_fields)]
pub enum Query {
    Inspect {project_id:String,expected_revision:String,selection:Option<Selection>},
    Enroll {project_id:String,expected_revision:String,selection:Selection,ticket:String},
    Revoke {project_id:String,expected_revision:String,enrollment:Identity,ticket:String},
}

impl Query {
    pub fn project_id(&self)->&str {
        match self {
            Self::Inspect{project_id,..}|Self::Enroll{project_id,..}|Self::Revoke{project_id,..}=>project_id,
        }
    }
    pub fn expected_revision(&self)->&str {
        match self {
            Self::Inspect{expected_revision,..}|Self::Enroll{expected_revision,..}
            |Self::Revoke{expected_revision,..}=>expected_revision,
        }
    }
    pub fn valid(&self)->bool {
        valid_project_id(self.project_id()) && parse_workspace_revision(self.expected_revision()).is_some()
            && match self {
                Self::Inspect{selection,..}=>selection.as_ref().is_none_or(Selection::valid),
                Self::Enroll{selection,ticket,..}=>selection.valid() && valid_ticket(ticket),
                Self::Revoke{enrollment,ticket,..}=>enrollment.epoch().is_some() && valid_ticket(ticket),
            }
    }
}

/// Selected means the inspected ordinary Direct chat still had a verified
/// current settled witness and its original enrolled archive epoch. It is
/// not a current provider recipient, memory delivery or uninterrupted session.
#[derive(Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="camelCase")]
pub enum Relation { Selected, OtherOrUnavailable }

#[derive(Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="state",rename_all="camelCase",rename_all_fields="camelCase",deny_unknown_fields)]
pub enum Inspection {
    Unavailable,
    Eligible{ticket:String},
    Enrolled{enrollment:Identity,relation:Relation,ticket:String},
}

/// An Inspect ticket is purpose-bound to one exact host-held typed Stamp.
/// Mutations echo the consumed ticket, never a replacement. Fresh Inspect
/// is required; decimal epochs/revisions are display fields, not grants.
#[derive(Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="operation",rename_all="camelCase",rename_all_fields="camelCase",deny_unknown_fields)]
pub enum Reply {
    Inspect{project_id:String,revision:String,enrollment_epoch:String,selection:Option<Selection>,inspection:Inspection},
    Enroll{project_id:String,revision:String,enrollment_epoch:String,selection:Selection,enrollment:Identity,ticket:String},
    Revoke{project_id:String,revision:String,enrollment_epoch:String,enrollment:Identity,ticket:String},
}

impl Reply {
    pub fn valid(&self)->bool {
        let (project,revision,epoch)=match self {
            Self::Inspect{project_id,revision,enrollment_epoch,..}
            |Self::Enroll{project_id,revision,enrollment_epoch,..}
            |Self::Revoke{project_id,revision,enrollment_epoch,..}=>(project_id,revision,enrollment_epoch),
        };
        let Some(epoch)=parse_enrollment_epoch(epoch) else {return false;};
        if !valid_project_id(project) || parse_workspace_revision(revision).is_none() {return false;}
        match self {
            Self::Inspect{selection,inspection,..}=>{
                if selection.as_ref().is_some_and(|s|!s.valid()) {return false;}
                match inspection {
                    Inspection::Unavailable=>epoch%2==0,
                    Inspection::Eligible{ticket}=>epoch%2==0 && epoch.checked_add(2).is_some()
                        && selection.is_some() && valid_ticket(ticket),
                    Inspection::Enrolled{enrollment,relation,ticket}=>enrollment.epoch()==Some(epoch)
                        && valid_ticket(ticket) && (*relation!=Relation::Selected || selection.is_some()),
                }
            }
            Self::Enroll{selection,enrollment,ticket,..}=>selection.valid() && valid_ticket(ticket)
                && enrollment.epoch()==Some(epoch),
            Self::Revoke{enrollment,ticket,..}=>valid_ticket(ticket)
                && enrollment.epoch().and_then(|n|n.checked_add(1))==Some(epoch),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn enrollment_wire_limits_operations_opaque_identity_and_exact_state() {
        let p=format!("sha256:{}","a".repeat(64));
        let ticket="b".repeat(64);
        let sel=json!({"threadId":"c".repeat(64),"turnId":"d".repeat(64),"archiveRevision":0});
        let id=json!({"agentId":format!("ag-v1-0000000000000001-{}","e".repeat(64)),
            "lifetimeId":format!("al-v1-0000000000000001-{}","f".repeat(64))});
        let inspect=json!({"operation":"inspect","projectId":p,"expectedRevision":"2","selection":sel});
        let enroll=json!({"operation":"enroll","projectId":p,"expectedRevision":"2","selection":sel,"ticket":ticket});
        let revoke=json!({"operation":"revoke","projectId":p,"expectedRevision":"2","enrollment":id,"ticket":ticket});
        for value in [inspect.clone(),enroll.clone(),revoke.clone()] {
            let q:Query=serde_json::from_value(value.clone()).unwrap();
            assert!(q.valid());
            assert_eq!(serde_json::to_value(q).unwrap(),value);
        }
        for (mut value,key,new_value) in [
            (inspect.clone(),"ticket",json!(ticket)),
            (enroll.clone(),"stamp",json!("raw")),
            (revoke.clone(),"selection",sel.clone()),
            (inspect.clone(),"expectedRevision",json!(2)),
        ] {
            value[key]=new_value;
            assert!(serde_json::from_value::<Query>(value).is_err());
        }
        let mut bad=enroll.clone(); bad["selection"]["threadId"]=json!("short");
        assert!(!serde_json::from_value::<Query>(bad).unwrap().valid());
        let mut bad=revoke.clone(); bad["enrollment"]["lifetimeId"]=json!(format!("al-v1-0000000000000003-{}","f".repeat(64)));
        assert!(!serde_json::from_value::<Query>(bad).unwrap().valid());
        let active=json!({"operation":"inspect","projectId":p,"revision":"2","enrollmentEpoch":"1",
            "selection":sel,"inspection":{"state":"enrolled","enrollment":id,"relation":"selected","ticket":ticket}});
        let empty=json!({"operation":"inspect","projectId":p,"revision":"2","enrollmentEpoch":"0",
            "selection":null,"inspection":{"state":"unavailable"}});
        let enrolled=json!({"operation":"enroll","projectId":p,"revision":"2","enrollmentEpoch":"1",
            "selection":sel,"enrollment":id,"ticket":ticket});
        let revoked=json!({"operation":"revoke","projectId":p,"revision":"2","enrollmentEpoch":"2",
            "enrollment":id,"ticket":ticket});
        for value in [active.clone(),empty.clone(),enrolled.clone(),revoked.clone()] {
            let r:Reply=serde_json::from_value(value.clone()).unwrap();
            assert!(r.valid());
            assert_eq!(serde_json::to_value(r).unwrap(),value);
        }
        let mut bad=active.clone();bad["selection"]=serde_json::Value::Null;
        assert!(!serde_json::from_value::<Reply>(bad).unwrap().valid());
        let mut bad=empty.clone();bad["enrollmentEpoch"]=json!("1");
        assert!(!serde_json::from_value::<Reply>(bad).unwrap().valid());
        let mut bad=revoked.clone();bad["enrollmentEpoch"]=json!("4");
        assert!(!serde_json::from_value::<Reply>(bad).unwrap().valid());
        assert_eq!(parse_enrollment_epoch("0"),Some(0));
        assert!(parse_enrollment_epoch("01").is_none());
        assert!(parse_enrollment_epoch("9223372036854775808").is_none());
    }

    #[test]
    fn enrollment_nested_wire_objects_refuse_positional_arrays_and_duplicate_fields() {
        let project=format!("sha256:{}","a".repeat(64));
        let ticket="b".repeat(64);
        let thread="c".repeat(64);let turn="d".repeat(64);
        let agent=format!("ag-v1-0000000000000001-{}","e".repeat(64));
        let lifetime=format!("al-v1-0000000000000001-{}","f".repeat(64));
        let selection=json!({"threadId":thread,"turnId":turn,"archiveRevision":0});
        let identity=json!({"agentId":agent,"lifetimeId":lifetime});
        let selection_array=json!([thread,turn,0]);
        let identity_array=json!([agent,lifetime]);
        // Both valid raw object encodings and formerly equivalent positional
        // arrays, not merely syntactically invalid or out-of-range values.
        let queries=[
            (json!({"operation":"inspect","projectId":project,"expectedRevision":"0","selection":selection}),"selection",selection_array.clone()),
            (json!({"operation":"enroll","projectId":project,"expectedRevision":"0","selection":selection,"ticket":ticket}),"selection",selection_array.clone()),
            (json!({"operation":"revoke","projectId":project,"expectedRevision":"0","enrollment":identity,"ticket":ticket}),"enrollment",identity_array.clone()),
        ];
        for (mut raw,field,array) in queries {
            let parsed:Query=serde_json::from_slice(&serde_json::to_vec(&raw).unwrap()).unwrap();
            assert!(parsed.valid());
            raw[field]=array;
            assert!(serde_json::from_slice::<Query>(&serde_json::to_vec(&raw).unwrap()).is_err());
        }
        let replies=[
            (json!({"operation":"inspect","projectId":project,"revision":"0","enrollmentEpoch":"0",
               "selection":selection,"inspection":{"state":"eligible","ticket":ticket}}),"selection",selection_array.clone()),
            (json!({"operation":"enroll","projectId":project,"revision":"0","enrollmentEpoch":"1",
               "selection":selection,"enrollment":identity,"ticket":ticket}),"selection",selection_array),
            (json!({"operation":"enroll","projectId":project,"revision":"0","enrollmentEpoch":"1",
               "selection":selection,"enrollment":identity,"ticket":ticket}),"enrollment",identity_array.clone()),
            (json!({"operation":"revoke","projectId":project,"revision":"0","enrollmentEpoch":"2",
               "enrollment":identity,"ticket":ticket}),"enrollment",identity_array.clone()),
        ];
        for (mut raw,field,array) in replies {
            let parsed:Reply=serde_json::from_slice(&serde_json::to_vec(&raw).unwrap()).unwrap();
            assert!(parsed.valid());
            raw[field]=array;
            assert!(serde_json::from_slice::<Reply>(&serde_json::to_vec(&raw).unwrap()).is_err());
        }
        let mut active=json!({"operation":"inspect","projectId":project,"revision":"0","enrollmentEpoch":"1",
            "selection":selection,"inspection":{"state":"enrolled","enrollment":identity,"relation":"selected","ticket":ticket}});
        let parsed:Reply=serde_json::from_slice(&serde_json::to_vec(&active).unwrap()).unwrap();
        assert!(parsed.valid());
        active["inspection"]["enrollment"]=identity_array;
        assert!(serde_json::from_slice::<Reply>(&serde_json::to_vec(&active).unwrap()).is_err());
        // Parser must not normalize duplicate object fields through Value.
        let duplicate_selection=format!(r#"{{"operation":"inspect","projectId":"{project}","expectedRevision":"0","selection":{{"threadId":"{thread}","threadId":"{thread}","turnId":"{turn}","archiveRevision":0}}}}"#);
        let duplicate_identity=format!(r#"{{"operation":"revoke","projectId":"{project}","expectedRevision":"0","ticket":"{ticket}","enrollment":{{"agentId":"{agent}","agentId":"{agent}","lifetimeId":"{lifetime}"}}}}"#);
        for raw in [duplicate_selection,duplicate_identity] {
            assert!(serde_json::from_slice::<Query>(raw.as_bytes()).is_err());
        }
        let extra_selection=json!({"threadId":thread,"turnId":turn,"archiveRevision":0,"unknown":true});
        let extra_identity=json!({"agentId":agent,"lifetimeId":lifetime,"unknown":true});
        assert!(serde_json::from_slice::<Selection>(&serde_json::to_vec(&extra_selection).unwrap()).is_err());
        assert!(serde_json::from_slice::<Identity>(&serde_json::to_vec(&extra_identity).unwrap()).is_err());
    }
}
