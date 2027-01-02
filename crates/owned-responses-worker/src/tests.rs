//! Only fake credentials, synthetic exact TCP loopback routes, and fixed
//! protocol input. No DNS/outbound model/native app/tool execution.
use crate::{ipc::{self, Authority, CALL_BATCH, CONFIGURED, CONFIGURE, ERROR, FINAL, HELLO,
    READY, RESULTS, SECRET, SECRET_ACCEPTED, START}, route::{Route, Secret},
    Failure, MAX_FRAME, MAX_READ, MAX_SNAPSHOT, PROTOCOL};
use serde_json::{json, Value};
use std::{io::{Cursor, Read, Write}, net::{SocketAddr, TcpListener, TcpStream},
    sync::atomic::{AtomicUsize, Ordering}, thread::{self, JoinHandle}, time::{Duration, Instant}};
use zeroize::Zeroizing;

const LEASE: &str = "a123456789abcdef0123456789abcdef";
const RESOURCE: &str = "b123456789abcdef0123456789abcdef";
const MODEL: &str = "fixture/model";
const FAKE: &str = "fake-fixture-not-a-credential-V1";

fn frame(buf: &mut Vec<u8>, tag: u8, bytes: &[u8]) {
    buf.extend_from_slice(&((bytes.len() + 1) as u32).to_be_bytes());
    buf.push(tag);
    buf.extend_from_slice(bytes);
}

fn framed(buf: &mut Vec<u8>, tag: u8, value: Value) {
    frame(buf, tag, &serde_json::to_vec(&value).unwrap());
}

fn hello() -> Vec<u8> {
    let mut buf = Vec::new();
    framed(&mut buf, HELLO, json!({"protocol":PROTOCOL,"lease_id":LEASE}));
    buf
}

fn config(origin: &str, addresses: &[&str]) -> Vec<u8> {
    let mut buf = hello();
    framed(&mut buf, CONFIGURE, json!({"lease_id":LEASE,"generation":7,"origin":origin,
        "addresses":addresses,"model":MODEL}));
    buf
}

fn start(buf: &mut Vec<u8>, len: u32) {
    frame(buf, SECRET, FAKE.as_bytes());
    framed(buf, START, json!({"lease_id":LEASE,"generation":7,"resource_id":RESOURCE,
        "byte_len":len,"question":"Read the approved snapshot if needed."}));
}

fn results(buf: &mut Vec<u8>, round: u8, entries: &[(&str, &str)]) {
    framed(buf, RESULTS, json!({"lease_id":LEASE,"generation":7,"round":round,
        "entries":entries.iter().map(|(id,text)| json!({"call_id":id,"text":text})).collect::<Vec<_>>()}));
}

fn decode_frames(bytes: &[u8]) -> Vec<(u8, Value)> {
    let mut cur = Cursor::new(bytes);
    let mut out = Vec::new();
    while (cur.position() as usize) < bytes.len() {
        let mut raw_len = [0;4];
        cur.read_exact(&mut raw_len).unwrap();
        let len = u32::from_be_bytes(raw_len) as usize;
        assert!((1..=MAX_FRAME+1).contains(&len));
        let mut raw = vec![0;len];
        cur.read_exact(&mut raw).unwrap();
        out.push((raw[0], serde_json::from_slice(&raw[1..]).unwrap()));
    }
    out
}

fn tags(frames: &[(u8, Value)]) -> Vec<u8> {
    frames.iter().map(|x| x.0).collect()
}
fn reject(frames: &[(u8, Value)], expected: Failure) {
    assert_eq!(frames.last().unwrap(), &(ERROR, json!({"code":expected.code()})));
    assert!(!frames.iter().any(|x| x.0 == FINAL));
}

fn complete(id: &str, items: Vec<Value>) -> Value {
    json!({"id":id,"object":"response","status":"completed","model":MODEL,"error":null,
        "incomplete_details":null,"output":items})
}
fn message(id: &str, text: &str) -> Value {
    json!({"id":id,"type":"message","status":"completed","role":"assistant",
        "content":[{"type":"output_text","text":text,"annotations":[]}]})
}
fn call(id: &str, cid: &str, offset: u32, length: u32) -> Value {
    json!({"id":id,"type":"function_call","status":"completed","name":"read_snapshot",
        "call_id":cid,"arguments":json!({"resource_id":RESOURCE,"offset":offset,"length":length}).to_string()})
}

fn fixed(value: &Value) -> Vec<u8> {
    raw_fixed("200 OK", "application/json", &serde_json::to_vec(value).unwrap(), "")
}
fn raw_fixed(status: &str, media: &str, body: &[u8], extras: &str) -> Vec<u8> {
    let mut bytes = format!("HTTP/1.1 {status}\r\nContent-Type: {media}\r\nContent-Length: {}\r\nConnection: close\r\n{extras}\r\n",body.len()).into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

fn read_request(stream: &mut TcpStream) -> (String, Value) {
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut header_bytes = Vec::new();
    while !header_bytes.ends_with(b"\r\n\r\n") {
        let mut b = [0;1];
        stream.read_exact(&mut b).unwrap();
        header_bytes.push(b[0]);
        assert!(header_bytes.len() <= 16*1024);
    }
    let header = String::from_utf8(header_bytes).unwrap();
    let mut lines = header.split("\r\n");
    let first = lines.next().unwrap();
    assert_eq!(first, "POST /v1/responses HTTP/1.1");
    let lower = lines.filter(|s| !s.is_empty()).map(|s| {
        let (name,val) = s.split_once(':').unwrap();
        (name.to_ascii_lowercase(),val.trim().to_owned())
    }).collect::<Vec<_>>();
    let values = |name: &str| lower.iter().filter(|(n,_)| n == name).map(|(_,v)| v.as_str()).collect::<Vec<_>>();
    assert_eq!(values("authorization"), [format!("Bearer {FAKE}").as_str()]);
    assert_eq!(values("accept-encoding"), ["identity"]);
    assert_eq!(values("content-type"), ["application/json"]);
    assert_eq!(values("connection"), ["close"]);
    assert!(values("transfer-encoding").is_empty());
    let content_length = values("content-length");
    assert_eq!(content_length.len(),1);
    let size = content_length[0].parse::<usize>().unwrap();
    assert!((1..=MAX_FRAME).contains(&size));
    let mut body = vec![0;size];
    stream.read_exact(&mut body).unwrap();
    assert!(!body.windows(FAKE.len()).any(|x|x==FAKE.as_bytes()));
    (header,serde_json::from_slice(&body).unwrap())
}

fn accept(listener: &TcpListener, timeout: Duration) -> Option<TcpStream> {
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((s,_)) => return Some(s),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return None,
            Err(e) => panic!("fixture listener failed: {:?}",e.kind()),
        }
    }
}

