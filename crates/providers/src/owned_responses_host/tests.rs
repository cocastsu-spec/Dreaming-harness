//! Real bounded in-memory text copies and strict wire/state transitions.
//! Every child observation is modeled; no process launch, OS authority,
//! credential, provider request, project file or network is involved.
use super::*;
use serde_json::{json,Value};

const MODEL:&str="fixture/model";
fn begin(snapshot:&str)->(Slot,Ticket,StopSignal) {
    let mut slot=Slot::new();
    let (ticket,stop)=slot.begin(7,MODEL.into(),"Question?".into(),snapshot.into()).unwrap();
    (slot,ticket,stop)
}
fn frame(tag:u8,value:Value)->Vec<u8> { wire::encode(tag,&value).unwrap() }
fn raw_frame(tag:u8,value:&[u8])->Vec<u8> {
    let mut out=((value.len()+1) as u32).to_be_bytes().to_vec();
    out.push(tag);out.extend_from_slice(value);out
}
fn decode_payload(payload:Payload,tag:u8)->Value {
    let Payload::Frame(bytes)=payload else {panic!("expected local frame");};
    assert_eq!(bytes[4],tag);
    assert_eq!(u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize,bytes.len()-4);
    serde_json::from_slice(&bytes[5..]).unwrap()
}
fn write(slot:&mut Slot,ticket:&Ticket,kind:WriteKind)->Payload {
    let outbound=slot.begin_write(ticket,&mut ||false).unwrap();
    assert_eq!(outbound.kind(),kind);
    let (token,payload)=outbound.into_parts();
    slot.complete_write(ticket,&token).unwrap();
    payload
}
fn ack(ticket:&Ticket,tag:u8)->Vec<u8> {
    frame(tag,json!({"lease_id":ticket.lease_id(),"generation":ticket.generation()}))
}
fn ready(ticket:&Ticket)->Vec<u8> {
    frame(0x81,json!({"lease_id":ticket.lease_id(),"protocol":wire::PROTOCOL}))
}
fn handshake(slot:&mut Slot,ticket:&Ticket)->ChildTicket {
    let child=slot.begin_launch(ticket,&mut ||false).unwrap();
    slot.observe_child(ticket,&child,ChildObservation::Created).unwrap();
    let hello=decode_payload(write(slot,ticket,WriteKind::Hello),1);
    assert_eq!(hello,json!({"lease_id":ticket.lease_id(),"protocol":wire::PROTOCOL}));
    assert_eq!(slot.ingest(ticket,&ready(ticket),&mut ||false),Ok(Progress::NextWrite));
    assert!(matches!(write(slot,ticket,WriteKind::Configure),Payload::HostConfigure));
    assert_eq!(slot.ingest(ticket,&ack(ticket,0x82),&mut ||false),Ok(Progress::NextWrite));
    assert!(matches!(write(slot,ticket,WriteKind::Secret),Payload::HostSecret));
    assert_eq!(slot.ingest(ticket,&ack(ticket,0x83),&mut ||false),Ok(Progress::NextWrite));
    let start=decode_payload(write(slot,ticket,WriteKind::Start),4);
    assert_eq!(start["lease_id"],ticket.lease_id());
    assert_eq!(start["generation"],ticket.generation());
    assert_eq!(start["resource_id"],ticket.resource_id());
    assert_eq!(start["question"],"Question?");
    assert_eq!(start.as_object().unwrap().len(),5);
    assert!(start["byte_len"].as_u64().is_some());
    child
}
fn call(id:&str,offset:u32,length:u32)->Value { json!({"call_id":id,"offset":offset,"length":length}) }
fn batch_value(ticket:&Ticket,round:u8,response:&str,calls:Vec<Value>)->Value {
    json!({"lease_id":ticket.lease_id(),"generation":ticket.generation(),"round":round,
        "response_id":response,"resource_id":ticket.resource_id(),"calls":calls})
}
fn batch(ticket:&Ticket,round:u8,response:&str,calls:Vec<Value>)->Vec<u8> {
    frame(0x84,batch_value(ticket,round,response,calls))
}
fn final_value(ticket:&Ticket,round:u8,response:&str,read_bytes:u32)->Value {
    json!({"lease_id":ticket.lease_id(),"generation":ticket.generation(),"round":round,
        "response_id":response,"resource_id":ticket.resource_id(),"model":MODEL,
        "read_bytes":read_bytes,"text":"Fixture terminal text"})
}
fn terminal(ticket:&Ticket,round:u8,response:&str,read_bytes:u32)->Vec<u8> {
    frame(0x85,final_value(ticket,round,response,read_bytes))
}
fn clean(slot:&mut Slot,ticket:&Ticket,child:&ChildTicket) {
    slot.observe_child(ticket,child,ChildObservation::StdoutEof).unwrap();
    slot.observe_child(ticket,child,ChildObservation::StderrEofEmpty).unwrap();
    slot.observe_child(ticket,child,ChildObservation::NaturalExit(0)).unwrap();
}
fn forced(slot:&mut Slot,ticket:&Ticket,child:&ChildTicket)->Receipt {
    slot.observe_child(ticket,child,ChildObservation::ReapedAfterStopAndPipesClosed).unwrap();
    let (receipt,result)=slot.take_outcome(ticket,&mut ||false).unwrap().into_parts();
    assert!(result.is_none());receipt
}

