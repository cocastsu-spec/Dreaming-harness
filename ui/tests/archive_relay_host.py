"""Optimized native host smoke for Archive epochs and ordinary Relay.

No browser/clipboard or inference. Hold an original serialized, paired
request before host delivery; after the archived endpoint is restored,
deliver those exact bytes. The provider is a local controlled stdio child.
"""
import argparse
import http.cookiejar
import json
import os
import tempfile
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import HTTPCookieProcessor, Request, build_opener

from browser import digest, service


class Client:
    def __init__(self, origin, token=None):
        self.origin = origin
        self.opener = build_opener(HTTPCookieProcessor(http.cookiejar.CookieJar()))
        if token is not None:
            self.result("pair", {"token": token}, 200)

    def construct(self, endpoint, payload=None, origin=None):
        headers={"Origin":origin or self.origin}
        raw=None
        if payload is not None:
            raw=json.dumps(payload,sort_keys=True,separators=(",",":")).encode()
            headers["Content-Type"]="application/json"
        return Request(self.origin+"/api/v1/"+endpoint,data=raw,headers=headers)

    def send(self, request):
        try:
            response=self.opener.open(request,timeout=4)
        except HTTPError as e:
            response=e
        with response:
            raw=response.read()
            is_json=response.headers.get_content_type()=="application/json"
            return response.code, json.loads(raw) if raw and is_json else None

    def result(self, path, payload=None, expected=200, origin=None):
        code, body=self.send(self.construct(path,payload,origin))
        assert code==expected,(path,code,expected)
        return body


def status(client, title):
    return next(t for t in client.result("chat")["threads"] if t["title"]==title)


def settled(client, count):
    deadline=time.monotonic()+8
    while time.monotonic()<deadline:
        state=client.result("chat")
        if (len(state["threads"])==2
            and all(t["status"]=="completed" for t in state["threads"])
            and sorted(x["stage"] for x in state["inbox"])==["consumed"]*count+["replied"]*count):
            return state
        time.sleep(.025)
    raise AssertionError("Controlled pair did not settle with expected receipts")


def archive(client, project, thread, desired):
    payload={"projectId":project,"threadId":thread["id"],"turnId":thread["turnId"],
        "titleRevision":thread["titleRevision"],"pinRevision":thread["pinRevision"],
        "archiveRevision":thread["archiveRevision"],"archived":desired}
    changed=client.result("chat/archive",payload)
    assert changed["archived"]==desired and changed["archiveRevision"]==thread["archiveRevision"]+1
    return {**thread,"archived":desired,"archiveRevision":changed["archiveRevision"]}


