//! Strict worker CatalogOnly V2 output. Nothing here is authorization,
//! a credential, an endpoint, or evidence of an available provider.
use super::{ledger,wire,Fault,Result,MAX_FRAME};
use serde::{de::{self, SeqAccess, Visitor}, Deserialize, Deserializer};
use std::{collections::BTreeSet,fmt};

pub(super) const PROTOCOL:&str="dreaming-owned-model-catalog/1";
const MODELS:u8=0x86;
const MAX_MODELS:usize=256;

struct ModelsList(Vec<String>);
impl<'de> Deserialize<'de> for ModelsList {
    fn deserialize<D:Deserializer<'de>>(d:D)->std::result::Result<Self,D::Error> {
        struct Bounded;
        impl<'de> Visitor<'de> for Bounded {
            type Value=ModelsList;
            fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {
                f.write_str("bounded ordered unique model IDs")
            }
            fn visit_seq<A:SeqAccess<'de>>(self,mut seq:A)->std::result::Result<Self::Value,A::Error> {
                // No untrusted size_hint reserve, no retained 257th entry.
                let mut ids=Vec::new();
                let mut seen=BTreeSet::new();
                while let Some(id)=seq.next_element::<String>()? {
                    if ids.len()>=MAX_MODELS || !ledger::model_id(&id) || !seen.insert(id.clone()) {
                        return Err(de::Error::custom("invalid catalog model list"));
                    }
                    ids.push(id);
                }
                Ok(ModelsList(ids))
            }
        }
        d.deserialize_seq(Bounded)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelsFrame {
    lease_id:String,
    generation:u64,
    models:ModelsList,
}
pub(super) struct Models {
    pub(super) lease_id:String,
    pub(super) generation:u64,
    pub(super) ids:Vec<String>,
}
pub(super) enum Message {
    Ready(wire::Ready),
    Configured(wire::Ack),
    SecretAccepted(wire::Ack),
    Models(Models),
    Rejected,
}

pub(super) fn decode(frame:&[u8])->Result<Message> {
    if frame.len()<5 || frame.len()>MAX_FRAME+5 { return Err(Fault::Wire); }
    let length=u32::from_be_bytes([frame[0],frame[1],frame[2],frame[3]]) as usize;
    if length!=frame.len()-4 || length==0 { return Err(Fault::Wire); }
    match frame[4] {
        MODELS=>{
            let m:ModelsFrame=wire::parse(&frame[5..])?;
            Ok(Message::Models(Models{lease_id:m.lease_id,generation:m.generation,ids:m.models.0}))
        }
        // Reuse the existing map-only, duplicate/unknown-field and fixed-error
        // validation for COMMON envelope tags only. Never accept Batch/Final.
        0x81|0x82|0x83|0xff=>match wire::decode(frame)? {
            wire::Message::Ready(v)=>Ok(Message::Ready(v)),
            wire::Message::Configured(v)=>Ok(Message::Configured(v)),
            wire::Message::SecretAccepted(v)=>Ok(Message::SecretAccepted(v)),
            wire::Message::Rejected=>Ok(Message::Rejected),
            _=>Err(Fault::Wire),
        },
        _=>Err(Fault::Wire),
    }
}
