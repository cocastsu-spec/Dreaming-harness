//! Exercise both wire protocols using this separately launched binary. No
//! credentials, network, authentication or live provider turn is involved.
use dreaming_providers::{process::*, Provider};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Write},
    time::Duration,
};
use tokio::sync::mpsc;

#[path = "process_loopback/sequence.rs"]
mod sequence;

fn receive() -> Value {
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    let mut frame = serde_json::from_str(&line).unwrap();
    sequence::map(&mut frame, false);
    frame
}
fn send(mut v: Value) {
    sequence::map(&mut v, true);
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{v}").unwrap();
    stdout.flush().unwrap();
}
fn respond(method: &str, result: Value) -> Value {
    let req = receive();
    assert_eq!(req["method"], method);
    send(json!({"id":req["id"],"result":result}));
    req["params"].clone()
}

const THREAD: &str = "native%3Athread";
const TURN: &str = "opaque%3Arun";
const PRIOR_TURN: &str = "opaque%3Aprevious";
const UUID: &str = "72b90ed1-3af8-45c6-9b7a-f14a803ee2aa";

// Transport-only fixture. An approval decision is only checked as JSON;
// the child never invokes a shell, opens a terminal or runs a command.
fn command_scope() {
    let mut ordinary = json!({"threadId":THREAD,"turnId":TURN,"itemId":"row","startedAtMs":34,
        "command":"Hypothetical action","cwd":env::current_dir().unwrap(),"kind":"command",
        "approvalId":null,"availableDecisions":["accept","acceptForSession","decline","cancel"]});
    for (i, variant) in [
        json!({"kind":"writeStdin","approvalId":UUID}),
        json!({"kind":"humanCommand"}),
        json!({"kind":null}),
        json!({"kind":"unsupported"}),
        json!({"approvalId":UUID}),
        json!({"additionalPermissions":{"network":{"enabled":true}}}),
        json!({"networkApprovalContext":{"protocol":"https","host":"example.invalid"}}),
        json!({"environmentId":"another"}),
        json!({"itemId":null}),
        json!({"availableDecisions":["decline","acceptForSession"]}),
        json!({"availableDecisions":"accept"}),
        json!({"extraAuthority":"PRIVATE-UNSUPPORTED"}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut p = ordinary.clone();
        p["itemId"] = json!(format!("unsupported-{i}"));
        p.as_object_mut()
            .unwrap()
            .extend(variant.as_object().unwrap().clone());
        send(json!({"id":i,"method":"item/commandExecution/requestApproval","params":p}));
        assert_eq!(receive(), json!({"id":i,"result":{"decision":"decline"}}));
    }
    // The offered amendment is a different decision, never sent on Accept once.
    ordinary["proposedExecpolicyAmendment"] = json!(["hypothetical"]);
    ordinary["availableDecisions"][1] =
        json!({"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["hypothetical"]}});
    send(json!({"id":"single","method":"item/commandExecution/requestApproval","params":ordinary}));
    assert_eq!(
        receive(),
        json!({"id":"single","result":{"decision":"accept"}})
    );
}

// Synthetic app-server frames only: neither accepting nor declining edits a file.
fn challenge_consent(case: &str) {
    let scope = json!({"threadId":THREAD,"turnId":TURN});
    let event = |method: &str, item: &str| {
        let mut p = scope.clone();
        p["item"] = json!({"type":"fileChange","id":item,
            "status":if method=="item/started" {"inProgress"} else {"declined"},
            "changes":[{"kind":{"type":"update"},"path":"note.md","diff":"-old\n+original"}]});
        json!({"method":method,"params":p})
    };
    let request = |id: &str, item: &str| {
        json!({"id":id,"method":"item/fileChange/requestApproval",
        "params":{"threadId":THREAD,"turnId":TURN,"itemId":item,"startedAtMs":3}})
    };
    let start = event("item/started", "file");
    let end = event("item/completed", "file");
    let mut update = json!({"method":"item/fileChange/patchUpdated",
        "params":{"threadId":THREAD,"turnId":TURN,"itemId":"file",
            "changes":[{"kind":{"type":"update"},"path":"note.md","diff":"-old\n+different"}]}});
    let stale = request("first", "file");
    let mut frames = vec![start.clone()];
    match case {
        "proposal-ended" => frames.extend([end, stale]),
        "proposal-duplicate" => frames.extend([start, stale]),
        "proposal-changed" => frames.extend([update, stale]),
        "proposal-early" => frames = vec![update, start, stale],
        "proposal-queued-change" => frames.extend([stale, update]),
        "proposal-queued-kind" => {
            let mut ambiguous = end.clone();
            ambiguous["params"]["item"] = json!({"type":"reasoning","id":"file"});
            frames.extend([stale, ambiguous]);
        }
        "proposal-extended" => {
            let mut unsupported = stale.clone();
            unsupported["params"]["unexpected"] = json!("PRIVATE-FUTURE");
            frames.push(unsupported);
        }
        "proposal-queued-end" => frames.extend([stale, end]),
        "proposal-queued-duplicate" => frames.extend([stale, start]),
        "proposal-foreign" => {
            update["params"]["turnId"] = json!("other");
            frames.extend([update, stale]);
        }
        "proposal-single-use" => frames.push(stale),
        _ => panic!("unsupported fixture"),
    }
    // One pipe write: the pending-click test queues an affirmative decision
    // immediately, while the update is already in the provider stream.
    let batch = frames.iter().map(|v| format!("{v}\n")).collect::<String>();
    assert!(batch.len() < 4096);
    io::stdout().lock().write_all(batch.as_bytes()).unwrap();
    let allowed = matches!(case, "proposal-foreign" | "proposal-single-use");
    assert_eq!(
        receive(),
        json!({"id":"first","result":{"decision":if allowed{"accept"}else{"decline"}}})
    );
    send(request("retry", "file"));
    assert_eq!(
        receive(),
        json!({"id":"retry","result":{"decision":"decline"}})
    );
    // No stale click or duplicate request can authorize another item.
    send(event("item/started", "new"));
    send(request("fresh", "new"));
    assert_eq!(
        receive(),
        json!({"id":"fresh","result":{"decision":"accept"}})
    );
    send(event("item/completed", "new"));
}

fn answer_fixture(prompt: &str) {
    let delta = |id: &str, text: &str| {
        json!({"method":"item/agentMessage/delta",
        "params":{"threadId":THREAD,"turnId":TURN,"itemId":id,"delta":text}})
    };
    let complete = |id: &str, text: &str| {
        json!({"method":"item/completed",
        "params":{"threadId":THREAD,"turnId":TURN,"item":{"type":"agentMessage","id":id,"text":text}}})
    };
    match prompt {
        "answer-empty" => {
            send(delta("a", ""));
            send(complete("a", "OK β"));
        }
        "answer-tail" => {
            send(delta("a", "Hoàn "));
            let mut foreign = delta("a", "PRIVATE-WRONG");
            foreign["params"]["threadId"] = json!("other");
            send(foreign);
            let mut old = complete("a", "PRIVATE-WRONG");
            old["params"]["turnId"] = json!("previous");
            send(old);
            send(delta("a", "t"));
            send(complete("a", "Hoàn tất β"));
        }
        "answer-terminal" => {
            send(delta("a", "đồng "));
            send(
                json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{
                "id":TURN,"status":"completed","itemsView":"full","items":[
                    {"type":"agentMessage","phase":"final_answer","id":"a","text":"đồng bộ 👋"}
                ]}}}),
            );
            return;
        }
        "answer-repeat" => {
            send(complete("a", "Once"));
            send(complete("a", "Once"));
        }
        "answer-distinct" => {
            send(delta("a", "A"));
            send(delta("a", "A"));
            send(complete("a", "AA"));
            send(complete("b", "AA"));
        }
        "answer-conflict" => {
            send(delta("a", "visible"));
            send(complete("a", "PRIVATE-WRONG"));
        }
        "answer-late" => {
            send(complete("a", "visible"));
            send(delta("a", "PRIVATE-LATE"));
        }
        "answer-interleaved" => {
            send(delta("a", "1"));
            send(delta("b", "2"));
            send(complete("a", "1PRIVATE-LATE"));
        }
        "answer-tool-boundary" => {
            send(delta("a", "visible"));
            send(
                json!({"method":"item/started","params":{"threadId":THREAD,"turnId":TURN,
                "item":{"type":"reasoning","id":"other","summary":[]}}}),
            );
            send(complete("a", "visiblePRIVATE-LATE"));
        }
        _ => panic!("unknown answer fixture"),
    }
    send(
        json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"completed","items":[]}}}),
    );
}