def run(args, origin, token, root, report):
    client=Client(origin,token)
    project=client.result("chat")["projectId"]
    first, second="Ordinary Codex recipient", "Ordinary Claude sender"
    for provider,title in (("codex",first),("claude",second)):
        client.result("chat/send",{"projectId":project,"requestId":title,"provider":provider,
                                  "model":"fixture","prompt":title})
        deadline=time.monotonic()+4
        while status(client,title)["status"]!="completed":
            assert time.monotonic()<deadline
            time.sleep(.02)
    pre=settled(client,0)
    assert [t["archiveRevision"] for t in pre["threads"]]==[0,0]
    starts_path=root/"supervisor-loopback-history"/"fixture-started-turns.log"
    count=lambda:len(starts_path.read_text().splitlines())

    a,b=status(client,first),status(client,second)
    def relay(request_id, sender=None, recipient=None):
        payload={"projectId":project,"requestId":request_id,"senderThreadId":b["id"],
                 "recipientThreadId":a["id"],"prompt":"Ask for the bounded result."}
        if sender is not None:
            payload["expectedArchiveV1"]={"senderRevision":sender,"recipientRevision":recipient}
        return payload

    # A receipt created by an older client is still readable, and old
    # envelopes can start exactly once while both chats are never archived.
    prior=relay("legacy-never-archived")
    assert count()==1
    client.result("messages/send",prior)
    settled(client,1)
    assert count()==2
    report["cases"].append({"id":"legacy-epoch-zero-compatible","result":"PASS"})
    a,b=status(client,first),status(client,second)
    known=None if args.expect_old_release else 0
    defensive_origin=client.construct("messages/send",relay("wrong-origin",known,known),"https://outside.example")
    assert client.send(defensive_origin)[0]==403
    Client(origin).result("messages/send",relay("anonymous",known,known),401)
    client.result("messages/send",{**relay("wrong-project",known,known),"projectId":"unrelated"},409)
    # Capture the unchanged bytes before doing any Archive/Restore. The
    # pre-fix control takes a truly legacy shape (no unknown JSON field).
    held=client.construct("messages/send",relay("held-recipient",None if args.expect_old_release else 0,0))
    legacy_held=client.construct("messages/send",relay("legacy-held-recipient"))
    direct_held=client.construct("chat/send",{"projectId":project,"requestId":"held-direct",
        "threadId":a["id"],"provider":"codex","prompt":"Do not start held Direct",
        "expectedArchiveRevision":0})
    arc=archive(client,project,a,True)
    # Another request while currently archived exercises the existing
    # positive isolation gate independently of the restored edge.
    client.result("messages/send",relay("while-archived"),422)
    restored=archive(client,project,arc,False)
    assert restored["archiveRevision"]==2
    oldest_snapshot=settled(client,1)
    assert status(client,first)==restored
    assert client.send(direct_held)[0]==409
    restored_reply=client.send(held)[0]
    if args.expect_old_release:
        assert restored_reply==200
        settled(client,2)
        assert count()==3
        report["cases"].append({"id":"old-host-actually-dispatched-held-relay-after-restore",
                                "result":"RED_WITNESSED","http":restored_reply,"fixtureStarts":3})
        return
    assert restored_reply==409 and client.send(legacy_held)[0]==409
    assert settled(client,1)==oldest_snapshot and count()==2
    report["cases"].append({"id":"stale-recipient-and-direct-held-across-restore",
        "result":"PASS","authorized":200,"denied":[401,403,409,422],
        "staleRelay":restored_reply,"extraStarts":0})
    client.result("messages/send",prior)
    client.result("messages/send",{**prior,"expectedArchiveV1":{"senderRevision":0,"recipientRevision":2}})
    assert settled(client,1)==oldest_snapshot and count()==2
    report["cases"].append({"id":"stable-legacy-receipt-is-readback-even-with-new-precondition",
                           "result":"PASS","extraStarts":0})

    late_sender=client.construct("messages/send",relay("held-sender",0,2))
    arc=archive(client,project,b,True)
    restored_sender=archive(client,project,arc,False)
    assert restored_sender["archiveRevision"]==2
    both=settled(client,1)
    assert client.send(late_sender)[0]==409
    client.result("messages/send",relay("legacy-no-epoch-now"),409)
    client.result("messages/send",{**relay("null-marker"),"expectedArchiveV1":None},422)
    client.result("messages/send",relay("missing-local-recipient-witness",2,None),409)
    assert settled(client,1)==both and count()==2
    report["cases"].append({"id":"stale-sender-legacy-and-invalid-new-witness-denied",
                           "result":"PASS","extraStarts":0})

    fresh=relay("fresh-ordinary-peer",2,2)
    client.result("messages/send",fresh)
    end=settled(client,2)
    assert count()==3
    assert all(t["archiveRevision"]==2 and not t["archived"] for t in end["threads"])
    client.result("messages/send",fresh)
    assert settled(client,2)==end and count()==3
    report["cases"].append({"id":"fresh-explicit-peer-intent-only-starts-once",
                           "result":"PASS","newCodexStarts":1})


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    for p in ("server","dist","out"):
        parser.add_argument("--"+p,type=lambda x,p=p:Path(x).resolve(strict=p!="out"),required=True)
    parser.add_argument("--revision",required=True)
    parser.add_argument("--expect-old-release",action="store_true")
    args=parser.parse_args()
    fixture=Path(os.environ["DREAMING_SUPERVISOR_FIXTURE"]).resolve(strict=True)
    assert fixture.stem.replace("-","_").startswith("supervisor_loopback_")
    args.out.mkdir(parents=True,exist_ok=True)
    report={"revision":args.revision,"host":digest(args.server),"fixture":digest(fixture),
        "browser":False,"liveProvider":False,"cases":[],"complete":False}
    try:
        with tempfile.TemporaryDirectory(prefix="dreaming-archive-relay-") as tmp:
            root=Path(tmp)
            with service(args,root,process_fixture=fixture) as (origin,token):
                run(args,origin,token,root,report)
        report["complete"]=True
    finally:
        (args.out/"cases.json").write_text(json.dumps(report,indent=2)+"\n")
    print("Archive Relay host cases:",len(report["cases"]))