struct Fixture {
    addr: SocketAddr,
    join: JoinHandle<Vec<Value>>,
}
impl Fixture {
    fn new(replies: Vec<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let join = thread::spawn(move || {
            let mut seen = Vec::new();
            for reply in replies {
                let mut conn = accept(&listener,Duration::from_secs(3)).expect("expected exact synthetic POST");
                let (_,body) = read_request(&mut conn);
                seen.push(body);
                conn.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
                // Malformed response tests may deliberately abort the client.
                let _ = conn.write_all(&reply);
            }
            assert!(accept(&listener,Duration::from_millis(50)).is_none(),"extra/retried POST");
            seen
        });
        Self { addr, join }
    }
    fn route(&self) -> Route { Route::fixture(self.addr,false) }
    fn input(&self, len: u32) -> Vec<u8> {
        let mut buf = config(self.route().fixture_origin(), &["127.0.0.1"]);
        start(&mut buf,len);
        buf
    }
    fn run(self, input: Vec<u8>) -> (crate::Result<()>, Vec<(u8,Value)>, Vec<Value>) {
        let route = self.route();
        let mut output = Vec::new();
        let result = ipc::serve(Cursor::new(input),&mut output,Authority::Synthetic(route));
        assert!(!output.windows(FAKE.len()).any(|x| x == FAKE.as_bytes()));
        (result,decode_frames(&output),self.join.join().unwrap())
    }
}

#[test]
fn shipping_stdio_gates_valid_route_before_secret_or_network() {
    let valid = config("https://api.example.net",&["1.1.1.1"]);
    let len = valid.len();
    let mut input = valid;
    start(&mut input,12); // deliberately unread
    let mut cursor = Cursor::new(input);
    let mut output = Vec::new();
    assert!(!crate::run_stdio(&mut cursor,&mut output));
    assert_eq!(cursor.position() as usize,len);
    let frames = decode_frames(&output);
    assert_eq!(tags(&frames),[READY,ERROR]);
    reject(&frames,Failure::HostIntegrationRequired);
}

#[test]
fn route_requires_canonical_public_dns_origin_and_entire_pinned_set() {
    let ok = ["1.1.1.1".to_owned(),"2606:4700:4700::1111".to_owned()];
    assert!(Route::approved("https://api.example.net",&ok).is_ok());
    assert!(Route::approved("https://api.example.net:8443",&ok).is_ok());
    for origin in ["http://api.example.net","https://api.example.net:443",
        "https://api.example.net:0443","https://api.example.net:0",
        "https://api.example.net/","https://api.example.net/v1","https://api.example.net?x",
        "https://api.example.net#x","https://user@api.example.net","https://Api.example.net",
        "https://localhost","https://foo.local","https://foo.internal","https://foo.invalid",
        "https://127.0.0.1","https://[::1]","https://api.example.net.",
        "https://foo..com","https://foo.123","https://-foo.com","https://foo-.com"] {
        assert!(Route::approved(origin,&ok).is_err(),"{origin}");
    }
    for ip in ["0.1.2.3","10.1.2.3","100.64.0.1","127.0.0.1","169.254.169.254","172.16.0.1",
        "192.0.0.1","192.0.2.1","192.168.1.1","192.88.99.1","198.18.0.1","198.51.100.1",
        "203.0.113.1","224.0.0.1","240.0.0.1","255.255.255.255","168.63.129.16",
        "::1","::ffff:1.1.1.1","64:ff9b::101:101","fc00::1","fe80::1","ff00::1","2001::1",
        "2001:db8::1","2002::1","3fff::1","2606:4700:4700:0:0:0:0:1111"] {
        let mixed = [ok[0].clone(),ip.to_owned()];
        assert!(Route::approved("https://api.example.net",&mixed).is_err(),"{ip}");
    }
    assert!(Route::approved("https://api.example.net",&[]).is_err());
    assert!(Route::approved("https://api.example.net",&[ok[0].clone(),ok[0].clone()]).is_err());
    let many = (1..=17).map(|i|format!("1.1.1.{i}")).collect::<Vec<_>>();
    assert!(Route::approved("https://api.example.net",&many).is_err());
}

#[test]
fn strict_json_rejects_duplicate_nested_members_trailing_and_array_config() {
    for bytes in [b"{\"a\":1,\"a\":2}".as_slice(),b"{\"a\":{\"b\":1,\"b\":2}}",
        b"{\"a\":[{\"b\":1,\"b\":2}]}",b"{\"a\":1} null"] {
        assert!(ipc::closed_json(bytes).is_err());
    }
    let mut input = hello();
    framed(&mut input,CONFIGURE,json!([LEASE,7,"https://api.example.net",["1.1.1.1"],MODEL]));
    let mut out=Vec::new();
    assert!(!crate::run_stdio(Cursor::new(input),&mut out));
    reject(&decode_frames(&out),Failure::Protocol);
}

#[test]
fn frame_length_tag_truncation_and_secret_cap_fail_before_payload_read() {
    let mut huge=Cursor::new(((MAX_FRAME+2) as u32).to_be_bytes().to_vec());
    assert_eq!(ipc::read_frame(&mut huge,HELLO,MAX_FRAME).unwrap_err(),Failure::Frame);
    assert_eq!(huge.position(),4);
    let mut secret=Cursor::new(((ipc::MAX_SECRET+2) as u32).to_be_bytes().to_vec());
    assert_eq!(ipc::read_frame(&mut secret,SECRET,ipc::MAX_SECRET).unwrap_err(),Failure::Frame);
    assert_eq!(secret.position(),4);
    let mut wrong=Cursor::new([0,0,0,4,CONFIGURE,1,2,3]);
    assert_eq!(ipc::read_frame(&mut wrong,HELLO,MAX_FRAME).unwrap_err(),Failure::Protocol);
    assert_eq!(wrong.position(),5);
    let mut short=Cursor::new([0,0,0,4,HELLO,1,2]);
    assert_eq!(ipc::read_frame(&mut short,HELLO,MAX_FRAME).unwrap_err(),Failure::Frame);
}

#[test]
fn bearer_ingress_is_closed_and_exact() {
    for bad in [b"".as_slice(),b"abc\n",b"abc def",b"abc:def",b"abc=def",b"=",b"\xff"] {
        assert!(Secret::new(Zeroizing::new(bad.to_vec())).is_err());
    }
    let key=Secret::new(Zeroizing::new(FAKE.as_bytes().to_vec())).unwrap();
    assert!(key.contains(format!("x{FAKE}y").as_bytes()));
    assert!(!key.contains(b"other"));
}

