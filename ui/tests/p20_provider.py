"""C1.2 synthetic stdio workload. Previously recorded timings keep their original fixture hash."""
import json
import os
import time
import sys
from pathlib import Path


def install_fixture(root):
    (root / "p20-sandbox").touch()
    fixture = root / "provider"
    fixture.write_text(f"#!{sys.executable}\n" + Path(__file__).read_text())
    fixture.chmod(0o700)
    return fixture


def now():
    return time.monotonic_ns() / 1e6


def read(method):
    request = json.loads(input())
    if request["method"] != method:
        raise ValueError("Unexpected request")
    return request


def emit(**body):
    print(json.dumps(body), flush=True)


def last_turn(home, thread):
    # The labels describe workloads, not thread IDs. Both foreground and
    # background can follow alpha in one chat, or run in different chats.
    stamps = []
    for label in ("alpha", "beta", "foreground", "background"):
        path = home / (label + ".json")
        if not path.exists():
            continue
        record = json.loads(path.read_text())
        if record["threadId"] == thread:
            if record["turnId"] != "turn-" + label:
                raise ValueError("Invalid fixture turn")
            stamps.append(record)
    if not stamps:
        raise ValueError("Unknown fixture thread")
    return max(stamps, key=lambda record: record["turnReceived"])["turnId"]


def main():
    home = Path.home()
    if not (home / "p20-sandbox").is_file() or Path.cwd() != home / "Dreaming demo β":
        raise RuntimeError("Requires core_p20.py's synthetic project")
    thread = f"test-{os.getpid()}"
    emit(id=read("initialize")["id"], result={"userAgent": "P20 fixture"})
    read("initialized")
    emit(id=read("account/read")["id"], result={"account": {"type": "chatgpt"}})
    request = json.loads(input())
    params = request["params"]
    turns = []
    if request["method"] == "thread/resume":
        thread = params["threadId"]
        turns.append({"id": last_turn(home, thread), "status": "completed", "items": []})
    elif request["method"] != "thread/start":
        raise ValueError("Expected start or resume")
    if params["sandbox"] != "read-only" or params["model"] != "fixture":
        raise ValueError("Expected isolated fixture")
    emit(id=request["id"], result={
        "thread": {"id": thread, "status": {"type": "idle"}, "turns": turns},
        "model": "fixture", "cwd": str(Path.cwd()), "approvalPolicy": "untrusted",
        "approvalsReviewer": "user", "sandbox": {"type": "readOnly", "networkAccess": False},
    })
    start = read("turn/start")
    received = now()
    label = start["params"]["input"][0]["text"]
    if label not in {"alpha", "beta", "foreground", "background"}:
        raise ValueError("Unknown workload")
    turn = "turn-" + label
    active = {"id": turn, "items": [], "status": "inProgress"}
    emit(id=start["id"], result={"turn": active})
    common = {"threadId": thread, "turnId": turn}
    emit(method="turn/started", params={"threadId": thread, "turn": active})
    stamps = []
    if label in {"alpha", "beta"}:
        diff = ("--- a/x\n+++ b/x\n@@ -1 +1 @@\n" + "-before\n+after\n" * 1024)[:12288]
        emit(method="item/commandExecution/outputDelta", params={**common, "itemId": "tool", "delta": diff})
        chunks = [("line of transcript. " * 2560)[:49152 - len(label)] + label]
    else:
        count = 20 if label == "foreground" else 48
        chunks = [f"[{label[0]}{i:02}]" for i in range(count)]
    for chunk in chunks:
        if len(chunks) > 1:
            time.sleep(0.05)
        stamps.append(now())
        emit(method="item/agentMessage/delta", params={**common, "itemId": "text", "delta": chunk})
    emit(method="item/completed", params={**common, "item": {
        "type": "agentMessage", "id": "text", "text": "".join(chunks),
    }})
    with (home / (label + ".json")).open("x") as f:
        json.dump({"turnReceived": received, "preWrite": stamps, "threadId": thread, "turnId": turn}, f)
    emit(method="turn/completed", params={"threadId": thread, "turn": dict(active, status="completed")})


if __name__ == "__main__":
    main()