#[test]
fn closed_wire_rejects_duplicate_unknown_array_trailing_and_frame_caps() {
    for raw in [
        b"{\"protocol\":\"x\",\"protocol\":\"y\",\"lease_id\":\"a\"}".as_slice(),
        b"{\"protocol\":\"x\",\"lease_id\":\"a\",\"nativeOwner\":true}",
        b"[\"x\",\"a\"]",b"{\"protocol\":\"x\",\"lease_id\":\"a\"} null",
    ] { assert!(matches!(wire::decode(&raw_frame(0x81,raw)),Err(Fault::Wire))); }
    let (_,ticket,_)=begin("abc");
    let b=batch_value(&ticket,1,"r1",vec![call("c1",0,1)]);
    let base=b.to_string();
    let duplicate=base.replace("\"offset\":0","\"offset\":0,\"offset\":1");
    assert_ne!(duplicate,base);
    assert!(matches!(wire::decode(&raw_frame(0x84,duplicate.as_bytes())),Err(Fault::Wire)));
    let mut bad=b.clone();bad["calls"][0]["path"]=json!("x");
    assert!(matches!(wire::decode(&frame(0x84,bad)),Err(Fault::Wire)));
    let mut bad=b.clone();bad["calls"][0]=json!(["c1",0,1]);
    assert!(matches!(wire::decode(&frame(0x84,bad)),Err(Fault::Wire)));
    let mut bad=frame(0x84,b);bad.push(0);
    assert!(matches!(wire::decode(&bad),Err(Fault::Wire)));
    assert!(matches!(wire::decode(&vec![0;MAX_FRAME+6]),Err(Fault::Wire)));
    assert!(matches!(wire::decode(&[0,0,0,2,0x81]),Err(Fault::Wire)));
    assert!(matches!(wire::decode(&frame(0xff,json!({"code":"raw provider error"}))),Err(Fault::Wire)));
}

#[test]
fn admission_validates_text_model_generation_and_saturation_without_authority() {
    let mut slot=Slot::new();
    for (generation,model,q,s) in [
        (0,MODEL,"q","x"),(1,"a b","q","x"),(1,MODEL," ","x"),
        (1,MODEL,"q\0","x"),(1,MODEL,"q","x\0"),(1,MODEL,"q",""),
    ] { assert!(matches!(slot.begin(generation,model.into(),q.into(),s.into()),Err(Fault::InvalidInput))); }
    assert!(matches!(slot.begin(1,MODEL.into(),"q".into(),"x".repeat(MAX_SNAPSHOT as usize+1)),Err(Fault::InvalidInput)));
    slot.last_generation=u64::MAX;
    assert!(matches!(slot.begin(1,MODEL.into(),"q".into(),"x".into()),Err(Fault::Exhausted)));
    assert!(slot.active.is_none());
}