#[test]
fn synthetic_three_round_ordered_tool_history_and_terminal() {
    let first=complete("r1",vec![message("m1","private provisional"),call("f1","c1",0,3),call("f2","c2",3,3)]);
    let second=complete("r2",vec![call("f3","c3",6,3)]);
    let final_msg=complete("r3",vec![message("m3","Final result.")]);
    let fixture=Fixture::new(vec![fixed(&first),fixed(&second),fixed(&final_msg)]);
    let mut input=fixture.input(9);
    results(&mut input,1,&[("c1","abc"),("c2","def")]);
    results(&mut input,2,&[("c3","ghi")]);
    let (result,frames,requests)=fixture.run(input);
    assert_eq!(result,Ok(()));
    assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,CALL_BATCH,CALL_BATCH,FINAL]);
    assert_eq!(frames[3].1["calls"],json!([{"call_id":"c1","offset":0,"length":3},{"call_id":"c2","offset":3,"length":3}]));
    assert_eq!(frames[4].1["calls"],json!([{"call_id":"c3","offset":6,"length":3}]));
    assert_eq!(frames[5].1,json!({"lease_id":LEASE,"generation":7,"round":3,"response_id":"r3","model":MODEL,
        "resource_id":RESOURCE,"read_bytes":9,"text":"Final result."}));
    assert!(!frames.iter().any(|x|x.1.to_string().contains("private provisional")));
    assert_eq!(requests.len(),3);
    for request in &requests {
        assert_eq!(request["model"],MODEL);
        assert_eq!(request["stream"],false);
        assert_eq!(request["store"],false);
        assert_eq!(request["parallel_tool_calls"],false);
        assert_eq!(request["tools"].as_array().unwrap().len(),1);
        assert_eq!(request["tools"][0]["name"],"read_snapshot");
        assert!(request.get("previous_response_id").is_none());
    }
    let a=requests[0]["input"].as_array().unwrap();
    let b=requests[1]["input"].as_array().unwrap();
    let c=requests[2]["input"].as_array().unwrap();
    assert_eq!(a.len(),1);
    assert_eq!(&b[0..1],a.as_slice());
    assert_eq!(b[1],first["output"][0]);
    assert_eq!(b[2]["call_id"],"c1");
    assert_eq!(b[3]["call_id"],"c2");
    assert_eq!(b[4],json!({"type":"function_call_output","call_id":"c1","output":"abc"}));
    assert_eq!(b[5],json!({"type":"function_call_output","call_id":"c2","output":"def"}));
    assert_eq!(&c[0..6],b.as_slice());
    assert_eq!(c[6]["call_id"],"c3");
    assert_eq!(c[7],json!({"type":"function_call_output","call_id":"c3","output":"ghi"}));
}

#[test]
fn synthetic_complete_chunked_tool_free_response() {
    let value=complete("r1",vec![message("m1","Done.")]);
    let body=serde_json::to_vec(&value).unwrap();
    let mut reply=b"HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
    for part in body.chunks(30) {
        reply.extend_from_slice(format!("{:x}\r\n",part.len()).as_bytes());
        reply.extend_from_slice(part);
        reply.extend_from_slice(b"\r\n");
    }
    reply.extend_from_slice(b"0\r\n\r\n");
    let fixture=Fixture::new(vec![reply]);
    let input=fixture.input(3);
    let (result,frames,requests)=fixture.run(input);
    assert_eq!(result,Ok(()));
    assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,FINAL]);
    assert_eq!(frames[3].1["text"],"Done.");
    assert_eq!(frames[3].1["read_bytes"],0);
    assert_eq!(requests.len(),1);
}

fn response_rejected(value: Value) {
    let fixture=Fixture::new(vec![fixed(&value)]);
    let input=fixture.input(8);
    let (result,frames,requests)=fixture.run(input);
    assert_eq!(result,Err(Failure::Response));
    assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);
    reject(&frames,Failure::Response);
    assert_eq!(requests.len(),1);
}

#[test]
fn incomplete_root_model_mismatch_and_unknown_item_never_emit_partial_call() {
    let mut incomplete=complete("r1",vec![call("f1","c1",0,2)]);
    incomplete["status"]=json!("incomplete");
    response_rejected(incomplete);
    let mut wrong_model=complete("r1",vec![call("f1","c1",0,2)]);
    wrong_model["model"]=json!("another-model");
    response_rejected(wrong_model);
    let mut wrong=call("f2","c2",0,2);
    wrong["name"]=json!("execute_shell");
    response_rejected(complete("r1",vec![call("f1","c1",0,2),wrong]));
    let mut wrong_type=call("f2","c2",0,2);
    wrong_type["type"]=json!("web_search_call");
    response_rejected(complete("r1",vec![call("f1","c1",0,2),wrong_type]));
}

#[test]
fn malformed_duplicate_out_of_scope_args_reject_complete_batch() {
    for args in [format!("{{\"resource_id\":\"{RESOURCE}\",\"offset\":0,\"offset\":1,\"length\":2}}"),
        format!("{{\"resource_id\":\"{RESOURCE}\",\"offset\":7,\"length\":2}}"),
        format!("{{\"resource_id\":\"{RESOURCE}\",\"offset\":0,\"length\":{}}}",MAX_READ+1),
        format!("{{\"resource_id\":\"{RESOURCE}\",\"offset\":0,\"length\":0}}"),
        format!("{{\"resource_id\":\"{LEASE}\",\"offset\":0,\"length\":2}}"),
        format!("{{\"resource_id\":\"{RESOURCE}\",\"offset\":0,\"length\":2,\"path\":\"x\"}}"),
        format!("[\"{RESOURCE}\",0,2]"),
        format!("{{\"resource_id\":\"{RESOURCE}\",\"offset\":0.0,\"length\":2}}")] {
        let mut bad=call("f2","c2",0,2);
        bad["arguments"]=json!(args);
        response_rejected(complete("r1",vec![call("f1","c1",0,2),bad]));
    }
}

#[test]
fn duplicate_identity_across_rounds_blocks_second_batch() {
    for (rid,iid,cid) in [("r1","f2","c2"),("r2","f1","c2"),("r2","f2","c1")] {
        let fixture=Fixture::new(vec![fixed(&complete("r1",vec![call("f1","c1",0,2)])),
            fixed(&complete(rid,vec![call(iid,cid,2,2)]))]);
        let mut input=fixture.input(4);
        results(&mut input,1,&[("c1","ab")]);
        let (result,frames,requests)=fixture.run(input);
        assert_eq!(result,Err(Failure::Response));
        assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,CALL_BATCH,ERROR]);
        assert_eq!(requests.len(),2);
    }
}

#[test]
fn duplicate_identity_within_batch_and_unfinished_item_no_call() {
    response_rejected(complete("r1",vec![call("f1","c1",0,2),call("f1","c2",2,2)]));
    response_rejected(complete("r1",vec![call("f1","c1",0,2),call("f2","c1",2,2)]));
    let mut unfinished=call("f2","c2",2,2);
    unfinished["status"]=json!("in_progress");
    response_rejected(complete("r1",vec![call("f1","c1",0,2),unfinished]));
}

#[test]
fn reordered_wrong_length_wrong_lease_partial_and_eof_results_never_post_again() {
    for (round,lease,generation,entries) in [
        (1,LEASE,7,json!([{"call_id":"c2","text":"cd"},{"call_id":"c1","text":"ab"}])),
        (1,LEASE,7,json!([{"call_id":"c1","text":"a"},{"call_id":"c2","text":"cd"}])),
        (1,RESOURCE,7,json!([{"call_id":"c1","text":"ab"},{"call_id":"c2","text":"cd"}])),
        (1,LEASE,8,json!([{"call_id":"c1","text":"ab"},{"call_id":"c2","text":"cd"}])),
        (2,LEASE,7,json!([{"call_id":"c1","text":"ab"},{"call_id":"c2","text":"cd"}])),
        (1,LEASE,7,json!([{"call_id":"c1","text":"ab"}])),
        (1,LEASE,7,json!([["c1","ab"],{"call_id":"c2","text":"cd"}])),
    ] {
        let fixture=Fixture::new(vec![fixed(&complete("r1",vec![call("f1","c1",0,2),call("f2","c2",2,2)]))]);
        let mut input=fixture.input(4);
        framed(&mut input,RESULTS,json!({"lease_id":lease,"generation":generation,"round":round,"entries":entries}));
        let (result,frames,requests)=fixture.run(input);
        assert_eq!(result,Err(Failure::Results));
        assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,CALL_BATCH,ERROR]);
        assert_eq!(requests.len(),1);
    }
    let fixture=Fixture::new(vec![fixed(&complete("r1",vec![call("f1","c1",0,2)]))]);
    let input=fixture.input(2);
    let (result,frames,requests)=fixture.run(input);
    assert_eq!(result,Err(Failure::Frame));
    assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,CALL_BATCH,ERROR]);
    assert_eq!(requests.len(),1);
}