fn usage_frame(thread: &str, turn: &str, total: i64) -> Value {
    let usage = json!({"last":{"inputTokens":100,"cachedInputTokens":70,
        "outputTokens":27,"reasoningOutputTokens":9,"totalTokens":total},
        "total":{"inputTokens":500,"outputTokens":254,"totalTokens":754,
            "cachedInputTokens":201,"reasoningOutputTokens":51,"cacheWriteInputTokens":14},
        "modelContextWindow":16384,"privateId":"PRIVATE-IGNORE"});
    json!({"method":"thread/tokenUsage/updated","params":{
        "threadId":thread,"turnId":turn,"tokenUsage":usage}})
}

fn usage_fixture(prompt: &str) {
    if prompt != "meter-before-ack" {
        send(usage_frame(THREAD, TURN, 127));
    }
    if matches!(prompt, "meter-hybrid" | "meter-request") {
        let mut hybrid = usage_frame(THREAD, TURN, 301);
        hybrid["id"] = if prompt == "meter-request" { json!("meter-request") } else { Value::Null };
        hybrid["result"] = json!({"private":"PRIVATE-HYBRID"});
        send(hybrid);
        if prompt == "meter-request" {
            let response = receive();
            assert_eq!(response["id"], "meter-request");
            assert_eq!(response["error"]["code"], -32601);
        }
    }
    send(usage_frame("foreign", TURN, 302));
    send(usage_frame(THREAD, "older", 303));
    // A route notification does not attest a served model or split counts
    // by model. Do not write its identity into the startup report.
    send(json!({"method":"model/rerouted","params":{
        "threadId":THREAD,"turnId":TURN,"fromModel":"fixture",
        "toModel":"fixture-other","reason":"fixture-only"}}));
    send(json!({"method":"item/agentMessage/delta","params":{
        "threadId":THREAD,"turnId":TURN,"itemId":"text","delta":"OK 字"}}));
    send(json!({"method":"item/completed","params":{"threadId":THREAD,
        "turnId":TURN,"item":{"type":"agentMessage","id":"text","text":"OK 字"}}}));
    let mut terminal = json!({"method":"turn/completed","params":{
        "threadId":THREAD,"turn":{"id":TURN,"status":"completed","items":[]}}});
    if prompt == "meter-bad-terminal" {
        terminal["params"]["turn"]["threadId"] = json!("different");
    }
    send(terminal);
}