#[test]
fn exact_ordered_utf8_real_copies_and_clean_terminal_only() {
    let snapshot="aé中Z";
    let (mut slot,ticket,_)=begin(snapshot);
    let child=handshake(&mut slot,&ticket);
    assert_eq!(slot.ingest(&ticket,&batch(&ticket,1,"r1",vec![call("c1",1,2),call("c2",3,3)]),&mut ||false),Ok(Progress::ResultsReady));
    let out=decode_payload(write(&mut slot,&ticket,WriteKind::Results),5);
    assert_eq!(out,json!({"lease_id":ticket.lease_id(),"generation":ticket.generation(),"round":1,
        "entries":[{"call_id":"c1","text":"é"},{"call_id":"c2","text":"中"}]}));
    assert_eq!(slot.ingest(&ticket,&batch(&ticket,2,"r2",vec![call("c3",0,1)]),&mut ||false),Ok(Progress::ResultsReady));
    let out=decode_payload(write(&mut slot,&ticket,WriteKind::Results),5);
    assert_eq!(out["entries"],json!([{"call_id":"c3","text":"a"}]));
    assert_eq!(slot.ingest(&ticket,&terminal(&ticket,3,"r3",6),&mut ||false),Ok(Progress::CandidateHeld));
    let before=slot.receipt(&ticket).unwrap();
    assert_eq!(before.status(),Status::CandidateHeld);assert_eq!(before.read_count(),3);assert_eq!(before.read_bytes(),6);
    assert_eq!(before.snapshot_digest(),&lease::digest(snapshot.as_bytes()));
    assert_eq!(before.question_digest(),&lease::digest(b"Question?"));
    assert_eq!(before.model_digest(),&lease::digest(MODEL.as_bytes()));
    assert!(matches!(slot.take_outcome(&ticket,&mut ||false),Err(Fault::Busy)));
    slot.observe_child(&ticket,&child,ChildObservation::NaturalExit(0)).unwrap();
    slot.observe_child(&ticket,&child,ChildObservation::StdoutEof).unwrap();
    assert!(matches!(slot.take_outcome(&ticket,&mut ||false),Err(Fault::Busy)));
    slot.observe_child(&ticket,&child,ChildObservation::StderrEofEmpty).unwrap();
    let (receipt,result)=slot.take_outcome(&ticket,&mut ||false).unwrap().into_parts();
    let result=result.unwrap();
    assert_eq!(receipt.status(),Status::Completed);assert_eq!(receipt.result_writes_started(),2);
    assert_eq!(receipt.result_writes_completed(),2);assert_eq!(receipt.outbound_started(),6);
    assert_eq!(receipt.outbound_completed(),6);assert!(receipt.possibly_sent_model_input());
    assert_eq!((result.model(),result.response_id(),result.round(),result.text()),(MODEL,"r3",3,"Fixture terminal text"));
}

#[test]
fn bad_later_call_rejects_whole_batch_before_any_copy() {
    let (mut slot,ticket,_)=begin("aé中");
    let child=handshake(&mut slot,&ticket);
    assert_eq!(slot.ingest(&ticket,&batch(&ticket,1,"r1",vec![call("good",0,1),call("split",2,1)]),&mut ||false),Err(Fault::Batch));
    let r=slot.receipt(&ticket).unwrap();
    assert_eq!((r.read_count(),r.read_bytes(),r.result_writes_started()),(0,0,0));
    assert_eq!(r.status(),Status::Quarantined);
    assert!(matches!(slot.begin_write(&ticket,&mut ||false),Err(Fault::Batch)));
    let r=forced(&mut slot,&ticket,&child);assert_eq!(r.fault(),Some(Fault::Batch));
}