#[test]
fn fourth_round_with_calls_is_withheld_and_no_fifth_post() {
    let replies=(1..=4).map(|n|fixed(&complete(&format!("r{n}"),
        vec![call(&format!("f{n}"),&format!("c{n}"),0,1)]))).collect();
    let fixture=Fixture::new(replies);
    let mut input=fixture.input(1);
    for n in 1..=3 { results(&mut input,n,&[(format!("c{n}").as_str(),"a")]); }
    let (result,frames,requests)=fixture.run(input);
    assert_eq!(result,Err(Failure::Limit));
    assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,CALL_BATCH,CALL_BATCH,CALL_BATCH,ERROR]);
    assert_eq!(requests.len(),4);
}

#[test]
fn aggregate_requested_bytes_bound_counts_repeat_and_no_partial_second_batch() {
    let first=complete("r1",(1..=4).map(|n|call(&format!("f{n}"),&format!("c{n}"),0,MAX_READ)).collect());
    let second=complete("r2",vec![call("f5","c5",0,1)]);
    let fixture=Fixture::new(vec![fixed(&first),fixed(&second)]);
    let mut input=fixture.input(MAX_SNAPSHOT);
    let content="x".repeat(MAX_READ as usize);
    results(&mut input,1,&[("c1",&content),("c2",&content),("c3",&content),("c4",&content)]);
    let (result,frames,requests)=fixture.run(input);
    assert_eq!(result,Err(Failure::Limit));
    assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,CALL_BATCH,ERROR]);
    assert_eq!(requests.len(),2);
}

#[test]
fn synthetic_http_non_success_redirect_no_retry_no_raw_error() {
    for (status,expected) in [
        ("401 Unauthorized",Failure::Unauthorized),("403 Forbidden",Failure::Unauthorized),
        ("429 Too Many Requests",Failure::RateLimited),("500 Internal Server Error",Failure::HttpStatus),
    ] {
        let fixture=Fixture::new(vec![raw_fixed(status,"application/json",FAKE.as_bytes(),"")]);
        let input=fixture.input(4);
        let (result,frames,requests)=fixture.run(input);
        assert_eq!(result,Err(expected),"{status}");
        assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);
        reject(&frames,expected);
        assert_eq!(requests.len(),1);
    }
    for status in ["302 Found","307 Temporary Redirect"] {
        // ureq 3.6.0 max_redirects(0) returns the original redirect, so
        // the worker's explicit 200-only status match rejects it. Observe
        // a separate loopback destination throughout the attempt, then
        // prove it received no connection (not merely no second body).
        let destination=TcpListener::bind("127.0.0.1:0").unwrap();
        destination.set_nonblocking(true).unwrap();
        let location=format!("Location: http://127.0.0.1:{}/no\r\n",destination.local_addr().unwrap().port());
        let fixture=Fixture::new(vec![raw_fixed(status,"application/json",FAKE.as_bytes(),&location)]);
        let input=fixture.input(4);
        let (result,frames,requests)=fixture.run(input);
        assert_eq!(result,Err(Failure::HttpStatus),"{status}");
        assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);
        reject(&frames,Failure::HttpStatus);
        assert_eq!(requests.len(),1);
        assert!(accept(&destination,Duration::from_millis(50)).is_none(),"redirect destination was dialed");
    }
}

#[test]
fn synthetic_bad_media_close_delimited_mixed_short_corrupt_and_oversize_body_no_final() {
    let body=serde_json::to_vec(&complete("r1",vec![message("m1","not published")])).unwrap();
    let mut close=b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n".to_vec();
    close.extend_from_slice(&body);
    let mut short=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()+1).into_bytes();
    short.extend_from_slice(&body);
    let bad_chunk=b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\nffff\r\n{}".to_vec();
    let mixed=raw_fixed("200 OK","application/json",&body,"Transfer-Encoding: chunked\r\n");
    let oversized=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",MAX_FRAME+1).into_bytes();
    for reply in [raw_fixed("200 OK","text/plain",&body,""),close,short,bad_chunk,mixed,oversized,
        raw_fixed("200 OK","application/json",&body,"Content-Encoding: gzip\r\n")] {
        let fixture=Fixture::new(vec![reply]);
        let input=fixture.input(4);
        let (result,frames,requests)=fixture.run(input);
        assert!(result.is_err());
        assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);
        assert_eq!(requests.len(),1);
    }
}

