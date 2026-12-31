//! Built-in MCP protocol **self-test only**. No external integration or agent
//! tool capability, registry, executable, filesystem, environment, network,
//! provider, model, caller data or credential. Private bounded in-memory
//! UTF-8 JSON-RPC transport; future trusted native owner separately confirms
//! invocation. Inspection/metadata/annotations/tickets are not authority.
//! Modern protocol pinned to 2026-07-28, not the existing test-only 2025-11-25
//! stdio example. See:
//! https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning
//! https://modelcontextprotocol.io/specification/2026-07-28/basic/index
//! https://modelcontextprotocol.io/specification/2026-07-28/server/discover
//! https://modelcontextprotocol.io/specification/2026-07-28/server/tools
//! https://modelcontextprotocol.io/specification/2026-07-28/basic/transports
//! https://modelcontextprotocol.io/specification/2026-07-28/server/utilities/caching
use serde::{de::{self,DeserializeSeed,MapAccess,SeqAccess,Visitor},Deserializer};
use serde_json::{json,Value};
use sha2::{Digest,Sha256};
use std::{collections::BTreeMap,fmt,sync::Arc};

pub const PROTOCOL:&str="2026-07-28";
pub const TRANSPORT:&str="built-in in-memory MCP protocol self-test";
pub const TOOL:&str="fixture_digest";
const CLIENT:&str="dreaming-local-diagnostic-client";
const SERVER:&str="dreaming-local-diagnostic-fixture";
const VERSION:&str="1";
const FIXTURE:&[u8]=b"Dreaming MCP self-test fixture v1\n";
// Independent golden bytes/digest, not recomputed by the client from a reply.
const EXPECTED_BYTES:usize=34;
const EXPECTED_SHA:&str="b7364bac1a6d72f6395bdb3369632372119bbe3c23abe0fa5f5c16cec2f85268";
const TOOL_JSON:&str=r#"{"name":"fixture_digest","title":"Local fixture digest","description":"Digest fixed built-in fixture bytes only.","inputSchema":{"type":"object","properties":{},"additionalProperties":false},"outputSchema":{"type":"object","properties":{"byteCount":{"type":"integer","minimum":0},"sha256":{"type":"string","pattern":"^[0-9a-f]{64}$"}},"required":["byteCount","sha256"],"additionalProperties":false},"annotations":{"readOnlyHint":true,"idempotentHint":true,"destructiveHint":false,"openWorldHint":false}}"#;
const MAX_FRAME:usize=8*1024;
const MAX_NODES:usize=192;
const MAX_DEPTH:u8=12;
const MAX_FIELDS:usize=16;
const MAX_STRING:usize=512;
const META_VERSION:&str="io.modelcontextprotocol/protocolVersion";
const META_CLIENT:&str="io.modelcontextprotocol/clientInfo";
const META_CAPS:&str="io.modelcontextprotocol/clientCapabilities";
const META_SERVER:&str="io.modelcontextprotocol/serverInfo";

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Fault { Busy,Stale,Exhausted,Wire,Limit,Rejected,UnexpectedResponse }
pub type Result<T>=std::result::Result<T,Fault>;