#[test]
fn wrong_scope_round_and_duplicate_call_ids_are_all_or_nothing() {
    for case in 0..5 {
        let (mut slot,ticket,_)=begin("abcdef");
        let child=handshake(&mut slot,&ticket);
        let mut value=batch_value(&ticket,1,"r1",vec![call("c1",0,1),call("c2",1,1)]);
        match case {
            0=>value["lease_id"]=json!("other"),
            1=>value["generation"]=json!(ticket.generation()+1),
            2=>value["resource_id"]=json!("other"),
            3=>value["round"]=json!(2),
            _=>value["calls"][1]["call_id"]=json!("c1"),
        }
        assert_eq!(slot.ingest(&ticket,&frame(0x84,value),&mut ||false),Err(Fault::Batch));
        assert_eq!(slot.receipt(&ticket).unwrap().read_count(),0);
        forced(&mut slot,&ticket,&child);
    }
}

#[test]
fn response_and_call_identity_do_not_reopen_prior_read_across_rounds() {
    for (response,id) in [("r1","c2"),("r2","c1")] {
        let (mut slot,ticket,_)=begin("abc");
        let child=handshake(&mut slot,&ticket);
        assert_eq!(slot.ingest(&ticket,&batch(&ticket,1,"r1",vec![call("c1",0,1)]),&mut ||false),Ok(Progress::ResultsReady));
        write(&mut slot,&ticket,WriteKind::Results);
        assert_eq!(slot.ingest(&ticket,&batch(&ticket,2,response,vec![call(id,1,1)]),&mut ||false),Err(Fault::Batch));
        assert_eq!(slot.receipt(&ticket).unwrap().read_count(),1);
        forced(&mut slot,&ticket,&child);
    }
}

#[test]
fn cumulative_repeated_ranges_consume_budget_and_no_later_copy() {
    let (mut slot,ticket,_)=begin(&"x".repeat(MAX_SNAPSHOT as usize));
    let child=handshake(&mut slot,&ticket);
    let calls=(1..=4).map(|n|call(&format!("c{n}"),0,MAX_READ)).collect();
    assert_eq!(slot.ingest(&ticket,&batch(&ticket,1,"r1",calls),&mut ||false),Ok(Progress::ResultsReady));
    write(&mut slot,&ticket,WriteKind::Results);
    assert_eq!(slot.ingest(&ticket,&batch(&ticket,2,"r2",vec![call("c5",0,1)]),&mut ||false),Err(Fault::Limit));
    let r=slot.receipt(&ticket).unwrap();
    assert_eq!((r.read_bytes(),r.read_count()),(MAX_SNAPSHOT,4));
    forced(&mut slot,&ticket,&child);
}

#[test]
fn fourth_round_is_terminal_only_and_no_extra_batch() {
    for terminal_only in [true,false] {
        let (mut slot,ticket,_)=begin("abc");
        let child=handshake(&mut slot,&ticket);
        for round in 1..=3 {
            assert_eq!(slot.ingest(&ticket,&batch(&ticket,round,&format!("r{round}"),vec![call(&format!("c{round}"),0,1)]),&mut ||false),Ok(Progress::ResultsReady));
            write(&mut slot,&ticket,WriteKind::Results);
        }
        if terminal_only {
            assert_eq!(slot.ingest(&ticket,&terminal(&ticket,4,"r4",3),&mut ||false),Ok(Progress::CandidateHeld));
            clean(&mut slot,&ticket,&child);
            assert!(slot.take_outcome(&ticket,&mut ||false).unwrap().into_parts().1.is_some());
        } else {
            assert_eq!(slot.ingest(&ticket,&batch(&ticket,4,"r4",vec![call("c4",0,1)]),&mut ||false),Err(Fault::Batch));
            assert_eq!(slot.receipt(&ticket).unwrap().read_count(),3);
            forced(&mut slot,&ticket,&child);
        }
    }
}