#[test]
fn fake_poison_headers_and_plain_escaped_key_reflection_never_log_or_publish() {
    struct Recorder;
    static COUNT: AtomicUsize=AtomicUsize::new(0);
    static RECORDER:Recorder=Recorder;
    impl log::Log for Recorder {
        fn enabled(&self,_:&log::Metadata<'_>)->bool { true }
        fn log(&self,_:&log::Record<'_>){COUNT.fetch_add(1,Ordering::SeqCst);}
        fn flush(&self){}
    }
    log::set_logger(&RECORDER).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    assert_eq!(log::STATIC_MAX_LEVEL,log::LevelFilter::Off);
    log::error!("fake {FAKE}");
    log::trace!("fake {FAKE}");
    let body=serde_json::to_string(&complete("r1",vec![message("m1",FAKE)])).unwrap();
    let escaped=body.replace(FAKE,&format!("f\\u0061{}", &FAKE[2..]));
    assert!(!escaped.contains(FAKE));
    for reply_body in [body,escaped] {
        let fixture=Fixture::new(vec![raw_fixed("200 OK","application/json",reply_body.as_bytes(),&format!("Server: {FAKE}\r\n"))]);
        let input=fixture.input(4);
        let (result,frames,requests)=fixture.run(input);
        assert_eq!(result,Err(Failure::Response));
        assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);
        assert_eq!(requests.len(),1);
    }
    assert_eq!(COUNT.load(Ordering::SeqCst),0);
}

#[test]
fn tls_negative_loopback_plaintext_peer_receives_no_authorization_or_body() {
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    let addr=listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let peer=thread::spawn(move|| {
        let mut conn=accept(&listener,Duration::from_secs(3)).expect("TLS attempt");
        conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut buf=[0;8192];
        let n=conn.read(&mut buf).unwrap();
        assert!(n>0);
        assert_eq!(buf[0],0x16); // TLS handshake, never HTTP headers.
        assert!(!buf[..n].windows(FAKE.len()).any(|x|x==FAKE.as_bytes()));
        assert!(!buf[..n].windows(b"Authorization:".len()).any(|x|x==b"Authorization:"));
        let _=conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
        drop(conn);
        assert!(accept(&listener,Duration::from_millis(50)).is_none());
    });
    let route=Route::fixture(addr,true);
    let mut input=config(route.fixture_origin(),&["127.0.0.1"]);
    start(&mut input,4);
    let mut output=Vec::new();
    let result=ipc::serve(Cursor::new(input),&mut output,Authority::Synthetic(route));
    assert_eq!(result,Err(Failure::Network));
    assert_eq!(tags(&decode_frames(&output)),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);
    assert!(!output.windows(FAKE.len()).any(|x|x==FAKE.as_bytes()));
    peer.join().unwrap();
}

#[test]
fn synthetic_route_and_protocol_scope_mismatch_never_reads_secret() {
    let route=Route::fixture("127.0.0.1:12345".parse().unwrap(),false);
    let mut good=config("http://127.0.0.1:12346",&["127.0.0.1"]);
    let len=good.len();
    start(&mut good,4);
    let mut cursor=Cursor::new(good);
    let mut output=Vec::new();
    assert_eq!(ipc::serve(&mut cursor,&mut output,Authority::Synthetic(route)),Err(Failure::Route));
    assert_eq!(cursor.position() as usize,len);
    assert_eq!(tags(&decode_frames(&output)),[READY,ERROR]);
}

#[test]
fn expired_local_attempt_never_issues_initial_or_continuation_post() {
    // No listener/dial needed: deadline check occurs before creating any HTTP
    // agent on an exact synthetic route. The future native host also kills a
    // blocked pipe/session independently; this test is the next-POST fence.
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr=listener.local_addr().unwrap();
    let route=Route::fixture(addr,false);
    let cfg=ipc::Configure{lease_id:LEASE.into(),generation:7,origin:route.fixture_origin().into(),
        addresses:vec!["127.0.0.1".into()],model:MODEL.into()};
    let start=ipc::Start{lease_id:LEASE.into(),generation:7,resource_id:RESOURCE.into(),
        byte_len:2,question:"question".into()};
    let key=Secret::new(Zeroizing::new(FAKE.as_bytes().to_vec())).unwrap();
    let mut session=crate::session::Session::new(&cfg,start,route,key);
    session.expire_fixture();
    assert!(matches!(session.next_round(),Err(Failure::Deadline)));
    assert!(matches!(session.next_round(),Err(Failure::Protocol)));
    assert!(accept(&listener,Duration::from_millis(50)).is_none());

    // A separate actual synthetic first POST fully admits a valid batch;
    // exact ordered results advance the local state, but the expired whole
    // attempt must not issue the otherwise-ready continuation POST.
    let fixture=Fixture::new(vec![fixed(&complete("r1",vec![call("f1","c1",0,2)]))]);
    let route=fixture.route();
    let cfg=ipc::Configure{lease_id:LEASE.into(),generation:7,origin:route.fixture_origin().into(),
        addresses:vec!["127.0.0.1".into()],model:MODEL.into()};
    let start=ipc::Start{lease_id:LEASE.into(),generation:7,resource_id:RESOURCE.into(),
        byte_len:2,question:"question".into()};
    let key=Secret::new(Zeroizing::new(FAKE.as_bytes().to_vec())).unwrap();
    let mut session=crate::session::Session::new(&cfg,start,route,key);
    let batch=match session.next_round().unwrap() {
        crate::session::Progress::Batch(batch)=>batch,
        crate::session::Progress::Finished(_)=>panic!("expected first complete batch"),
    };
    assert_eq!(batch.round,1);
    assert_eq!(batch.calls.len(),1);
    assert_eq!(batch.calls[0].call_id,"c1");
    assert_eq!((batch.calls[0].offset,batch.calls[0].length),(0,2));
    session.accept_results(1,vec![ipc::ReadResult{call_id:"c1".into(),text:"ab".into()}]).unwrap();
    session.expire_fixture();
    assert!(matches!(session.next_round(),Err(Failure::Deadline)));
    assert!(matches!(session.next_round(),Err(Failure::Protocol)));
    assert_eq!(fixture.join.join().unwrap().len(),1);
}

#[test]
fn bad_secret_and_start_scope_block_before_first_post() {
    for bad_start in [json!({"lease_id":RESOURCE,"generation":7,"resource_id":RESOURCE,"byte_len":2,"question":"q"}),
        json!({"lease_id":LEASE,"generation":8,"resource_id":RESOURCE,"byte_len":2,"question":"q"}),
        json!({"lease_id":LEASE,"generation":7,"resource_id":RESOURCE,"byte_len":0,"question":"q"}),
        json!({"lease_id":LEASE,"generation":7,"resource_id":RESOURCE,"byte_len":MAX_SNAPSHOT+1,"question":"q"}),
        json!({"lease_id":LEASE,"generation":7,"resource_id":RESOURCE,"byte_len":2,"question":FAKE})] {
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let route=Route::fixture(listener.local_addr().unwrap(),false);
        let mut input=config(route.fixture_origin(),&["127.0.0.1"]);
        frame(&mut input,SECRET,FAKE.as_bytes());
        framed(&mut input,START,bad_start);
        let mut output=Vec::new();
        assert_eq!(ipc::serve(Cursor::new(input),&mut output,Authority::Synthetic(route)),Err(Failure::Protocol));
        assert_eq!(tags(&decode_frames(&output)),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);
        assert!(accept(&listener,Duration::from_millis(20)).is_none());
    }
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let route=Route::fixture(listener.local_addr().unwrap(),false);
    let mut input=config(route.fixture_origin(),&["127.0.0.1"]);
    frame(&mut input,SECRET,b"not a token");
    let mut output=Vec::new();
    assert_eq!(ipc::serve(Cursor::new(input),&mut output,Authority::Synthetic(route)),Err(Failure::Credential));
    assert_eq!(tags(&decode_frames(&output)),[READY,CONFIGURED,ERROR]);
    assert!(accept(&listener,Duration::from_millis(20)).is_none());
}

// CatalogOnly uses a distinct protocol and fixture. Preserve every original
// Responses test body above byte-for-byte; neither fixture acts as a model.
fn catalog_hello() -> Vec<u8> {
    let mut out = Vec::new();
    framed(&mut out, HELLO, json!({"protocol":crate::catalog::PROTOCOL,"lease_id":LEASE}));
    out
}
fn catalog_config(origin: &str, addresses: &[&str]) -> Vec<u8> {
    let mut out = catalog_hello();
    framed(&mut out, CONFIGURE, json!({"lease_id":LEASE,"generation":7,"origin":origin,
        "addresses":addresses}));
    out
}
fn catalog_model(id: &str) -> Value { json!({"object":"model","id":id}) }
fn catalog_list(items: Vec<Value>) -> Value { json!({"object":"list","data":items}) }
fn catalog_reject(frames: &[(u8,Value)], expected: Failure) {
    assert_eq!(frames.last(), Some(&(ERROR,json!({"code":expected.code()}))));
    assert!(!frames.iter().any(|x| matches!(x.0,crate::catalog::MODELS|CALL_BATCH|FINAL)));
}
fn catalog_success(frames: &[(u8,Value)], ids: &[&str]) {
    assert_eq!(tags(frames),[READY,CONFIGURED,SECRET_ACCEPTED,crate::catalog::MODELS]);
    assert_eq!(frames[0].1,json!({"protocol":crate::catalog::PROTOCOL,"lease_id":LEASE}));
    assert_eq!(frames[1].1,json!({"lease_id":LEASE,"generation":7}));
    assert_eq!(frames[2].1,frames[1].1);
    assert_eq!(frames[3].1,json!({"lease_id":LEASE,"generation":7,"models":ids}));
}

// Actual fixed loopback GET observer: exact method/resource, one fake
// Authorization, no Content-Type/transfer encoding or request payload.
// Raw request headers never leave the fixture or appear in test logs.
fn read_catalog_request(stream: &mut TcpStream) {
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut header_bytes = Vec::new();
    while !header_bytes.ends_with(b"\r\n\r\n") {
        let mut b = [0;1];
        stream.read_exact(&mut b).unwrap();
        header_bytes.push(b[0]);
        assert!(header_bytes.len() <= 16*1024);
    }
    let headers = String::from_utf8(header_bytes).unwrap();
    let mut lines = headers.split("\r\n");
    assert_eq!(lines.next(),Some("GET /v1/models HTTP/1.1"));
    let lower = lines.filter(|s| !s.is_empty()).map(|s| {
        let (name,value)=s.split_once(':').unwrap();
        (name.to_ascii_lowercase(),value.trim().to_owned())
    }).collect::<Vec<_>>();
    let values = |name: &str| lower.iter().filter(|(n,_)|n==name)
        .map(|(_,v)|v.as_str()).collect::<Vec<_>>();
    assert!(values("authorization")==[format!("Bearer {FAKE}").as_str()],"fixture Authorization mismatch");
    assert_eq!(values("accept"),["application/json"]);
    assert_eq!(values("accept-encoding"),["identity"]);
    assert_eq!(values("connection"),["close"]);
    assert!(values("content-type").is_empty());
    assert!(values("transfer-encoding").is_empty());
    let length=values("content-length");
    assert!(length.is_empty() || length==["0"]);
    stream.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
    let mut unexpected=[0u8;1];
    match stream.peek(&mut unexpected) {
        Ok(0)=>(),
        Err(e) if matches!(e.kind(),std::io::ErrorKind::WouldBlock|std::io::ErrorKind::TimedOut)=>(),
        _=>panic!("unexpected catalog request payload"),
    }
}

struct CatalogFixture {
    addr: SocketAddr,
    join: JoinHandle<usize>,
}
impl CatalogFixture {
    fn new(reply: Vec<u8>) -> Self {
        let listener=TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let join=thread::spawn(move||{
            let mut stream=accept(&listener,Duration::from_secs(3)).expect("expected exact synthetic GET");
            read_catalog_request(&mut stream);
            stream.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let _=stream.write_all(&reply);
            drop(stream);
            assert!(accept(&listener,Duration::from_millis(50)).is_none(),"extra catalog request/dial");
            1
        });
        Self{addr,join}
    }
    fn route(&self)->Route {Route::fixture(self.addr,false)}
    fn input(&self)->Vec<u8> {
        let mut out=catalog_config(self.route().fixture_origin(),&["127.0.0.1"]);
        frame(&mut out,SECRET,FAKE.as_bytes());out
    }
    fn run(self, input: Vec<u8>) -> (crate::Result<()>,Vec<(u8,Value)>,usize,usize) {
        let route=self.route();let mut cursor=Cursor::new(input);let mut output=Vec::new();
        let result=crate::catalog::serve(&mut cursor,&mut output,crate::catalog::Authority::Synthetic(route));
        assert!(!output.windows(FAKE.len()).any(|x|x==FAKE.as_bytes()));
        (result,decode_frames(&output),self.join.join().unwrap(),cursor.position() as usize)
    }
}

#[test]
fn catalog_shipping_gate_before_secret_and_protocol_isolation() {
    let mut input=catalog_config("https://api.example.net",&["1.1.1.1"]);
    let end=input.len();
    start(&mut input,4); // fake Secret + Responses Start must remain unread
    let mut cursor=Cursor::new(input.clone());let mut output=Vec::new();
    assert!(!crate::run_catalog_stdio(&mut cursor,&mut output));
    assert_eq!(cursor.position() as usize,end);
    let frames=decode_frames(&output);
    assert_eq!(tags(&frames),[READY,ERROR]);
    assert_eq!(frames[0].1,json!({"protocol":crate::catalog::PROTOCOL,"lease_id":LEASE}));
    catalog_reject(&frames,Failure::HostIntegrationRequired);
    // The exact selected entry never switches modes on an incoming Hello.
    let mut output=Vec::new();
    assert!(!crate::run_stdio(Cursor::new(input),&mut output));
    assert_eq!(tags(&decode_frames(&output)),[ERROR]);
    catalog_reject(&decode_frames(&output),Failure::Protocol);
    let mut output=Vec::new();
    assert!(!crate::run_catalog_stdio(Cursor::new(hello()),&mut output));
    assert_eq!(tags(&decode_frames(&output)),[ERROR]);
    catalog_reject(&decode_frames(&output),Failure::Protocol);
}

#[test]
fn catalog_config_is_closed_and_wrong_scope_or_route_never_reads_secret_or_dials() {
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let addr=listener.local_addr().unwrap();
    let route=Route::fixture(addr,false);
    let good=json!({"lease_id":LEASE,"generation":7,"origin":route.fixture_origin(),"addresses":["127.0.0.1"]});
    let mut malformed=Vec::new();
    for (field,value) in [("model",json!(MODEL)),("question",json!("q")),("resource_id",json!(RESOURCE)),
        ("snapshot",json!("s")),("byte_len",json!(1)),("generation",json!(0)),("lease_id",json!(RESOURCE))] {
        let mut cfg=good.clone();cfg[field]=value;
        malformed.push((serde_json::to_vec(&cfg).unwrap(),Failure::Protocol));
    }
    malformed.push((serde_json::to_vec(&json!([LEASE,7,route.fixture_origin(),["127.0.0.1"]])).unwrap(),Failure::Protocol));
    let mut duplicate=serde_json::to_string(&good).unwrap();
    duplicate.pop();duplicate.push_str(",\"generation\":7}");
    malformed.push((duplicate.into_bytes(),Failure::Protocol));
    for (field,value) in [("addresses",json!(["127.0.0.2"])),("origin",json!("http://127.0.0.1:1"))] {
        let mut cfg=good.clone();cfg[field]=value;
        malformed.push((serde_json::to_vec(&cfg).unwrap(),Failure::Route));
    }
    for (cfg,expected) in malformed {
        let mut input=catalog_hello();frame(&mut input,CONFIGURE,&cfg);let end=input.len();
        frame(&mut input,SECRET,FAKE.as_bytes());
        let mut cursor=Cursor::new(input);let mut output=Vec::new();
        assert_eq!(crate::catalog::serve(&mut cursor,&mut output,crate::catalog::Authority::Synthetic(Route::fixture(addr,false))),Err(expected));
        assert_eq!(cursor.position() as usize,end);
        let frames=decode_frames(&output);assert_eq!(tags(&frames),[READY,ERROR]);
        catalog_reject(&frames,expected);
    }
    // Valid catalog route but malformed fake token is denied before dial.
    let mut input=catalog_config(route.fixture_origin(),&["127.0.0.1"]);
    frame(&mut input,SECRET,b"not a token");let mut output=Vec::new();
    assert_eq!(crate::catalog::serve(Cursor::new(input),&mut output,crate::catalog::Authority::Synthetic(route)),Err(Failure::Credential));
    assert_eq!(tags(&decode_frames(&output)),[READY,CONFIGURED,ERROR]);
    let secret=Secret::new(Zeroizing::new(FAKE.as_bytes().to_vec())).unwrap();
    assert!(matches!(Route::fixture(addr,false).get_models(&secret,Duration::ZERO),Err(Failure::Deadline)));
    assert!(accept(&listener,Duration::from_millis(50)).is_none());
}

#[test]
fn catalog_one_exact_get_returns_ordered_ids_and_explicit_empty_without_metadata() {
    let ids=["fixture/Z","Fixture/Z","gpt-test:preview@local"];
    let body=json!({"object":"list","has_more":false,"next_cursor":null,"metadata":{"ignored":"inert"},
        "data":[{"object":"model","id":ids[0],"reasoning_effort":"fake","owned_by":"fixture"},
        {"object":"model","id":ids[1],"created":1},{"object":"model","id":ids[2],"capabilities":["not evidence"]}]});
    for (value,expected) in [(body,&ids[..]),(catalog_list(vec![]),&[][..])] {
        let fixture=CatalogFixture::new(fixed(&value));let input=fixture.input();let end=input.len();
        let (result,frames,requests,consumed)=fixture.run(input);
        assert_eq!(result,Ok(()));assert_eq!(requests,1);assert_eq!(consumed,end);
        catalog_success(&frames,expected);
    }
    // The closed recognized links shape accepts only absence, null,
    // empty object or explicit next:null. These are complete local lists.
    for links in [Value::Null,json!({}),json!({"next":null})] {
        let value=json!({"object":"list","data":[catalog_model("m")],"links":links});
        let fixture=CatalogFixture::new(fixed(&value));let input=fixture.input();
        let (result,frames,requests,_)=fixture.run(input);
        assert_eq!(result,Ok(()));assert_eq!(requests,1);catalog_success(&frames,&["m"]);
    }
    // Exact upper cardinality and ID length remain usable, not truncated.
    let mut bounded=(0..255).map(|n|format!("model/{n}")).collect::<Vec<_>>();
    bounded.push("x".repeat(128));
    let value=catalog_list(bounded.iter().map(|id|catalog_model(id)).collect());
    let fixture=CatalogFixture::new(fixed(&value));let input=fixture.input();
    let (result,frames,requests,_)=fixture.run(input);
    assert_eq!(result,Ok(()));assert_eq!(requests,1);
    catalog_success(&frames,&bounded.iter().map(String::as_str).collect::<Vec<_>>());
}

#[test]
fn catalog_strict_schema_ids_duplicate_members_partial_or_oversize_withhold_models() {
    let mut invalid=vec![
        json!([]),json!({"object":"response","data":[]}),json!({"object":"list","data":{}}),
        catalog_list(vec![json!({"id":"a"})]),catalog_list(vec![json!({"object":"model","id":1})]),
        catalog_list(vec![catalog_model("")]),catalog_list(vec![catalog_model("bad id")]),
        catalog_list(vec![catalog_model(&"a".repeat(129))]),catalog_list(vec![catalog_model("same"),catalog_model("same")]),
        json!({"object":"list","data":[],"has_more":true}),json!({"object":"list","data":[],"partial":true}),
        json!({"object":"list","data":[],"next_cursor":"more"}),json!({"object":"list","data":[],"pagination":{"next":"more"}}),
        json!({"object":"list","data":[],"links":{"next":"more"}}),json!({"object":"list","data":[],"complete":false}),
        json!({"object":"list","data":[],"links":[{"rel":"next","href":"more"}]}),
        json!({"object":"list","data":[],"links":[]}),json!({"object":"list","data":[],"links":"more"}),
        json!({"object":"list","data":[],"links":false}),json!({"object":"list","data":[],"links":0}),
        json!({"object":"list","data":[],"links":{"next":{"href":"more"}}}),
        json!({"object":"list","data":[],"links":{"next":null,"previous":"earlier"}}),
        json!({"object":"list","data":[],"links":{"href":"more"}}),
        json!({"object":"list","data":[],"error":{"message":"poison"}}),
    ].into_iter().map(|v|(serde_json::to_vec(&v).unwrap(),Failure::Response)).collect::<Vec<_>>();
    invalid.push((br#"{"object":"list","data":[{"object":"model","id":"a","id":"b"}]}"#.to_vec(),Failure::Response));
    invalid.push((br#"{"object":"list","data":[],"metadata":{"a":1,"a":2}}"#.to_vec(),Failure::Response));
    invalid.push((serde_json::to_vec(&catalog_list((0..257).map(|n|catalog_model(&format!("m{n}"))).collect())).unwrap(),Failure::Limit));
    let secret=Secret::new(Zeroizing::new(FAKE.as_bytes().to_vec())).unwrap();
    assert!(matches!(crate::catalog::parse(&vec![b'x';crate::MAX_BODY+1],&secret),Err(Failure::Limit)));
    for (body,expected) in invalid {
        let fixture=CatalogFixture::new(raw_fixed("200 OK","application/json",&body,""));
        let input=fixture.input();let (result,frames,requests,_)=fixture.run(input);
        assert_eq!(result,Err(expected));assert_eq!(requests,1);
        assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);catalog_reject(&frames,expected);
    }
}

#[test]
fn catalog_raw_and_decoded_fake_credential_reflection_in_ignored_metadata_never_publishes() {
    assert_eq!(log::STATIC_MAX_LEVEL,log::LevelFilter::Off);
    // Do not install a second global logger; the retained Responses
    // poison-header test exercises the shared static-off transport.
    let raw=serde_json::to_string(&json!({"object":"list","data":[catalog_model("safe")],"ignored":FAKE})).unwrap();
    let escaped=raw.replace(FAKE,&format!("f\\u0061{}",&FAKE[2..]));
    let key=serde_json::to_string(&json!({"object":"list","data":[],"metadata":{(FAKE):"ignored"}})).unwrap();
    let escaped_key=key.replace(FAKE,&format!("f\\u0061{}",&FAKE[2..]));
    assert!(!escaped.contains(FAKE));assert!(!escaped_key.contains(FAKE));
    for body in [raw,escaped,key,escaped_key] {
        let fixture=CatalogFixture::new(raw_fixed("200 OK","application/json",body.as_bytes(),&format!("Server: {FAKE}\r\n")));
        let input=fixture.input();let (result,frames,requests,_)=fixture.run(input);
        assert_eq!(result,Err(Failure::Response));assert_eq!(requests,1);
        assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);catalog_reject(&frames,Failure::Response);
    }
}

#[test]
fn catalog_http_status_redirect_never_retries_or_falls_back_to_post() {
    for (status,expected) in [("401 Unauthorized",Failure::Unauthorized),("403 Forbidden",Failure::Unauthorized),
        ("429 Too Many Requests",Failure::RateLimited),("500 Internal Server Error",Failure::HttpStatus)] {
        let fixture=CatalogFixture::new(raw_fixed(status,"application/json",FAKE.as_bytes(),""));
        let input=fixture.input();let (result,frames,requests,_)=fixture.run(input);
        assert_eq!(result,Err(expected));assert_eq!(requests,1);
        assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);catalog_reject(&frames,expected);
    }
    for status in ["302 Found","307 Temporary Redirect"] {
        let other=TcpListener::bind("127.0.0.1:0").unwrap();other.set_nonblocking(true).unwrap();
        let location=format!("Location: http://127.0.0.1:{}/v1/models\r\n",other.local_addr().unwrap().port());
        let fixture=CatalogFixture::new(raw_fixed(status,"application/json",FAKE.as_bytes(),&location));
        let input=fixture.input();let (result,frames,requests,_)=fixture.run(input);
        assert_eq!(result,Err(Failure::HttpStatus));assert_eq!(requests,1);
        assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);catalog_reject(&frames,Failure::HttpStatus);
        assert!(accept(&other,Duration::from_millis(50)).is_none(),"catalog redirected");
    }
    // Valid complete JSON is insufficient if the successful HTTP response
    // advertises a partial page. Never publish, follow, or retry even if
    // there is a distinct reachable continuation listener.
    let other=TcpListener::bind("127.0.0.1:0").unwrap();other.set_nonblocking(true).unwrap();
    let url=format!("http://127.0.0.1:{}/v1/models",other.local_addr().unwrap().port());
    let link=format!("Link: <{url}>; rel=\"next\"\r\n");
    let body=serde_json::to_vec(&catalog_list(vec![catalog_model("first-page")])).unwrap();
    for headers in [link,format!("lInK: <{url}>; rel=\"next\"\r\nLink: <{url}>; rel=\"last\"\r\n"),
        "Content-Range: items 0-0/2\r\n".to_owned(),"Link: \r\n".to_owned()] {
        let fixture=CatalogFixture::new(raw_fixed("200 OK","application/json",&body,&headers));
        let input=fixture.input();let (result,frames,requests,_)=fixture.run(input);
        assert_eq!(result,Err(Failure::Response));assert_eq!(requests,1);
        assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);catalog_reject(&frames,Failure::Response);
        assert!(accept(&other,Duration::from_millis(50)).is_none(),"catalog followed continuation");
    }
    // Non-success status classification takes precedence over metadata.
    let fixture=CatalogFixture::new(raw_fixed("401 Unauthorized","application/json",&body,"Link: <https://fixture.invalid/v1/models>; rel=\"next\"\r\n"));
    let input=fixture.input();let (result,frames,requests,_)=fixture.run(input);
    assert_eq!(result,Err(Failure::Unauthorized));assert_eq!(requests,1);
    assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);catalog_reject(&frames,Failure::Unauthorized);
}