// Decode complete raw bounded records and reject all duplicates, including
// escaped-equivalent keys in nested fields. No Value-first normalization.
#[derive(PartialEq,Eq)]
enum Wire { Null,Bool(bool),Int(i64),Text(String),Array(Vec<Wire>),Object(BTreeMap<String,Wire>) }
struct Scan<'a> { nodes:&'a mut usize, depth:u8 }
impl<'de> DeserializeSeed<'de> for Scan<'_> {
    type Value=Wire;
    fn deserialize<D:Deserializer<'de>>(self,d:D)->std::result::Result<Wire,D::Error> {
        if self.depth>MAX_DEPTH || *self.nodes>=MAX_NODES { return Err(de::Error::custom("fixture budget")); }
        *self.nodes+=1;d.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Scan<'_> {
    type Value=Wire;
    fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result { f.write_str("bounded JSON-RPC fixture") }
    fn visit_unit<E:de::Error>(self)->std::result::Result<Wire,E> { Ok(Wire::Null) }
    fn visit_bool<E:de::Error>(self,v:bool)->std::result::Result<Wire,E> { Ok(Wire::Bool(v)) }
    fn visit_i64<E:de::Error>(self,v:i64)->std::result::Result<Wire,E> { Ok(Wire::Int(v)) }
    fn visit_u64<E:de::Error>(self,v:u64)->std::result::Result<Wire,E> {
        i64::try_from(v).map(Wire::Int).map_err(|_|E::custom("fixture integer range"))
    }
    fn visit_str<E:de::Error>(self,v:&str)->std::result::Result<Wire,E> {
        if v.len()>MAX_STRING { return Err(E::custom("fixture string bound")); }
        Ok(Wire::Text(v.to_owned()))
    }
    fn visit_string<E:de::Error>(self,v:String)->std::result::Result<Wire,E> {
        if v.len()>MAX_STRING { return Err(E::custom("fixture string bound")); }
        Ok(Wire::Text(v))
    }
    fn visit_map<M:MapAccess<'de>>(self,mut map:M)->std::result::Result<Wire,M::Error> {
        let mut fields=BTreeMap::new();
        while let Some(k)=map.next_key::<String>()? {
            if k.len()>128 || fields.len()>=MAX_FIELDS || fields.contains_key(&k) || *self.nodes>=MAX_NODES {
                return Err(de::Error::custom("fixture map bound or duplicate"));
            }
            *self.nodes+=1;
            let v=map.next_value_seed(Scan{nodes:&mut *self.nodes,depth:self.depth+1})?;
            fields.insert(k,v);
        }
        Ok(Wire::Object(fields))
    }
    fn visit_seq<S:SeqAccess<'de>>(self,mut seq:S)->std::result::Result<Wire,S::Error> {
        let mut rows=Vec::new();
        while let Some(v)=seq.next_element_seed(Scan{nodes:&mut *self.nodes,depth:self.depth+1})? {
            if rows.len()>=MAX_FIELDS { return Err(de::Error::custom("fixture sequence bound")); }
            rows.push(v);
        }
        Ok(Wire::Array(rows))
    }
}
fn decode(raw:&[u8])->Result<Wire> {
    if raw.is_empty() || raw.len()>MAX_FRAME { return Err(Fault::Limit); }
    let mut count=0;
    let mut d=serde_json::Deserializer::from_slice(raw);
    let v=Scan{nodes:&mut count,depth:0}.deserialize(&mut d).map_err(|_|Fault::Wire)?;
    d.end().map_err(|_|Fault::Wire)?;Ok(v)
}
fn encode(v:&Value)->Result<Vec<u8>> {
    let raw=serde_json::to_vec(v).map_err(|_|Fault::Wire)?;
    if raw.len()>MAX_FRAME { return Err(Fault::Limit); }
    Ok(raw)
}
fn same(v:&Wire,e:&Value)->Result<bool> { Ok(*v==decode(&encode(e)?)?) }
fn object(v:Wire)->Option<BTreeMap<String,Wire>> {
    if let Wire::Object(o)=v { Some(o) } else { None }
}
fn text(v:Wire)->Option<String> { if let Wire::Text(s)=v { Some(s) } else { None } }
fn descriptor()->Result<Value> {
    // Fixed owned schema only; no external input.
    serde_json::from_str(TOOL_JSON).map_err(|_|Fault::Wire)
}
fn sha(bytes:&[u8])->String { Sha256::digest(bytes).iter().map(|b|format!("{b:02x}")).collect() }
fn request_meta(version:&str)->Value {
    json!({(META_VERSION):version,(META_CLIENT):{"name":CLIENT,"version":VERSION},(META_CAPS):{}})
}
fn response_meta()->Value { json!({(META_SERVER):{"name":SERVER,"version":VERSION}}) }
fn request(id:i64,method:&str,call:bool)->Value {
    let mut p=json!({"_meta":request_meta(PROTOCOL)});
    if call { p["name"]=json!(TOOL);p["arguments"]=json!({}); }
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":p})
}
fn complete(id:i64,result:Value)->Value { json!({"jsonrpc":"2.0","id":id,"result":result}) }
fn discover_result(id:i64)->Value {
    complete(id,json!({"resultType":"complete","supportedVersions":[PROTOCOL],
        "capabilities":{"tools":{}},"_meta":response_meta(),"ttlMs":0,"cacheScope":"private"}))
}
fn list_result(id:i64)->Result<Value> {
    Ok(complete(id,json!({"resultType":"complete","tools":[descriptor()?],
        "_meta":response_meta(),"ttlMs":0,"cacheScope":"private"})))
}
fn call_result(id:i64,bytes:usize,digest:&str)->Value {
    complete(id,json!({"resultType":"complete","content":[{"type":"text","text":format!("sha256:{digest}; bytes:{bytes}")}],
        "structuredContent":{"byteCount":bytes,"sha256":digest},"isError":false,"_meta":response_meta()}))
}
fn error_value(id:i64,code:i64,message:&str,data:Option<Value>)->Value {
    let mut e=json!({"code":code,"message":message});
    if let Some(data)=data { e["data"]=data; }
    json!({"jsonrpc":"2.0","id":id,"error":e})
}
fn error(id:i64,code:i64,message:&str,data:Option<Value>)->Result<Vec<u8>> {
    encode(&error_value(id,code,message,data))
}
fn invalid_params(id:i64)->Result<Vec<u8>> { error(id,-32602,"Invalid params",None) }
fn is_version(v:&str)->bool {
    v.len()==10 && v.bytes().enumerate().all(|(i,b)|if i==4||i==7 {b==b'-'} else {b.is_ascii_digit()})
}
// The sole actual fixed operation. No arguments or environmental inputs.
fn fixture_digest()->(usize,String) { (FIXTURE.len(),sha(FIXTURE)) }