#[test]
fn cancel_during_second_copy_preserves_actual_local_count_without_result_frame() {
    let (mut slot,ticket,_)=begin("abc");
    let child=handshake(&mut slot,&ticket);
    let mut polls=0;
    let stop=slot.ingest(&ticket,&batch(&ticket,1,"r1",vec![call("c1",0,1),call("c2",1,1)]),
        &mut ||{polls+=1;polls==3});
    assert_eq!(stop,Err(Fault::Cancelled));
    let r=slot.receipt(&ticket).unwrap();
    assert_eq!((r.read_count(),r.read_bytes(),r.result_writes_started()),(1,1,0));
    assert!(matches!(slot.begin_write(&ticket,&mut ||false),Err(Fault::Cancelled)));
    let r=forced(&mut slot,&ticket,&child);assert_eq!(r.status(),Status::StoppedLocally);
}

#[test]
fn stop_before_results_drops_frame_and_stop_after_write_is_uncertain() {
    for started in [false,true] {
        let (mut slot,ticket,signal)=begin("abc");
        let child=handshake(&mut slot,&ticket);
        assert_eq!(slot.ingest(&ticket,&batch(&ticket,1,"r1",vec![call("c1",0,1)]),&mut ||false),Ok(Progress::ResultsReady));
        let old=if started {
            let out=slot.begin_write(&ticket,&mut ||false).unwrap();
            assert_eq!(out.kind(),WriteKind::Results);
            Some(out.into_parts().0)
        } else {None};
        signal.request_stop();slot.stop(&ticket).unwrap();
        assert!(matches!(slot.begin_write(&ticket,&mut ||false),Err(Fault::Cancelled)));
        if let Some(old)=old { assert_eq!(slot.complete_write(&ticket,&old),Err(Fault::Stale)); }
        let r=slot.receipt(&ticket).unwrap();
        assert_eq!(r.read_count(),1);assert_eq!(r.result_writes_started(),if started {1} else {0});
        assert_eq!(r.result_writes_completed(),0);assert!(r.possibly_sent_model_input());
        forced(&mut slot,&ticket,&child);
    }
}

#[test]
fn launch_pending_stop_never_assumes_no_original_child() {
    for created in [false,true] {
        let (mut slot,ticket,_)=begin("a");
        let child=slot.begin_launch(&ticket,&mut ||false).unwrap();
        slot.stop(&ticket).unwrap();
        assert_eq!(slot.receipt(&ticket).unwrap().status(),Status::Quarantined);
        assert!(matches!(slot.take_outcome(&ticket,&mut ||false),Err(Fault::Quarantined)));
        assert!(matches!(slot.begin(8,MODEL.into(),"q".into(),"x".into()),Err(Fault::Busy)));
        if created {
            slot.observe_child(&ticket,&child,ChildObservation::Created).unwrap();
            assert!(matches!(slot.begin_write(&ticket,&mut ||false),Err(Fault::Cancelled)));
            slot.observe_child(&ticket,&child,ChildObservation::ReapedAfterStopAndPipesClosed).unwrap();
        } else {slot.observe_child(&ticket,&child,ChildObservation::NotCreated).unwrap();}
        let (receipt,result)=slot.take_outcome(&ticket,&mut ||false).unwrap().into_parts();
        assert_eq!(receipt.status(),Status::StoppedLocally);assert!(result.is_none());
        assert_eq!(receipt.outbound_started(),0);
    }
}

#[test]
fn stale_attempt_and_original_child_tokens_cannot_touch_next_generation() {
    let (mut slot,a,old_stop)=begin("a");
    let child_a=slot.begin_launch(&a,&mut ||false).unwrap();
    slot.stop(&a).unwrap();slot.observe_child(&a,&child_a,ChildObservation::NotCreated).unwrap();
    slot.take_outcome(&a,&mut ||false).unwrap();
    let (b,_)=slot.begin(8,MODEL.into(),"q".into(),"b".into()).unwrap();
    assert_eq!(b.generation(),a.generation()+1);assert_ne!(b.lease_id(),a.lease_id());
    old_stop.request_stop();
    assert_eq!(slot.stop(&a),Err(Fault::Stale));
    let cb=slot.begin_launch(&b,&mut ||false).unwrap();
    assert_eq!(slot.observe_child(&b,&child_a,ChildObservation::Created),Err(Fault::Stale));
    assert_eq!(slot.receipt(&b).unwrap().status(),Status::LaunchPending);
    slot.observe_child(&b,&cb,ChildObservation::NotCreated).unwrap();
    assert!(slot.take_outcome(&b,&mut ||false).unwrap().into_parts().1.is_none());
}