#[test]
fn catalog_exact_body_framing_and_complete_chunked_list_only() {
    let body=serde_json::to_vec(&catalog_list(vec![catalog_model("m")])).unwrap();
    let mut chunked=b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n".to_vec();
    chunked.extend_from_slice(format!("{:x}\r\n",body.len()).as_bytes());chunked.extend_from_slice(&body);
    chunked.extend_from_slice(b"\r\n0\r\n\r\n");
    let fixture=CatalogFixture::new(chunked);let input=fixture.input();let (result,frames,requests,_)=fixture.run(input);
    assert_eq!(result,Ok(()));assert_eq!(requests,1);catalog_success(&frames,&["m"]);
    let mut close=b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n".to_vec();close.extend_from_slice(&body);
    let mut short=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()+1).into_bytes();
    short.extend_from_slice(&body);
    let mixed=raw_fixed("200 OK","application/json",&body,"Transfer-Encoding: chunked\r\n");
    let oversize=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",crate::MAX_BODY+1).into_bytes();
    let mut bad_chunk=b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\nffff\r\n".to_vec();bad_chunk.extend_from_slice(&body);
    for reply in [raw_fixed("200 OK","text/plain",&body,""),close,short,mixed,oversize,bad_chunk,
        raw_fixed("200 OK","application/json",&body,"Content-Encoding: gzip\r\n")] {
        let fixture=CatalogFixture::new(reply);let input=fixture.input();let (result,frames,requests,_)=fixture.run(input);
        assert!(result.is_err());assert_eq!(requests,1);
        assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);
        assert!(!frames.iter().any(|x|x.0==crate::catalog::MODELS));
    }
}