// Private stateless protocol fixture, not a general server. Counts are local
// diagnostic observations; listing never grants access or dispatches a call.
#[derive(Default)]
struct FixtureServer { discovered:u8,listed:u8,invoked:u8 }
impl FixtureServer {
    fn dispatch(&mut self,raw:&[u8])->Result<Vec<u8>> {
        let mut env=object(decode(raw)?).ok_or(Fault::Wire)?;
        if env.remove("jsonrpc")!=Some(Wire::Text("2.0".into())) { return Err(Fault::Wire); }
        let Some(Wire::Int(id))=env.remove("id") else { return Err(Fault::Wire); };
        if id<=0 { return Err(Fault::Wire); } // fixture uses positive integer IDs only
        let method=env.remove("method").and_then(text).ok_or(Fault::Wire)?;
        let params=env.remove("params").and_then(object);
        if !env.is_empty() { return Err(Fault::Wire); }
        let Some(mut params)=params else { return invalid_params(id); };
        let Some(meta)=params.remove("_meta") else { return invalid_params(id); };
        let Wire::Object(fields)=&meta else { return invalid_params(id); };
        let Some(Wire::Text(version))=fields.get(META_VERSION) else { return invalid_params(id); };
        // Exact closed fixture metadata: clientInfo is descriptive, never
        // a security principal. Only bounded date-shaped version is echoed.
        if !is_version(version) || !same(&meta,&request_meta(version))? { return invalid_params(id); }
        if version!=PROTOCOL {
            return error(id,-32022,"Unsupported protocol version",
                Some(json!({"supported":[PROTOCOL],"requested":version})));
        }
        match method.as_str() {
            "server/discover" if params.is_empty()=>{
                let v=encode(&discover_result(id))?;
                self.discovered=self.discovered.checked_add(1).ok_or(Fault::Limit)?;Ok(v)
            }
            "tools/list" if params.is_empty()=>{
                let v=encode(&list_result(id)?)?;
                self.listed=self.listed.checked_add(1).ok_or(Fault::Limit)?;Ok(v)
            }
            "tools/call"=>{
                if params.remove("name")!=Some(Wire::Text(TOOL.into()))
                    || params.remove("arguments")!=Some(Wire::Object(BTreeMap::new()))
                    || !params.is_empty() { return invalid_params(id); }
                // Diagnostic attempt cap, not a protocol session or implied
                // permission. No public raw dispatch entry point exists.
                if self.invoked!=0 { return Err(Fault::Busy); }
                self.invoked=1;
                let (n,digest)=fixture_digest();
                encode(&call_result(id,n,&digest))
            }
            "server/discover"|"tools/list"=>invalid_params(id),
            _=>error(id,-32601,"Method not found",None),
        }
    }
}
fn fixed_rejection(got:&Wire,id:i64)->Result<bool> {
    for (code,msg) in [(-32602,"Invalid params"),(-32601,"Method not found")] {
        if same(got,&error_value(id,code,msg,None))? { return Ok(true); }
    }
    let Wire::Object(root)=got else { return Ok(false); };
    let Some(Wire::Object(e))=root.get("error") else { return Ok(false); };
    let Some(Wire::Object(data))=e.get("data") else { return Ok(false); };
    let Some(Wire::Text(version))=data.get("requested") else { return Ok(false); };
    if !is_version(version) || version==PROTOCOL { return Ok(false); }
    same(got,&error_value(id,-32022,"Unsupported protocol version",
        Some(json!({"supported":[PROTOCOL],"requested":version}))))
}
fn verify(raw:&[u8],expected:&Value)->Result<()> {
    let got=decode(raw)?;
    if same(&got,expected)? { return Ok(()); }
    let id=expected["id"].as_i64().ok_or(Fault::Wire)?;
    if fixed_rejection(&got,id)? { return Err(Fault::Rejected); }
    Err(Fault::UnexpectedResponse)
}
// Actual roundtrip over bounded UTF-8 records. Only AFTER duplicate-aware
// full exact validation may Value project the already verified response.
fn roundtrip(server:&mut FixtureServer,q:&Value,expected:&Value)->Result<Value> {
    let actual=server.dispatch(&encode(q)?)?;
    verify(&actual,expected)?;
    serde_json::from_slice(&actual).map_err(|_|Fault::Wire)
}
fn inspect_protocol(s:&mut FixtureServer,discover_id:i64,list_id:i64)->Result<String> {
    roundtrip(s,&request(discover_id,"server/discover",false),&discover_result(discover_id))?;
    let list=roundtrip(s,&request(list_id,"tools/list",false),&list_result(list_id)?)?;
    if (s.discovered,s.listed,s.invoked)!=(1,1,0) { return Err(Fault::UnexpectedResponse); }
    let actual=list.get("result").and_then(|v|v.get("tools"))
        .and_then(Value::as_array).and_then(|v|v.first()).ok_or(Fault::UnexpectedResponse)?;
    Ok(sha(&encode(actual)?))
}
struct Pending { marker:Arc<()>, generation:u64, descriptor_sha:String }
/// Move-only, nonserializable evidence of inspection. Never native permission.
pub struct Inspection {
    marker:Arc<()>,generation:u64,descriptor_sha:String,
    discovered:u8,listed:u8,invoked:u8,
}
impl Inspection {
    pub fn protocol(&self)->&'static str { PROTOCOL }
    pub fn transport(&self)->&'static str { TRANSPORT }
    pub fn tool_name(&self)->&'static str { TOOL }
    pub fn descriptor_sha256(&self)->&str { &self.descriptor_sha }
    pub fn discoveries(&self)->u8 { self.discovered }
    pub fn lists(&self)->u8 { self.listed }
    pub fn invocations(&self)->u8 { self.invoked }
}
/// Actual verified local diagnostic result only, not external MCP, stdio or
/// provider readiness. Receipt contains no caller data.
pub struct FixtureReceipt { discovered:u8,listed:u8,invoked:u8,byte_count:usize,digest:String }
impl FixtureReceipt {
    pub fn protocol(&self)->&'static str { PROTOCOL }
    pub fn transport(&self)->&'static str { TRANSPORT }
    pub fn tool_name(&self)->&'static str { TOOL }
    pub fn discoveries(&self)->u8 { self.discovered }
    pub fn lists(&self)->u8 { self.listed }
    pub fn invocations(&self)->u8 { self.invoked }
    pub fn byte_count(&self)->usize { self.byte_count }
    pub fn sha256(&self)->&str { &self.digest }
}
/// Future trusted local native owner must bind exact window and scope, hold
/// explicit positive consent, revalidate before execution and result, and
/// retire on close/rebind. Library itself cannot attest any such authority.
pub struct LocalDiagnostic { last_generation:u64,pending:Option<Pending> }
impl Default for LocalDiagnostic { fn default()->Self { Self::new() } }
impl LocalDiagnostic {
    pub fn new()->Self { Self{last_generation:0,pending:None} }
    pub fn inspect(&mut self)->Result<Inspection> {
        if self.pending.is_some() { return Err(Fault::Busy); }
        let generation=self.last_generation.checked_add(1).ok_or(Fault::Exhausted)?;
        let mut s=FixtureServer::default();
        let descriptor_sha=inspect_protocol(&mut s,1,2)?;
        let marker=Arc::new(());
        self.pending=Some(Pending{marker:marker.clone(),generation,descriptor_sha:descriptor_sha.clone()});
        self.last_generation=generation;
        Ok(Inspection{marker,generation,descriptor_sha,discovered:s.discovered,listed:s.listed,invoked:s.invoked})
    }
    fn matches(&self,i:&Inspection)->bool {
        self.pending.as_ref().is_some_and(|p|Arc::ptr_eq(&p.marker,&i.marker)
            && p.generation==i.generation && p.descriptor_sha==i.descriptor_sha
            && (i.discovered,i.listed,i.invoked)==(1,1,0))
    }
    pub fn cancel(&mut self,i:Inspection)->Result<()> {
        if !self.matches(&i) { return Err(Fault::Stale); }
        self.pending=None;Ok(())
    }
    /// Trusted native teardown, including a dropped inspection. No call and
    /// no generation reset.
    pub fn retire(&mut self) { self.pending=None; }
    /// Only after separate actual native confirmation. Matching inspection is
    /// consumed first, then fresh discover/list and one fixed operation. No
    /// renderer boolean, raw permission or automatic retry.
    pub fn run_fixture(&mut self,i:Inspection)->Result<FixtureReceipt> {
        if !self.matches(&i) { return Err(Fault::Stale); }
        self.pending=None;
        let mut s=FixtureServer::default();
        if inspect_protocol(&mut s,3,4)?!=i.descriptor_sha { return Err(Fault::Stale); }
        let actual=roundtrip(&mut s,&request(5,"tools/call",true),&call_result(5,EXPECTED_BYTES,EXPECTED_SHA))?;
        if (s.discovered,s.listed,s.invoked)!=(1,1,1) { return Err(Fault::UnexpectedResponse); }
        let byte_count=actual["result"]["structuredContent"]["byteCount"].as_u64()
            .and_then(|n|usize::try_from(n).ok()).ok_or(Fault::UnexpectedResponse)?;
        let digest=actual["result"]["structuredContent"]["sha256"].as_str()
            .ok_or(Fault::UnexpectedResponse)?.to_owned();
        Ok(FixtureReceipt{discovered:i.discovered+s.discovered,listed:i.listed+s.listed,
            invoked:s.invoked,byte_count,digest})
    }
}