#[test]
fn unconfirmed_wait_quarantines_until_exact_original_cleanup() {
    let (mut slot,ticket,_)=begin("a");
    let child=handshake(&mut slot,&ticket);
    slot.observe_child(&ticket,&child,ChildObservation::WaitUnconfirmed).unwrap();
    assert_eq!(slot.receipt(&ticket).unwrap().status(),Status::Quarantined);
    assert!(matches!(slot.take_outcome(&ticket,&mut ||false),Err(Fault::Quarantined)));
    assert!(matches!(slot.begin(8,MODEL.into(),"q".into(),"x".into()),Err(Fault::Busy)));
    let receipt=forced(&mut slot,&ticket,&child);
    assert_eq!(receipt.status(),Status::Unconfirmed);
    assert_eq!(receipt.fault(),Some(Fault::TransportUnconfirmed));
}

#[test]
fn terminal_requires_host_read_ledger_round_model_scope_and_unique_response() {
    for case in 0..5 {
        let (mut slot,ticket,_)=begin("abc");
        let child=handshake(&mut slot,&ticket);
        assert_eq!(slot.ingest(&ticket,&batch(&ticket,1,"r1",vec![call("c1",0,1)]),&mut ||false),Ok(Progress::ResultsReady));
        write(&mut slot,&ticket,WriteKind::Results);
        let mut value=final_value(&ticket,2,"r2",1);
        match case {
            0=>value["read_bytes"]=json!(0),
            1=>value["model"]=json!("other"),
            2=>value["round"]=json!(3),
            3=>value["resource_id"]=json!("other"),
            _=>value["response_id"]=json!("r1"),
        }
        assert_eq!(slot.ingest(&ticket,&frame(0x85,value),&mut ||false),Err(Fault::Wire));
        forced(&mut slot,&ticket,&child);
    }
}

#[test]
fn extra_frame_stderr_nonzero_exit_and_early_eof_never_publish() {
    for case in 0..4 {
        let (mut slot,ticket,_)=begin("abc");
        let child=handshake(&mut slot,&ticket);
        if case==3 {
            slot.observe_child(&ticket,&child,ChildObservation::StdoutEof).unwrap();
            assert_eq!(slot.ingest(&ticket,&terminal(&ticket,1,"r1",0),&mut ||false),Err(Fault::TransportUnconfirmed));
            forced(&mut slot,&ticket,&child);continue;
        }
        assert_eq!(slot.ingest(&ticket,&terminal(&ticket,1,"r1",0),&mut ||false),Ok(Progress::CandidateHeld));
        match case {
            0=>assert_eq!(slot.ingest(&ticket,&terminal(&ticket,1,"r2",0),&mut ||false),Err(Fault::ExtraOutput)),
            1=>slot.observe_child(&ticket,&child,ChildObservation::StderrBytes).unwrap(),
            _=>slot.observe_child(&ticket,&child,ChildObservation::NaturalExit(7)).unwrap(),
        }
        if case<2 {forced(&mut slot,&ticket,&child);}
        else {
            assert!(matches!(slot.take_outcome(&ticket,&mut ||false),Err(Fault::Quarantined)));
            slot.observe_child(&ticket,&child,ChildObservation::OwnedPipesClosed).unwrap();
            assert!(slot.take_outcome(&ticket,&mut ||false).unwrap().into_parts().1.is_none());
        }
    }
}