fn codex() {
    assert!(env::var_os("DREAMING_PRIVATE_TEST_TOKEN").is_none());
    respond(
        "initialize",
        json!({"userAgent":"Codex Desktop/0.177.4 (Windows)"}),
    );
    assert_eq!(receive()["method"], "initialized");
    assert_eq!(
        respond("account/read", json!({"account":{"type":"chatgpt"}}))["refreshToken"],
        false
    );
    let mut req = receive();
    let isolated = req["method"] == "mcpServerStatus/list";
    if isolated {
        send(json!({"id":req["id"],"result":{"data":[]}}));
        req = receive();
        assert_eq!(req["params"]["environments"], json!([]));
        assert_eq!(req["params"]["approvalPolicy"], "never");
    }
    assert_eq!(req["params"]["sandbox"], "read-only");
    let sequenced_resume =
        req["method"] == "thread/resume" && req["params"]["threadId"] != THREAD;
    sequence::bind(&mut req);
    if req["method"] == "thread/resume" {
        assert_eq!(req["params"]["threadId"], THREAD);
    } else {
        assert_eq!(req["method"], "thread/start");
    }
    let model = match req["params"]["model"].as_str() {
        Some(model) => model,
        None if req["method"] == "thread/resume" => "fixture-resumed",
        None => "fixture-default",
    };
    let turns = if req["method"] == "thread/resume" {
        let prior = match model {
            "fixture-tip-change" => "different",
            "fixture-meter-reused-tip" => TURN,
            _ if sequenced_resume => TURN,
            _ => PRIOR_TURN,
        };
        json!([{"id":prior,"status":"completed","items":[]}])
    } else {
        json!([])
    };
    send(
        json!({"id":req["id"],"result":{"thread":{"id":THREAD,"status":{"type":"idle"},"turns":turns},
        "model":model,"cwd":env::current_dir().unwrap(),"approvalPolicy":req["params"]["approvalPolicy"],
        "approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false}}}),
    );
    if model == "fixture-tip-change" && req["method"] == "thread/resume" {
        let mut line = String::new();
        assert_eq!(
            io::stdin().read_line(&mut line).unwrap(),
            0,
            "must not receive follow-up"
        );
        return;
    }
    let start = receive();
    assert_eq!(start["method"], "turn/start");
    assert_eq!(start["params"]["threadId"], THREAD);
    assert_eq!(start["params"]["model"], model);
    assert_eq!(
        start["params"]["sandboxPolicy"],
        json!({"type":"readOnly","networkAccess":false})
    );
    let prompt = &start["params"]["input"][0]["text"];
    if prompt == "disconnect" {
        return;
    }
    if isolated {
        assert_eq!(start["params"]["environments"], json!([]));
    }
    let mut ack =
        json!({"id":start["id"],"result":{"turn":{"id":TURN,"items":[],"status":"inProgress"}}});
    match prompt.as_str() {
        Some("foreign-ack") => ack["result"]["turn"]["threadId"] = json!("different"),
        Some("bad-ack") => ack["result"]["turn"]["status"] = json!("failed"),
        Some("minimal-ack") => ack["result"]["turn"] = json!({"id":TURN}),
        Some("duplicate-ack") => send(ack.clone()),
        _ => {}
    }
    let mut started =
        json!({"method":"turn/started","params":{"threadId":THREAD,"turn":{"id":TURN}}});
    if prompt == "meter-unconfirmed-start" {
        started["params"]["turn"]["threadId"] = json!("different");
    }
    if prompt == "standard-meter-no-ack" {
        // Compatibility witness for the non-Direct runtime only.
        send(started);
        return usage_fixture("meter-hybrid");
    }
    if prompt == "standard-meter-bad-terminal" {
        send(ack);
        send(started);
        return usage_fixture("meter-bad-terminal");
    }
    if prompt == "meter-before-ack" {
        // Legal ordering: identify the turn, observe usage, then see ACK.
        send(started.clone());
        send(usage_frame(THREAD, TURN, 127));
    }
    if !matches!(prompt.as_str(), Some("no-ack" | "meter-unconfirmed-start")) {
        send(ack);
    }
    if prompt != "meter-before-ack" {
        send(started);
    }
    if let Some(name) = prompt.as_str().filter(|p| p.starts_with("meter-")) {
        return usage_fixture(name);
    }
    if let Some(name) = prompt.as_str().filter(|p| p.starts_with("answer-")) {
        return answer_fixture(name);
    }
    let retry = |th: &str, tu: &str, yes: bool| {
        json!({"method":"error","params":{
        "threadId":th,"turnId":tu,"willRetry":yes,
        "error":{"message":"PRIVATE-RETRY","additionalDetails":"PRIVATE-EXTRA"}}})
    };
    if prompt == "retry-series"
        || prompt == "retry-pause"
        || isolated
        || prompt.as_str().is_some_and(|text| text.ends_with("-ack"))
    {
        send(retry("other", TURN, true));
        send(retry(THREAD, "older", true));
        let mut malformed = retry(THREAD, TURN, true);
        malformed["params"]["willRetry"] = json!("true");
        send(malformed);
        let mut wrapped = retry(THREAD, TURN, true);
        wrapped["id"] = Value::Null;
        send(wrapped);
        send(retry(THREAD, TURN, true));
        send(retry(THREAD, TURN, true));
        send(retry("other", TURN, false));
    }
    if prompt == "retry-pause" {
        let action = receive();
        assert_eq!(action["method"], "turn/interrupt");
        send(retry(THREAD, TURN, true));
        send(
            json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"interrupted"}}}),
        );
        return;
    }
    if matches!(
        prompt.as_str(),
        Some("stop-race" | "stop-confirmed" | "stop-uncertain")
    ) {
        send(json!({"method":"item/agentMessage/delta","params":{
            "threadId":THREAD,"turnId":TURN,"itemId":"first","delta":"Before Stop"}}));
        let action = receive();
        assert_eq!(action["method"], "turn/interrupt");
        assert_eq!(action["params"], json!({"threadId":THREAD,"turnId":TURN}));
        // A receipt for the request is not the turn's terminal outcome.
        send(json!({"id":action["id"],"result":{}}));
        if prompt != "stop-uncertain" {
            let status = if prompt == "stop-confirmed" {
                "interrupted"
            } else {
                "completed"
            };
            send(json!({"method":"turn/completed","params":{
                "threadId":THREAD,"turn":{"id":TURN,"status":status}}}));
        }
        return;
    }
    let plan = |thread: &str, turn: &str, status: &str| {
        json!({"method":"turn/plan/updated","params":{
        "threadId":thread,"turnId":turn,"explanation":"PRIVATE-REASON","plan":[
            {"step":"Review <b>β</b>","status":status,"private":"PRIVATE-EXTRA"},
            {"step":"Compare totals","status":"pending"}
        ]}})
    };
    if matches!(
        prompt.as_str(),
        Some(
            "plan-series"
                | "plan-progress"
                | "plan-pending"
                | "isolated"
                | "minimal-ack"
                | "no-ack"
                | "duplicate-ack"
        )
    ) {
        send(plan(THREAD, TURN, "inProgress"));
        send(plan(THREAD, "unrelated", "completed"));
        send(plan("foreign", TURN, "completed"));
    }
    if prompt == "plan-progress" {
        // Give the paired Chromium exercise time to open the disclosure.
        // Not used for the protocol assertion below.
        std::thread::sleep(Duration::from_millis(2500));
        send(plan(THREAD, TURN, "completed"));
    }
    if prompt == "interrupt" || prompt == "plan-progress" {
        send(usage_frame(THREAD, TURN, 127));
        let action = receive();
        assert_eq!(action["method"], "turn/interrupt");
        assert_eq!(action["params"], json!({"threadId":THREAD,"turnId":TURN}));
        send(plan(THREAD, TURN, "completed"));
        send(usage_frame(THREAD, TURN, 311));
        send(
            json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"interrupted"}}}),
        );
        return;
    }
    if prompt == "retry-series" {
        send(retry(THREAD, TURN, false));
        send(retry(THREAD, TURN, true));
        let mut missing = retry(THREAD, TURN, true);
        missing["params"]["error"] = Value::Null;
        send(missing);
        send(retry(THREAD, TURN, true));
        // The real assistant delta below retires this final temporary hint.
    } else if prompt == "plan-series" {
        send(plan(THREAD, TURN, "completed"));
        send(plan(THREAD, TURN, "broken"));
        send(plan(THREAD, TURN, "pending"));
        let mut clear = plan(THREAD, TURN, "completed");
        clear["params"]["plan"] = json!([]);
        send(clear);
    } else if prompt.as_str().is_some_and(|s| s.starts_with("compact-")) || isolated {
        let completed = json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":TURN,
            "item":{"type":"contextCompaction","id":"PRIVATE-ITEM","summary":"PRIVATE-SUMMARY"}}});
        let legacy =
            json!({"method":"thread/compacted","params":{"threadId":THREAD,"turnId":TURN}});
        let mut foreign = completed.clone();
        foreign["params"]["threadId"] = json!("elsewhere");
        send(foreign);
        let mut old = legacy.clone();
        old["params"]["turnId"] = json!("unrelated");
        send(old);
        let mut observed = completed.clone();
        observed["method"] = json!("item/started");
        send(observed);
        if matches!(prompt.as_str(), Some("compact-both" | "compact-modern")) || isolated {
            send(completed.clone());
        }
        if matches!(prompt.as_str(), Some("compact-both" | "compact-legacy")) || isolated {
            send(legacy.clone());
            send(legacy);
        }
        if prompt == "compact-both" {
            send(completed);
        } else if prompt == "compact-error" {
            let mut bad = completed;
            bad["params"]["item"]["status"] = json!("failed");
            send(bad);
        }
    } else if prompt == "command-scope" {
        command_scope();
    } else if let Some(case) = prompt.as_str().filter(|p| p.starts_with("proposal-")) {
        challenge_consent(case);
    } else if matches!(prompt.as_str(), Some("file-accept" | "file-decline")) {
        let mut item = json!({"id":"change","type":"fileChange","status":"inProgress",
            "changes":[{"path":"src/before β.rs","kind":{"type":"update","move_path":"src/after.rs"},
                "diff":"-old text\n+new text"}],
            "environment":{"key":"PRIVATE-ENV"},"futureField":"PRIVATE-OTHER"});
        send(
            json!({"method":"item/started","params":{"threadId":THREAD,"turnId":TURN,"item":item}}),
        );
        send(
            json!({"id":"decision","method":"item/fileChange/requestApproval","params":{
            "threadId":THREAD,"turnId":TURN,"itemId":"change","reason":"Controlled file proposal"}}),
        );
        let allow = prompt == "file-accept";
        assert_eq!(
            receive(),
            json!({"id":"decision","result":{"decision":if allow {"accept"}else{"decline"}}})
        );
        item["status"] = json!(if allow { "completed" } else { "declined" });
        send(
            json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":TURN,"item":item}}),
        );
    } else if prompt == "observations" {
        // No request or callable tools, only provider-reported observations.
        for (index, kind) in [
            "mcpToolCall",
            "dynamicToolCall",
            "webSearch",
            "collabAgentToolCall",
        ]
        .into_iter()
        .enumerate()
        {
            for method in ["item/started", "item/completed"] {
                let mut item = json!({"id":format!("PRIVATE-ID-{index}"),"type":kind,
                    "arguments":{"key":"PRIVATE-ARG"},"result":"PRIVATE-RESULT",
                    "query":"PRIVATE-QUERY","senderThreadId":"PRIVATE-SESSION",
                    "receiverThreadIds":["PRIVATE-OTHER"],"prompt":"PRIVATE-PROMPT"});
                if kind != "webSearch" {
                    item["status"] = json!(if method == "item/started" {
                        "inProgress"
                    } else if kind == "collabAgentToolCall" {
                        "interrupted"
                    } else {
                        "failed"
                    });
                }
                send(
                    json!({"method":method,"params":{"threadId":THREAD,"turnId":TURN,"item":item}}),
                );
            }
        }
    } else if !isolated {
        let mut item = json!({"id":"tool","type":"commandExecution","command":"test",
            "status":"inProgress","environment":{"key":"PRIVATE-ENV"},"processId":"PRIVATE-PID",
            "commandActions":[{"type":"unknown","command":"PRIVATE-ACTION"}],
            "cwd":env::current_dir().unwrap(),"futureField":"PRIVATE-OTHER"});
        send(
            json!({"method":"item/started","params":{"threadId":THREAD,"turnId":TURN,"item":item}}),
        );
        let request = if prompt == "allow" {
            json!(27)
        } else {
            json!("27")
        };
        send(
            json!({"method":"item/commandExecution/requestApproval","id":request,"params":
            {"threadId":THREAD,"turnId":TURN,"itemId":"tool","command":"test","cwd":env::current_dir().unwrap()}}),
        );
        assert_eq!(
            receive(),
            json!({"id":request,"result":{"decision":if prompt=="allow" {"accept"}else{"decline"}}})
        );
        item["status"] = json!(if prompt == "allow" {
            "completed"
        } else {
            "declined"
        });
        if prompt == "allow" {
            item["exitCode"] = json!(0);
            item["durationMs"] = json!(28);
            item["aggregatedOutput"] = json!("fixture output");
        }
        send(
            json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":TURN,"item":item}}),
        );
    }
    send(usage_frame(THREAD, TURN, 105));
    send(usage_frame(THREAD, TURN, if prompt == "deny" { -1 } else { 127 }));
    send(usage_frame("foreign", TURN, 301));
    send(usage_frame(THREAD, "unrelated", 302));
    for (id, delta) in [("unrelated", "wrong"), (TURN, "OK "), (TURN, "字")] {
        send(
            json!({"method":"item/agentMessage/delta","params":{"threadId":THREAD,"turnId":id,"itemId":"text","delta":delta}}),
        );
    }
    send(
        json!({"method":"item/completed","params":{"threadId":THREAD,"turnId":TURN,"item":{"type":"agentMessage","id":"text","text":"OK 字"}}}),
    );
    send(
        json!({"method":"turn/completed","params":{"threadId":THREAD,"turn":{"id":TURN,"status":"completed","items":[]}}}),
    );
}