/// Display-only metadata for the fixed built-in MCP fixture. This is not an
/// external catalog, provider readiness, consent, an inspection, or a run token.
/// Fingerprints hash the deterministic JSON encoding of the verified descriptor
/// and its two schemas, not the raw wire envelope.
pub struct FixtureCatalogDisplay {
    descriptor_sha:String,input_schema_sha:String,output_schema_sha:String,
    discovered:u8,listed:u8,invoked:u8,
}
impl FixtureCatalogDisplay {
    pub fn protocol(&self)->&'static str { PROTOCOL }
    pub fn transport(&self)->&'static str { TRANSPORT }
    pub fn tool_name(&self)->&'static str { TOOL }
    pub fn descriptor_sha256(&self)->&str { &self.descriptor_sha }
    pub fn input_schema_sha256(&self)->&str { &self.input_schema_sha }
    pub fn output_schema_sha256(&self)->&str { &self.output_schema_sha }
    pub fn discoveries(&self)->u8 { self.discovered }
    pub fn lists(&self)->u8 { self.listed }
    pub fn invocations(&self)->u8 { self.invoked }
}

fn fixture_display_projection(raw:&[u8],id:i64,counts:(u8,u8,u8))->Result<FixtureCatalogDisplay> {
    // Existing closed, bounded, duplicate-aware validation precedes any Value
    // projection. This private helper accepts only the one fixed list result.
    verify(raw,&list_result(id)?)?;
    if counts!=(1,1,0) { return Err(Fault::UnexpectedResponse); }
    let list:Value=serde_json::from_slice(raw).map_err(|_|Fault::Wire)?;
    let actual=list.get("result").and_then(|v|v.get("tools"))
        .and_then(Value::as_array).and_then(|v|v.first()).ok_or(Fault::UnexpectedResponse)?;
    if actual.get("name").and_then(Value::as_str)!=Some(TOOL) { return Err(Fault::UnexpectedResponse); }
    let input=actual.get("inputSchema").ok_or(Fault::UnexpectedResponse)?;
    let output=actual.get("outputSchema").ok_or(Fault::UnexpectedResponse)?;
    Ok(FixtureCatalogDisplay{
        descriptor_sha:sha(&encode(actual)?),
        input_schema_sha:sha(&encode(input)?),
        output_schema_sha:sha(&encode(output)?),
        discovered:counts.0,listed:counts.1,invoked:counts.2,
    })
}