#[test]
fn buffered_final_after_natural_exit_is_held_until_clean_pipe_eof() {
    let (mut slot,ticket,_)=begin("abc");
    let child=handshake(&mut slot,&ticket);
    slot.observe_child(&ticket,&child,ChildObservation::NaturalExit(0)).unwrap();
    assert_eq!(slot.ingest(&ticket,&terminal(&ticket,1,"r1",0),&mut ||false),Ok(Progress::CandidateHeld));
    assert!(matches!(slot.take_outcome(&ticket,&mut ||false),Err(Fault::Busy)));
    slot.observe_child(&ticket,&child,ChildObservation::StdoutEof).unwrap();
    slot.observe_child(&ticket,&child,ChildObservation::StderrEofEmpty).unwrap();
    assert!(slot.take_outcome(&ticket,&mut ||false).unwrap().into_parts().1.is_some());
}

#[test]
fn stop_before_final_handoff_wins_and_old_signal_cannot_revoke_new_attempt() {
    let (mut slot,ticket,signal)=begin("abc");
    let child=handshake(&mut slot,&ticket);
    assert_eq!(slot.ingest(&ticket,&terminal(&ticket,1,"r1",0),&mut ||false),Ok(Progress::CandidateHeld));
    clean(&mut slot,&ticket,&child);
    signal.request_stop();
    let (receipt,result)=slot.take_outcome(&ticket,&mut ||false).unwrap().into_parts();
    assert_eq!(receipt.status(),Status::StoppedLocally);assert!(result.is_none());
    let (next,signal2)=slot.begin(8,MODEL.into(),"q".into(),"x".into()).unwrap();
    signal.request_stop();assert!(!signal2.stopped());
    assert_eq!(slot.receipt(&next).unwrap().status(),Status::Prepared);
}

#[test]
fn deadline_before_start_and_ready_continuation_never_returns_outbound() {
    let (mut slot,ticket,_)=begin("abc");
    slot.active.as_mut().unwrap().deadline=Instant::now();
    assert!(matches!(slot.begin_launch(&ticket,&mut ||false),Err(Fault::Deadline)));
    let (r,v)=slot.take_outcome(&ticket,&mut ||false).unwrap().into_parts();
    assert!(!r.possibly_sent_model_input());assert!(v.is_none());

    let (mut slot,ticket,_)=begin("abc");
    let child=handshake(&mut slot,&ticket);
    assert_eq!(slot.ingest(&ticket,&batch(&ticket,1,"r1",vec![call("c1",0,1)]),&mut ||false),Ok(Progress::ResultsReady));
    slot.active.as_mut().unwrap().deadline=Instant::now();
    assert!(matches!(slot.begin_write(&ticket,&mut ||false),Err(Fault::Deadline)));
    let r=slot.receipt(&ticket).unwrap();assert_eq!(r.read_count(),1);assert_eq!(r.result_writes_started(),0);
    forced(&mut slot,&ticket,&child);
}

#[test]
fn actual_dormant_worker_rejection_shape_never_admits_secret_or_start() {
    let (mut slot,ticket,_)=begin("abc");
    let child=slot.begin_launch(&ticket,&mut ||false).unwrap();
    slot.observe_child(&ticket,&child,ChildObservation::Created).unwrap();
    write(&mut slot,&ticket,WriteKind::Hello);
    assert_eq!(slot.ingest(&ticket,&ready(&ticket),&mut ||false),Ok(Progress::NextWrite));
    assert!(matches!(write(&mut slot,&ticket,WriteKind::Configure),Payload::HostConfigure));
    assert_eq!(slot.ingest(&ticket,&frame(0xff,json!({"code":"HOST_INTEGRATION_REQUIRED"})),&mut ||false),Err(Fault::WorkerRejected));
    let r=slot.receipt(&ticket).unwrap();assert_eq!(r.outbound_started(),2);assert!(!r.possibly_sent_model_input());
    assert!(matches!(slot.begin_write(&ticket,&mut ||false),Err(Fault::WorkerRejected)));
    slot.observe_child(&ticket,&child,ChildObservation::NaturalExit(1)).unwrap();
    assert!(matches!(slot.take_outcome(&ticket,&mut ||false),Err(Fault::Quarantined)));
    slot.observe_child(&ticket,&child,ChildObservation::OwnedPipesClosed).unwrap();
    assert!(slot.take_outcome(&ticket,&mut ||false).unwrap().into_parts().1.is_none());
}