#[test]
fn catalog_tls_negative_plaintext_peer_never_sees_authorization_or_body() {
    let listener=TcpListener::bind("127.0.0.1:0").unwrap();let addr=listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let peer=thread::spawn(move||{
        let mut conn=accept(&listener,Duration::from_secs(3)).expect("catalog TLS attempt");
        conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut buf=[0u8;8192];let n=conn.read(&mut buf).unwrap();
        assert!(n>0);assert_eq!(buf[0],0x16);
        assert!(!buf[..n].windows(FAKE.len()).any(|x|x==FAKE.as_bytes()));
        assert!(!buf[..n].windows(b"Authorization:".len()).any(|x|x==b"Authorization:"));
        let _=conn.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
        drop(conn);assert!(accept(&listener,Duration::from_millis(50)).is_none());
    });
    let route=Route::fixture(addr,true);let mut input=catalog_config(route.fixture_origin(),&["127.0.0.1"]);
    frame(&mut input,SECRET,FAKE.as_bytes());let mut output=Vec::new();
    let result=crate::catalog::serve(Cursor::new(input),&mut output,crate::catalog::Authority::Synthetic(route));
    assert_eq!(result,Err(Failure::Network));
    let frames=decode_frames(&output);assert_eq!(tags(&frames),[READY,CONFIGURED,SECRET_ACCEPTED,ERROR]);
    catalog_reject(&frames,Failure::Network);
    assert!(!output.windows(FAKE.len()).any(|x|x==FAKE.as_bytes()));peer.join().unwrap();
}

#[test]
fn catalog_appended_responses_frames_are_never_consumed_or_posted() {
    let fixture=CatalogFixture::new(fixed(&catalog_list(vec![catalog_model("catalog-only")])));
    let mut input=fixture.input();let end=input.len();
    framed(&mut input,START,json!({"lease_id":LEASE,"generation":7,"resource_id":RESOURCE,"byte_len":4,"question":"must stay unread"}));
    results(&mut input,1,&[("no-call","abcd")]);
    let (result,frames,requests,consumed)=fixture.run(input);
    assert_eq!(result,Ok(()));assert_eq!(requests,1);assert_eq!(consumed,end);
    catalog_success(&frames,&["catalog-only"]);
}