/// Observe a fresh private fixed-fixture discover and list. No existing
/// LocalDiagnostic state is consulted or altered, and no tool is invoked.
/// The returned display type cannot be used to run the fixture.
pub fn inspect_fixture_catalog_for_display()->Result<FixtureCatalogDisplay> {
    let mut s=FixtureServer::default();
    roundtrip(&mut s,&request(1,"server/discover",false),&discover_result(1))?;
    let raw=s.dispatch(&encode(&request(2,"tools/list",false))?)?;
    fixture_display_projection(&raw,2,(s.discovered,s.listed,s.invoked))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn send(s:&mut FixtureServer,v:Value)->Value {
        let raw=s.dispatch(&encode(&v).unwrap()).unwrap();
        assert!(decode(&raw).is_ok());
        serde_json::from_slice(&raw).unwrap()
    }
    fn error_code(s:&mut FixtureServer,v:Value,code:i64) {
        let r=send(s,v);assert_eq!(r["error"]["code"],json!(code));assert!(r.get("result").is_none());
    }

    #[test]
    fn diagnostic_inspect_zero_invocations_then_actual_fixed_digest_once() {
        let mut d=LocalDiagnostic::new();let i=d.inspect().unwrap();
        assert_eq!((i.discoveries(),i.lists(),i.invocations()),(1,1,0));
        assert_eq!((i.protocol(),i.transport(),i.tool_name()),(PROTOCOL,TRANSPORT,TOOL));
        assert_eq!(i.descriptor_sha256(),sha(&encode(&descriptor().unwrap()).unwrap()));
        let r=d.run_fixture(i).unwrap();
        assert_eq!((r.discoveries(),r.lists(),r.invocations()),(2,2,1));
        assert_eq!((r.byte_count(),r.sha256()),(34,EXPECTED_SHA));
        assert_eq!((r.protocol(),r.transport(),r.tool_name()),(PROTOCOL,TRANSPORT,TOOL));
        assert!(d.pending.is_none());
        assert_eq!(d.inspect().unwrap().invocations(),0);
    }

    #[test]
    fn diagnostic_cancel_retire_busy_exhaustion_no_dispatch() {
        let mut d=LocalDiagnostic::new();let i=d.inspect().unwrap();
        assert!(matches!(d.inspect(),Err(Fault::Busy)));d.cancel(i).unwrap();
        let stale=d.inspect().unwrap();d.retire();
        let now=d.inspect().unwrap();
        assert!(matches!(d.run_fixture(stale),Err(Fault::Stale)));assert_eq!(now.invocations(),0);
        d.cancel(now).unwrap();d.last_generation=u64::MAX;
        assert!(matches!(d.inspect(),Err(Fault::Exhausted)));assert!(d.pending.is_none());
    }

    #[test]
    fn diagnostic_cross_slot_stale_cancel_cannot_affect_current() {
        let mut a=LocalDiagnostic::new();let mut b=LocalDiagnostic::new();
        let ai=a.inspect().unwrap();let bi=b.inspect().unwrap();
        assert!(matches!(a.run_fixture(bi),Err(Fault::Stale)));
        assert_eq!(a.run_fixture(ai).unwrap().invocations(),1);b.retire();
        let stale=b.inspect().unwrap();b.retire();let now=b.inspect().unwrap();
        assert!(matches!(b.cancel(stale),Err(Fault::Stale)));
        assert_eq!(b.run_fixture(now).unwrap().invocations(),1);
    }

    #[test]
    fn diagnostic_actual_modern_discover_list_closed_private_no_call() {
        let mut s=FixtureServer::default();
        let d=send(&mut s,request(1,"server/discover",false));
        assert_eq!(d["result"]["supportedVersions"],json!([PROTOCOL]));
        assert_eq!(d["result"]["capabilities"],json!({"tools":{}}));
        let l=send(&mut s,request(2,"tools/list",false));
        assert_eq!(l["result"]["tools"],json!([descriptor().unwrap()]));
        for r in [d,l] {
            assert_eq!(r["result"]["resultType"],"complete");
            assert_eq!(r["result"]["ttlMs"],0);assert_eq!(r["result"]["cacheScope"],"private");
            assert!(r["result"].get("nextCursor").is_none());
        }
        assert_eq!((s.discovered,s.listed,s.invoked),(1,1,0));
    }

    #[test]
    fn diagnostic_unsupported_modern_version_and_missing_meta_no_fallback() {
        let mut s=FixtureServer::default();
        let mut q=request(1,"tools/call",true);q["params"]["_meta"][META_VERSION]=json!("2025-11-25");
        let r=send(&mut s,q);
        assert_eq!(r["error"]["code"],-32022);
        assert_eq!(r["error"]["data"],json!({"supported":[PROTOCOL],"requested":"2025-11-25"}));
        for key in [META_VERSION,META_CAPS,META_CLIENT] {
            let mut q=request(1,"tools/call",true);
            q["params"]["_meta"].as_object_mut().unwrap().remove(key);
            error_code(&mut s,q,-32602);
        }
        let mut q=request(1,"tools/call",true);q["params"]["_meta"]=json!([]);
        error_code(&mut s,q,-32602);
        let mut q=request(1,"tools/call",true);q["params"]["_meta"][META_CAPS]=json!({"sampling":{}});
        error_code(&mut s,q,-32602);
        let mut q=request(1,"tools/call",true);q["params"]["_meta"][META_VERSION]=json!("invalid");
        error_code(&mut s,q,-32602);assert_eq!((s.discovered,s.listed,s.invoked),(0,0,0));
    }

    #[test]
    fn diagnostic_methods_and_arguments_fixed_no_external_access() {
        let mut s=FixtureServer::default();
        for m in ["initialize","resources/read","prompts/get","sampling/createMessage","mcp/add","tools/other"] {
            error_code(&mut s,request(1,m,false),-32601);
        }
        for key in ["cursor","url","token","command","path"] {
            let mut q=request(1,"tools/list",false);q["params"][key]=json!("not allowed");
            error_code(&mut s,q,-32602);
        }
        for v in [json!({"input":"arbitrary"}),json!([]),json!(null)] {
            let mut q=request(1,"tools/call",true);q["params"]["arguments"]=v;
            error_code(&mut s,q,-32602);
        }
        let mut q=request(1,"tools/call",true);q["params"]["name"]=json!("other");
        error_code(&mut s,q,-32602);
        let mut q=request(1,"tools/call",true);q["params"].as_object_mut().unwrap().remove("arguments");
        error_code(&mut s,q,-32602);assert_eq!((s.discovered,s.listed,s.invoked),(0,0,0));
    }

    #[test]
    fn diagnostic_raw_duplicate_escape_equivalent_keys_and_envelopes_reject() {
        let mut s=FixtureServer::default();
        let good=String::from_utf8(encode(&request(1,"tools/call",true)).unwrap()).unwrap();
        for bad in [
            good.replacen(r#""id":1"#,r#""id":1,"id":1"#,1),
            good.replacen(r#""arguments":{}"#,r#""arguments":{"x":1,"\u0078":2}"#,1),
            good.replacen(r#""name":"fixture_digest""#,r#""name":"fixture_digest","name":"fixture_digest""#,1),
            format!("{good}{{}}"),format!("[{good}]"),
            good.replacen(r#""jsonrpc":"2.0""#,r#""jsonrpc":"1.0""#,1),
            good.replacen(r#""id":1"#,r#""id":null"#,1),
        ] {
            assert_ne!(bad,good);assert!(s.dispatch(bad.as_bytes()).is_err());
        }
        assert_eq!(s.invoked,0);
    }

    #[test]
    fn diagnostic_wire_bounds_depth_nodes_strings_and_id() {
        let mut s=FixtureServer::default();
        assert!(matches!(s.dispatch(&vec![b'x';MAX_FRAME+1]),Err(Fault::Limit)));
        let deep=format!("{}0{}","[".repeat(20),"]".repeat(20));
        assert!(decode(deep.as_bytes()).is_err());
        let fields=format!("{{{}}}",(0..17).map(|n|format!(r#""k{n}":0"#)).collect::<Vec<_>>().join(","));
        assert!(decode(fields.as_bytes()).is_err());
        let wide=json!((0..16).map(|_|vec![0;16]).collect::<Vec<_>>());
        assert!(decode(&encode(&wide).unwrap()).is_err());
        assert!(decode(&encode(&json!("x".repeat(MAX_STRING+1))).unwrap()).is_err());
        let mut q=request(0,"tools/call",true);assert!(s.dispatch(&encode(&q).unwrap()).is_err());
        q["id"]=json!(u64::MAX);assert!(s.dispatch(&encode(&q).unwrap()).is_err());
        assert_eq!(s.invoked,0);
    }

    #[test]
    fn diagnostic_receipt_requires_exact_id_complete_schema_digest_and_no_error() {
        let want=call_result(5,EXPECTED_BYTES,EXPECTED_SHA);
        assert_eq!(verify(&encode(&want).unwrap(),&want),Ok(()));
        for k in 0..8 {
            let mut b=want.clone();
            match k {
                0=>b["id"]=json!(6),1=>b["result"]["isError"]=json!(true),
                2=>b["result"]["resultType"]=json!("input_required"),
                3=>b["result"]["structuredContent"]["sha256"]=json!("wrong"),
                4=>b["result"]["structuredContent"]["byteCount"]=json!(35),
                5=>b["result"]["content"]=json!([]),6=>b["result"]["additional"]=json!(true),
                _=>b["result"]["_meta"]=json!({}),
            }
            assert_eq!(verify(&encode(&b).unwrap(),&want),Err(Fault::UnexpectedResponse));
        }
        let raw=String::from_utf8(encode(&want).unwrap()).unwrap()
            .replacen(r#""isError":false"#,r#""isError":false,"isError":true"#,1);
        assert_eq!(verify(raw.as_bytes(),&want),Err(Fault::Wire));
        assert_eq!(verify(&error(5,-32602,"Invalid params",None).unwrap(),&want),Err(Fault::Rejected));
        assert_eq!(verify(&error(6,-32602,"Invalid params",None).unwrap(),&want),Err(Fault::UnexpectedResponse));
        assert_eq!(verify(&error(5,-32602,"raw diagnostic not allowed",None).unwrap(),&want),Err(Fault::UnexpectedResponse));
        let mut mixed=want.clone();mixed["error"]=json!({"code":-32602,"message":"Invalid params"});
        assert_eq!(verify(&encode(&mixed).unwrap(),&want),Err(Fault::UnexpectedResponse));
    }

    #[test]
    fn diagnostic_discovery_list_forged_capability_partial_extra_tool_reject() {
        let d=discover_result(1);
        for v in [json!({}),json!({"tools":{},"resources":{}})] {
            let mut b=d.clone();b["result"]["capabilities"]=v;
            assert_eq!(verify(&encode(&b).unwrap(),&d),Err(Fault::UnexpectedResponse));
        }
        let l=list_result(2).unwrap();
        let mut extra=l.clone();extra["result"]["tools"].as_array_mut().unwrap().push(descriptor().unwrap());
        assert_eq!(verify(&encode(&extra).unwrap(),&l),Err(Fault::UnexpectedResponse));
        let mut partial=l.clone();partial["result"]["nextCursor"]=json!("other");
        assert_eq!(verify(&encode(&partial).unwrap(),&l),Err(Fault::UnexpectedResponse));
        let mut shared=l.clone();shared["result"]["cacheScope"]=json!("public");
        assert_eq!(verify(&encode(&shared).unwrap(),&l),Err(Fault::UnexpectedResponse));
        let mut unlocked=l.clone();unlocked["result"]["tools"][0]["inputSchema"]["additionalProperties"]=json!(true);
        assert_eq!(verify(&encode(&unlocked).unwrap(),&l),Err(Fault::UnexpectedResponse));
    }

    #[test]
    fn diagnostic_fixed_handler_golden_stateless_private_invocation_no_repeat() {
        assert_eq!(fixture_digest(),(EXPECTED_BYTES,EXPECTED_SHA.to_owned()));
        let mut s=FixtureServer::default();
        // Protocol metadata/list is not an authorization state. Only private
        // code can reach dispatch; public LocalDiagnostic requires inspection.
        let actual=send(&mut s,request(4,"tools/call",true));
        assert_eq!(actual,call_result(4,EXPECTED_BYTES,EXPECTED_SHA));
        assert_eq!((s.discovered,s.listed,s.invoked),(0,0,1));
        assert!(matches!(s.dispatch(&encode(&request(5,"tools/call",true)).unwrap()),Err(Fault::Busy)));
        assert_eq!(s.invoked,1);
    }
}

#[cfg(test)]
mod fixture_catalog_display_tests {
    use super::*;

    #[test]
    fn fixture_catalog_display_reports_exact_builtin_metadata_without_invocation() {
        let display=inspect_fixture_catalog_for_display().unwrap();
        assert_eq!(display.protocol(),"2026-07-28");
        assert_eq!(display.transport(),"built-in in-memory MCP protocol self-test");
        assert_eq!(display.tool_name(),"fixture_digest");
        assert_eq!((display.discoveries(),display.lists(),display.invocations()),(1,1,0));
        // Independent golden compact, recursively key-sorted JSON fingerprints
        // from the fixed descriptor and schemas, not derived from this response.
        assert_eq!(display.descriptor_sha256(),"e4a609c7a338cae03095005933ae5eea2245f40452b39180c739b9c320be7d4f");
        assert_eq!(display.input_schema_sha256(),"99334726611ccf58a148b0814696bfa6fe08c1b2d027e946beccf5a74331c9aa");
        assert_eq!(display.output_schema_sha256(),"dd5f7d17d9276cc6ec1d26c551759843636188cabffbad53e6a2c85f552bf6d0");
    }

    #[test]
    fn fixture_catalog_display_refuses_closed_malformed_wires_or_invoked_count() {
        let want=list_result(2).unwrap();
        let good=encode(&want).unwrap();
        let text=String::from_utf8(good.clone()).unwrap();
        for malformed in [
            text.replacen(r#""id":2"#,r#""id":2,"id":2"#,1),
            text.replacen(r#""additionalProperties":false"#,
                r#""additionalProperties":false,"additional\u0050roperties":false"#,1),
            format!("{text}{{}}"),
        ] {
            assert_ne!(malformed,text);
            assert!(matches!(fixture_display_projection(malformed.as_bytes(),2,(1,1,0)),Err(Fault::Wire)));
        }
        assert!(matches!(fixture_display_projection(&[0xff],2,(1,1,0)),Err(Fault::Wire)));
        assert!(matches!(fixture_display_projection(&vec![b'x';MAX_FRAME+1],2,(1,1,0)),Err(Fault::Limit)));
        for variant in 0..8 {
            let mut bad=want.clone();
            match variant {
                0=>bad["id"]=json!(3),
                1=>bad["result"]["tools"].as_array_mut().unwrap().push(descriptor().unwrap()),
                2=>bad["result"]["tools"][0]["inputSchema"]["additionalProperties"]=json!(true),
                3=>bad["result"]["tools"][0]["outputSchema"]["required"]=json!([]),
                4=>bad["result"]["resultType"]=json!("partial"),
                5=>bad["result"]["nextCursor"]=json!("other"),
                6=>bad["result"]["cacheScope"]=json!("public"),
                _=>bad["result"]["tools"][0]["name"]=json!("unexpected"),
            }
            assert!(matches!(fixture_display_projection(&encode(&bad).unwrap(),2,(1,1,0)),Err(Fault::UnexpectedResponse)));
        }
        for counts in [(1,1,1),(0,1,0),(1,0,0),(2,1,0),(1,2,0)] {
            assert!(matches!(fixture_display_projection(&good,2,counts),Err(Fault::UnexpectedResponse)));
        }
        let rejected=error(2,-32602,"Invalid params",None).unwrap();
        assert!(matches!(fixture_display_projection(&rejected,2,(1,1,0)),Err(Fault::Rejected)));
        assert!(fixture_display_projection(&good,2,(1,1,0)).is_ok());
    }

    #[test]
    fn fixture_catalog_display_never_touches_existing_pending_inspection() {
        let mut existing=LocalDiagnostic::new();
        let original=existing.inspect().unwrap();
        let generation=existing.last_generation;
        let display=inspect_fixture_catalog_for_display().unwrap();
        assert_eq!((display.discoveries(),display.lists(),display.invocations()),(1,1,0));
        assert_eq!(original.invocations(),0);
        assert_eq!(display.descriptor_sha256(),original.descriptor_sha256());
        assert_eq!(existing.last_generation,generation);
        assert!(existing.matches(&original));
        assert!(matches!(existing.inspect(),Err(Fault::Busy)));
        assert_eq!(inspect_fixture_catalog_for_display().unwrap().invocations(),0);
        assert!(existing.matches(&original));
        existing.cancel(original).unwrap();
        let next=existing.inspect().unwrap();
        assert_eq!(existing.last_generation,generation+1);
        assert_eq!(next.invocations(),0);
        existing.cancel(next).unwrap();
    }
}