fn claude() {
    let args = env::args().collect::<Vec<_>>();
    assert!(args.windows(2).any(|p| p == ["--tools", ""]));
    assert!(args.iter().any(|v| v == "--restricted"));
    let input = receive();
    if input["session_id"] == UUID {
        assert!(args.windows(2).any(|p| p == ["--resume", UUID]));
    }
    assert_eq!(input["message"]["role"], "user");
    send(
        json!({"type":"system","subtype":"init","session_id":UUID,"tools":[],"uuid":"event-uuid","model":"fixture"}),
    );
    send(
        json!({"type":"stream_event","session_id":UUID,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"OK 字"}}}),
    );
    send(
        json!({"type":"assistant","session_id":UUID,"message":{"content":[{"type":"text","text":"OK 字"}]}}),
    );
    send(
        json!({"type":"result","session_id":UUID,"subtype":"success","is_error":false,"result":"OK 字"}),
    );
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    match env::args().nth(1).as_deref() {
        Some("app-server") => return codex(),
        Some("--print") => return claude(),
        _ => {}
    }
    let cwd = env::temp_dir().join(format!("dreaming process 字 {}", std::process::id()));
    fs::create_dir(&cwd).unwrap();
    env::set_var("DREAMING_PRIVATE_TEST_TOKEN", "never forward");
    for name in ["DREAMING_CODEX_BIN", "DREAMING_CLAUDE_BIN"] {
        env::set_var(name, env::current_exe().unwrap());
    }
    let runtime = NativeRuntime::from_env();
    let cases = [
        (Provider::Codex, "tip-unknown", Some(THREAD)),
        (Provider::Codex, "tip-changed", Some(THREAD)),
        (Provider::Codex, "answer-empty", None),
        (Provider::Codex, "answer-tail", Some(THREAD)),
        (Provider::Codex, "answer-terminal", None),
        (Provider::Codex, "answer-repeat", None),
        (Provider::Codex, "answer-distinct", None),
        (Provider::Codex, "answer-conflict", None),
        (Provider::Codex, "answer-late", None),
        (Provider::Codex, "answer-interleaved", None),
        (Provider::Codex, "answer-tool-boundary", None),
        (Provider::Codex, "allow", None),
        (Provider::Codex, "deny", Some(THREAD)),
        (Provider::Codex, "command-scope", None),
        (Provider::Codex, "compact-modern", None),
        (Provider::Codex, "compact-both", None),
        (Provider::Codex, "compact-legacy", Some(THREAD)),
        (Provider::Codex, "compact-start", Some(THREAD)),
        (Provider::Codex, "compact-error", None),
        (Provider::Codex, "plan-series", Some(THREAD)),
        (Provider::Codex, "retry-series", None),
        (Provider::Codex, "retry-series", Some(THREAD)),
        (Provider::Codex, "proposal-ended", None),
        (Provider::Codex, "proposal-extended", None),
        (Provider::Codex, "proposal-queued-kind", None),
        (Provider::Codex, "proposal-duplicate", None),
        (Provider::Codex, "proposal-changed", None),
        (Provider::Codex, "proposal-early", None),
        (Provider::Codex, "proposal-queued-change", None),
        (Provider::Codex, "proposal-queued-end", None),
        (Provider::Codex, "proposal-queued-duplicate", None),
        (Provider::Codex, "proposal-foreign", None),
        (Provider::Codex, "proposal-single-use", None),
        (Provider::Codex, "file-accept", None),
        (Provider::Codex, "file-decline", Some(THREAD)),
        (Provider::Codex, "standard-meter-no-ack", None),
        (Provider::Codex, "standard-meter-bad-terminal", None),
        (Provider::Codex, "meter-hybrid", None),
        (Provider::Codex, "meter-request", None),
        (Provider::Codex, "meter-unconfirmed-start", None),
        (Provider::Codex, "meter-bad-terminal", None),
        (Provider::Codex, "meter-reused-tip", Some(THREAD)),
        (Provider::Codex, "meter-before-ack", None),
        (Provider::Codex, "default", None),
        (Provider::Codex, "default", Some(THREAD)),
        (Provider::Codex, "no-ack", None),
        (Provider::Codex, "minimal-ack", None),
        (Provider::Codex, "bad-ack", None),
        (Provider::Codex, "duplicate-ack", None),
        (Provider::Codex, "foreign-ack", None),
        (Provider::Codex, "observations", None),
        (Provider::Codex, "isolated", None),
        (Provider::Codex, "disconnect", None),
        (Provider::Codex, "interrupt", None),
        (Provider::Codex, "cancel-at-send", None),
        (Provider::Claude, "initial", None),
        (Provider::Claude, "continue", Some(UUID)),
        (Provider::Claude, "invalid", Some("../session.json")),
    ];
    for (provider, prompt, resume) in cases {
        let (tx, rx) = mpsc::channel(4);
        let turn = NativeTurn {
            provider,
            prompt: prompt.into(),
            cwd: cwd.clone(),
            model: (prompt != "default").then(|| {
                match prompt {
                    "tip-changed" => "fixture-tip-change",
                    "meter-reused-tip" => "fixture-meter-reused-tip",
                    _ => "fixture",
                }
                .into()
            }),
            effort: None,
            resume: resume.map(Into::into),
            writable: false,
            no_tools: prompt == "isolated",
        };
        let mut events = vec![];
        let result = tokio::time::timeout(Duration::from_secs(12), async {
            let emit = |event| {
                if prompt == "cancel-at-send" && event == NativeEvent::Sending {
                    tx.try_send(NativeControl::Interrupt).unwrap();
                    return Err("Cancelled before send.".into());
                }
                match &event {
                    NativeEvent::Approval { id, .. } => {
                        tx.try_send(NativeControl::Decide {
                            id: "stale".into(),
                            allow: true,
                        })
                        .unwrap();
                        tx.try_send(NativeControl::Decide {
                            id: id.clone(),
                            allow: matches!(prompt, "allow" | "file-accept" | "command-scope")
                                || prompt.starts_with("proposal-"),
                        })
                        .unwrap();
                    }
                    NativeEvent::Started(_) if prompt == "interrupt" => {
                        tx.try_send(NativeControl::Interrupt).unwrap()
                    }
                    _ => {}
                }
                events.push(event);
                Ok(())
            };
            if provider == Provider::Codex && !turn.no_tools && !prompt.starts_with("standard-") {
                let prior = resume
                    .filter(|_| prompt != "tip-unknown")
                    .and_then(|thread| {
                        let previous = if prompt == "meter-reused-tip" { TURN } else { PRIOR_TURN };
                        dreaming_providers::process::DirectTip::observed(thread, previous)
                    });
                runtime.run_direct_codex(turn, rx, emit, prior).await
            } else {
                runtime.run(turn, rx, emit).await
            }
        })
        .await
        .expect("transport timed out");
        if prompt.starts_with("tip-") {
            let reason = result.unwrap_err();
            assert!(
                events.is_empty()
                    && reason.contains("Draft with Codex")
                    && !reason.contains(THREAD)
            );
            continue;
        }
        if matches!(
            prompt,
            "answer-empty"
                | "answer-tail"
                | "no-ack"
                | "minimal-ack"
                | "duplicate-ack"
                | "bad-ack"
                | "meter-reused-tip"
                | "meter-unconfirmed-start"
                | "isolated"
        ) {
            // A malformed acknowledgment or recycled turn cannot mint a witness.
            assert_eq!(
                events
                    .iter()
                    .filter(|e| matches!(e, NativeEvent::ConfirmedTip(_)))
                    .count(),
                usize::from(matches!(prompt, "answer-empty" | "answer-tail")),
                "{prompt}"
            );
        }
        if prompt.starts_with("answer-") {
            let (successful, expected): (_, &[&str]) = match prompt {
                "answer-empty" => (true, &["OK β"]),
                "answer-tail" => (true, &["Hoàn ", "t", "ất β"]),
                "answer-terminal" => (true, &["đồng ", "bộ 👋"]),
                "answer-repeat" => (true, &["Once"]),
                "answer-distinct" => (true, &["A", "A", "AA"]),
                "answer-interleaved" => (false, &["1", "2"]),
                _ => (false, &["visible"]),
            };
            let delivered: Vec<_> = events
                .iter()
                .filter_map(|e| match e {
                    NativeEvent::AnswerTail(t) => {
                        assert_eq!(prompt, "answer-terminal");
                        Some(t.as_str())
                    }
                    NativeEvent::Text(t) => Some(t.as_str()),
                    NativeEvent::Tool(_) | NativeEvent::Approval { .. } => {
                        panic!("unexpected action")
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(delivered, expected, "{prompt}");
            assert_eq!(result.is_ok(), successful, "{prompt}");
            assert_eq!(events.contains(&NativeEvent::Completed), successful);
            continue;
        }
        let start_models: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                NativeEvent::StartModel(model) => Some(model.as_str()),
                _ => None,
            })
            .collect();
        let retries: Vec<bool> = events
            .iter()
            .filter_map(|ev| match ev {
                NativeEvent::RetryReported(shown) => Some(*shown),
                _ => None,
            })
            .collect();
        if prompt == "retry-series" {
            assert_eq!(retries, [true, false, true, false, true, false]);
            assert!(
                result.is_ok()
                    && !events
                        .iter()
                        .any(|e| matches!(e, NativeEvent::Tool(_) | NativeEvent::Approval { .. }))
            );
            assert!(!format!("{events:?}").contains("PRIVATE-RETRY"));
        } else {
            assert!(retries.is_empty(), "{prompt}");
        }
        let notices = events
            .iter()
            .filter(|e| matches!(e, NativeEvent::ContextCompacted))
            .count();
        assert_eq!(
            notices,
            usize::from(matches!(
                prompt,
                "compact-both" | "compact-modern" | "compact-legacy"
            )),
            "{prompt}"
        );
        let reports: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                NativeEvent::ReportedPlan(report) => Some(serde_json::to_value(report).unwrap()),
                _ => None,
            })
            .collect();
        if prompt == "duplicate-ack" {
            assert_eq!(
                reports,
                [Value::Null],
                "A contradictory acknowledgment retires all live steps."
            );
        } else if prompt != "plan-series" {
            assert!(reports.is_empty(), "{prompt}");
        }
        match (prompt, resume) {
            ("plan-series", _) => {
                let expected = |status: &str| json!([{"step":"Review <b>β</b>","status":status},{"step":"Compare totals","status":"pending"}]);
                assert_eq!(
                    reports,
                    [
                        expected("inProgress"),
                        expected("completed"),
                        Value::Null,
                        expected("pending"),
                        Value::Null
                    ]
                );
                assert!(result.is_ok());
                assert!(!events
                    .iter()
                    .any(|e| matches!(e, NativeEvent::Approval { .. } | NativeEvent::Tool(_))));
            }
            ("command-scope", _) => {
                assert_eq!(start_models, ["fixture"]);
                let mut pending = None;
                let mut approvals = 0;
                let mut denied = 0;
                for event in &events {
                    match event {
                        NativeEvent::Approval { id, description } => {
                            assert!(description.contains("Hypothetical action"));
                            assert!(!description.contains("unsupported"));
                            assert!(pending.replace(id).is_none());
                            approvals += 1;
                        }
                        NativeEvent::ApprovalResolved(id) => assert_eq!(pending.take(), Some(id)),
                        NativeEvent::Tool(text) => {
                            assert!(!text.contains("PRIVATE-") && text.starts_with("Policy\n"));
                            denied += 1;
                        }
                        _ => {}
                    }
                }
                assert!(pending.is_none());
                assert_eq!((approvals, denied), (1, 12));
            }
            _ if prompt.starts_with("compact-") => {
                assert_eq!(start_models, ["fixture"]);
                assert!(!events
                    .iter()
                    .any(|e| matches!(e, NativeEvent::Tool(_) | NativeEvent::Approval { .. })));
            }
            _ if prompt.starts_with("proposal-") => {
                assert_eq!(start_models, ["fixture"]);
                let mut prompts = Vec::new();
                let mut resolved = Vec::new();
                for e in &events {
                    match e {
                        NativeEvent::Approval { id, description } => {
                            assert!(
                                description.contains("+original")
                                    && !description.contains("+different")
                            );
                            prompts.push(id);
                        }
                        NativeEvent::ApprovalResolved(id) => resolved.push(id),
                        _ => {}
                    }
                }
                let first_visible = prompt.starts_with("proposal-queued-")
                    || matches!(prompt, "proposal-foreign" | "proposal-single-use");
                assert_eq!(prompts.len(), 1 + usize::from(first_visible), "{prompt}");
                assert_eq!(resolved, prompts, "{prompt}");
                if first_visible {
                    assert_ne!(prompts[0], prompts[1]);
                }
                assert!(!events
                    .iter()
                    .any(|e| matches!(e,NativeEvent::Tool(t) if t.contains("PRIVATE-FUTURE"))));
            }
            (
                "allow" | "deny" | "file-accept" | "file-decline" | "retry-series"
                | "meter-before-ack" | "meter-hybrid" | "meter-request" | "standard-meter-bad-terminal",
                _,
            ) => {
                assert_eq!(start_models, ["fixture"])
            }
            ("observations", _) => {
                assert_eq!(start_models, ["fixture"]);
                let mut rows = vec![];
                for event in &events {
                    assert!(!matches!(event, NativeEvent::Approval { .. }));
                    if let NativeEvent::Tool(text) = event {
                        assert!(!text.contains("PRIVATE-"));
                        let (_, row) = text.split_once(' ').unwrap();
                        let v: Value = serde_json::from_str(row).unwrap();
                        assert_eq!(v.as_object().unwrap().len(), 2);
                        rows.push(v);
                    }
                }
                assert_eq!(rows.len(), 8);
                for (i, kind) in [
                    "mcpToolCall",
                    "dynamicToolCall",
                    "webSearch",
                    "collabAgentToolCall",
                ]
                .into_iter()
                .enumerate()
                {
                    let expected = if kind == "webSearch" {
                        ("unknown", "unknown")
                    } else if kind == "collabAgentToolCall" {
                        ("inProgress", "interrupted")
                    } else {
                        ("inProgress", "failed")
                    };
                    assert_eq!(rows[2 * i], json!({"type":kind,"status":expected.0}));
                    assert_eq!(rows[2 * i + 1], json!({"type":kind,"status":expected.1}));
                }
            }
            ("default", None) => assert_eq!(start_models, ["fixture-default"]),
            ("default", Some(_)) => assert_eq!(start_models, ["fixture-resumed"]),
            _ => assert!(start_models.is_empty(), "{prompt}"),
        }
        if matches!(prompt, "disconnect" | "invalid") {
            assert!(result.is_err());
            assert!(!events.contains(&NativeEvent::Completed));
            if prompt == "invalid" {
                assert!(events.is_empty());
            }
            continue;
        }
        result.unwrap();
        if prompt == "cancel-at-send" {
            assert_eq!(
                events,
                vec![
                    NativeEvent::Session(THREAD.into()),
                    NativeEvent::Interrupted
                ]
            );
            continue;
        }
        if prompt == "interrupt" {
            assert_eq!(events.last(), Some(&NativeEvent::Interrupted));
            assert!(!events.iter().any(|e| matches!(e,
                NativeEvent::Usage(_) | NativeEvent::StartModel(_))));
            continue;
        }
        assert_eq!(events.last(), Some(&NativeEvent::Completed));
        let text = events
            .iter()
            .filter_map(|e| {
                if let NativeEvent::Text(s) = e {
                    Some(s.as_str())
                } else {
                    None
                }
            })
            .collect::<String>();
        assert_eq!(text, "OK 字");
        let reports: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                NativeEvent::Usage(usage) => Some(serde_json::to_value(usage).unwrap()),
                _ => None,
            })
            .collect();
        if provider == Provider::Codex && !matches!(
            prompt,
            "deny" | "isolated" | "meter-hybrid" | "meter-request" | "meter-unconfirmed-start"
                | "meter-bad-terminal" | "meter-reused-tip" | "minimal-ack" | "bad-ack"
                | "duplicate-ack" | "foreign-ack"
        ) {
            assert_eq!(reports.len(), 1);
            assert_eq!(
                reports[0]["last"]["totalTokens"],
                if prompt == "standard-meter-no-ack" { 301 } else { 127 },
                "{prompt}"
            );
            assert_eq!(reports[0]["last"]["cachedInputTokens"], 70);
            assert_eq!(reports[0]["total"]["totalTokens"], 754);
            assert_eq!(reports[0]["modelContextWindow"], 16384);
            assert!(!reports[0].to_string().contains("PRIVATE-"));
            assert!(matches!(events[events.len() - 2], NativeEvent::Usage(_)));
        } else {
            assert!(
                reports.is_empty(),
                "no stale, malformed or unacknowledged usage: {prompt}"
            )
        }
        if matches!(prompt, "file-accept" | "file-decline") {
            let mut items = 0;
            let mut approvals = 0;
            for event in &events {
                match event {
                    NativeEvent::Approval { description, .. } => {
                        approvals += 1;
                        assert!(
                            description.contains("Controlled file proposal")
                                && description.contains("+new text")
                                && description.contains("src/after.rs")
                                && description.contains("threadId")
                        );
                    }
                    NativeEvent::Tool(raw) => {
                        items += 1;
                        let (_, payload) = raw.split_once(' ').unwrap();
                        let item: Value = serde_json::from_str(payload).unwrap();
                        assert!(!raw.contains("PRIVATE-") && item.get("id").is_none());
                        let change = &item["changes"][0];
                        assert_eq!(change["path"], "src/before β.rs");
                        assert_eq!(change["kind"]["move_path"], "src/after.rs");
                        assert_eq!(change["diff"], "-old text\n+new text");
                    }
                    _ => {}
                }
            }
            assert_eq!((items, approvals), (2, 1));
        }
        if matches!(prompt, "allow" | "deny") {
            let mut items = Vec::new();
            for event in &events {
                if let NativeEvent::Tool(raw) = event {
                    assert!(
                        !raw.contains("PRIVATE-"),
                        "native metadata exposed as activity"
                    );
                    let (method, json) = raw.split_once(' ').unwrap();
                    let v: Value = serde_json::from_str(json).unwrap();
                    assert_eq!(v["type"], "commandExecution");
                    assert_eq!(v["command"], "test");
                    assert_eq!(v["cwd"], ".");
                    assert!(v.get("id").is_none());
                    items.push((method, v));
                }
            }
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].0, "item/started");
            assert_eq!(items[1].0, "item/completed");
            if prompt == "allow" {
                assert_eq!(items[1].1["aggregatedOutput"], "fixture output");
                assert_eq!(items[1].1["exitCode"], 0);
                assert_eq!(items[1].1["durationMs"], 28);
            } else {
                assert_eq!(items[1].1["status"], "declined");
                assert!(items[1].1.get("exitCode").is_none());
            }
        }
        if provider == Provider::Codex {
            assert_eq!(
                &events[..3],
                &[
                    NativeEvent::Session(THREAD.into()),
                    NativeEvent::Sending,
                    NativeEvent::Sent
                ]
            );
        }
    }
    fs::remove_dir(cwd).unwrap();
    println!("{} isolated process scenarios passed", cases.len());
}