#[test]
fn local_write_failure_is_terminal_and_no_retry() {
    let (mut slot,ticket,_)=begin("abc");
    let child=slot.begin_launch(&ticket,&mut ||false).unwrap();
    slot.observe_child(&ticket,&child,ChildObservation::Created).unwrap();
    let (token,_)=slot.begin_write(&ticket,&mut ||false).unwrap().into_parts();
    slot.fail_write(&ticket,&token).unwrap();
    assert!(matches!(slot.begin_write(&ticket,&mut ||false),Err(Fault::TransportUnconfirmed)));
    let r=slot.receipt(&ticket).unwrap();assert_eq!((r.outbound_started(),r.outbound_completed()),(1,0));
    forced(&mut slot,&ticket,&child);
}

#[test]
fn same_generation_write_token_from_another_slot_is_not_correlated() {
    let (mut a,ta,_)=begin("a");
    let ca=a.begin_launch(&ta,&mut ||false).unwrap();
    a.observe_child(&ta,&ca,ChildObservation::Created).unwrap();
    let (wa,_)=a.begin_write(&ta,&mut ||false).unwrap().into_parts();
    let (mut b,tb,_)=begin("b");
    let cb=b.begin_launch(&tb,&mut ||false).unwrap();
    b.observe_child(&tb,&cb,ChildObservation::Created).unwrap();
    let (wb,_)=b.begin_write(&tb,&mut ||false).unwrap().into_parts();
    assert_eq!(ta.generation(),tb.generation());
    assert_eq!(b.complete_write(&tb,&wa),Err(Fault::Stale));
    assert_eq!(b.receipt(&tb).unwrap().outbound_completed(),0);
    b.complete_write(&tb,&wb).unwrap();
    assert_eq!(b.receipt(&tb).unwrap().outbound_completed(),1);
    a.fail_write(&ta,&wa).unwrap();forced(&mut a,&ta,&ca);
    b.stop(&tb).unwrap();forced(&mut b,&tb,&cb);
}

#[test]
fn closed_without_clean_eof_and_dead_child_batch_are_never_read_or_published() {
    let (mut slot,ticket,_)=begin("abc");
    let child=handshake(&mut slot,&ticket);
    slot.observe_child(&ticket,&child,ChildObservation::NaturalExit(0)).unwrap();
    assert_eq!(slot.ingest(&ticket,&batch(&ticket,1,"r1",vec![call("c1",0,1)]),&mut ||false),Err(Fault::TransportUnconfirmed));
    assert_eq!(slot.receipt(&ticket).unwrap().read_count(),0);
    slot.observe_child(&ticket,&child,ChildObservation::OwnedPipesClosed).unwrap();
    assert!(slot.take_outcome(&ticket,&mut ||false).unwrap().into_parts().1.is_none());

    let (mut slot,ticket,_)=begin("abc");
    let child=handshake(&mut slot,&ticket);
    assert_eq!(slot.ingest(&ticket,&terminal(&ticket,1,"r1",0),&mut ||false),Ok(Progress::CandidateHeld));
    slot.observe_child(&ticket,&child,ChildObservation::OwnedPipesClosed).unwrap();
    slot.observe_child(&ticket,&child,ChildObservation::NaturalExit(0)).unwrap();
    let (receipt,result)=slot.take_outcome(&ticket,&mut ||false).unwrap().into_parts();
    assert_eq!(receipt.status(),Status::Unconfirmed);assert!(result.is_none());
}
