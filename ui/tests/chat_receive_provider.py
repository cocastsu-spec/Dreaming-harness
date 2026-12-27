"""Reviewed constant-only Codex stdio fixture for chat_receive_latency.py.

Install by prepending the exact reviewed absolute Python interpreter shebang.
No model, commands, credentials, network, tools, or existing account state.
"""
import json
import os
import re
import sys
import time
from pathlib import Path

COHORTS = {"idle": (10, 0.600), "warm": (20, 0.050), "burst": (20, 0.0)}
LABEL = re.compile(r"receive-(idle|warm|burst)-([0-2])\Z")


def require(ok):
    if not ok:
        raise RuntimeError("Invalid isolated receive fixture request")


def read(method=None):
    raw = sys.stdin.buffer.readline(128 * 1024 + 1)
    require(raw and len(raw) <= 128 * 1024 and raw.endswith(b"\n"))
    message = json.loads(raw)
    require(isinstance(message, dict) and (method is None or message.get("method") == method))
    return message


def frame(body):
    raw = json.dumps(body, separators=(",", ":"), ensure_ascii=True).encode("ascii") + b"\n"
    require(len(raw) <= 16 * 1024)
    return raw


def emit(**body):
    raw = frame(body)
    require(sys.stdout.buffer.write(raw) == len(raw))
    sys.stdout.buffer.flush()


def marker(label, ordinal):
    return f"[{label}-{ordinal:02}]"


def stamp(log, **record):
    log.write(json.dumps(record, separators=(",", ":")) + "\n")
    log.flush()


def main():
    home = Path.home()
    require(home.is_absolute() and Path.cwd() == home / "Dreaming demo β"
            and (home / "receive-latency-sandbox").read_bytes() == b"fixture-v1\n")
    thread = f"receive-fixture-{os.getpid()}"
    emit(id=read("initialize")["id"], result={"userAgent": "Receive latency fixture"})
    read("initialized")
    emit(id=read("account/read")["id"], result={"account": {"type": "chatgpt"}})
    request = read("thread/start")
    params = request["params"]
    require(params["sandbox"] == "read-only" and params["model"] == "fixture")
    emit(id=request["id"], result={
        "thread": {"id": thread, "status": {"type": "idle"}, "turns": []},
        "model": "fixture", "cwd": str(Path.cwd()), "approvalPolicy": "untrusted",
        "approvalsReviewer": "user", "sandbox": {"type": "readOnly", "networkAccess": False},
    })
    start = read("turn/start")
    received = time.monotonic_ns()
    inputs = start["params"]["input"]
    require(isinstance(inputs, list) and len(inputs) == 1)
    label = inputs[0]["text"]
    match = LABEL.fullmatch(label)
    require(match is not None)
    count, gap = COHORTS[match.group(1)]
    turn = "receive-fixed-turn"
    active = {"id": turn, "items": [], "status": "inProgress"}
    common = {"threadId": thread, "turnId": turn}
    with (home / f"stamps-{label}.ndjson").open("x", encoding="ascii") as log:
        stamp(log, kind="turn", receivedNs=received)
        emit(id=start["id"], result={"turn": active})
        emit(method="turn/started", params={"threadId": thread, "turn": active})
        # Single local synchronization gate BEFORE all timed emission; never
        # wait for each renderer/GET/readback. Confined to the disposable home.
        release = home / f"release-{label}"
        deadline = time.monotonic() + 12
        while not release.is_file():
            require(time.monotonic() < deadline)
            time.sleep(0.005)
        require(release.read_bytes() == b"go\n")
        for i in range(count):
            if gap:
                time.sleep(gap)
            raw = frame({"method": "item/agentMessage/delta", "params": {
                **common, "itemId": "text", "delta": marker(label, i)}})
            before = time.monotonic_ns()
            require(sys.stdout.buffer.write(raw) == len(raw))
            sys.stdout.buffer.flush()
            after = time.monotonic_ns()
            # The clock bracket encloses actual stdio write+flush, not this log.
            stamp(log, kind="delta", ordinal=i, preWriteNs=before, postFlushNs=after)
        emit(method="item/completed", params={**common, "item": {
            "type": "agentMessage", "id": "text",
            "text": "".join(marker(label, i) for i in range(count)),
        }})
        emit(method="turn/completed", params={"threadId": thread,
             "turn": dict(active, status="completed")})
        stamp(log, kind="finished", count=count)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        # Never print protocol contents, paths, home, or private IDs.
        raise SystemExit("Isolated receive fixture failed") from None
