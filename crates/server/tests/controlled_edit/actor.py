#!/usr/bin/python3 -I
"""Controlled app-server transcript with actual, fixed, test-owned local actions.

Only installed by the Rust harness into a fresh private directory. It never
interprets a command, path, patch or program supplied by the chat request.
"""
import hashlib
import json
from difflib import unified_diff
from pathlib import Path
import subprocess
import sys
from time import monotonic_ns


def put(**body):
    print(json.dumps(body), flush=True)


def get(method):
    req = json.loads(input())
    assert req["method"] == method
    return req


def answer(method, **result):
    req = get(method)
    put(id=req["id"], result=result)
    return req.get("params")


def event(method, **data):
    put(method=method, params=dict(threadId="simulated-session", turnId=turn_id, **data))


def test(step, expected_code, expected_line):
    cmd = ["/usr/bin/python3", "-I", "-B", "-S", "check.py"]
    item = dict(type="commandExecution", id=step, command=" ".join(cmd), cwd=str(Path.cwd()))
    event("item/started", item=dict(item, status="inProgress"))
    start = monotonic_ns()
    result = subprocess.run(cmd, text=True, timeout=5, stdin=subprocess.DEVNULL,
                            capture_output=True, env={"LANG": "C.UTF-8"})
    elapsed = (monotonic_ns() - start) // 1_000_000
    assert result.returncode == expected_code and expected_line in result.stdout
    assert not result.stderr
    item.update(status="failed" if result.returncode else "completed",
                durationMs=elapsed, exitCode=result.returncode, aggregatedOutput=result.stdout)
    event("item/completed", item=item)


def main():
    # Injected by the owner test at materialization. Never accept a root,
    # binary or manifest over the wire. The repository copy is not runnable.
    global turn_id
    inode, initial, fixed = __OWNED_FIXTURE__
    project = Path.cwd()
    assert sys.argv[1] == "app-server" and sys.flags.isolated
    assert project == Path(__file__).resolve().parent.parent / "Dreaming demo β"
    assert project.stat().st_ino == inode
    entries = {p.name: p for p in project.iterdir() if p.name != ".git"}
    # The Rust owner supplies two complete manifests, not a caller-selected
    # mode. Only the exact reviewed tree may reach the restart test.
    resume = entries.keys() == fixed.keys()
    hashes = fixed if resume else initial
    assert entries.keys() == hashes.keys()
    for name, file in entries.items():
        assert file.is_file() and not file.is_symlink() and file.stat().st_nlink == 1
        assert hashlib.sha256(file.read_bytes()).hexdigest() == hashes[name]

    answer("initialize", userAgent="controlled/0.172.0", codexHome=str(project.parent / "isolated"))
    get("initialized")
    answer("account/read", requiresOpenaiAuth=True, account={"type": "chatgpt"})
    answer("config/read", config=dict(
        model_provider="openai", web_search="disabled", allow_login_shell=False,
        shell_environment_policy=dict(inherit="core", ignore_default_excludes=False,
                                      experimental_use_profile=False),
        mcp_servers={}, features=dict(hooks=False, apps=False, multi_agent=False),
        sandbox_workspace_write=dict(exclude_slash_tmp=True, exclude_tmpdir_env_var=True,
                                     network_access=False, writable_roots=[])))
    answer("mcpServerStatus/list", data=[])
    sandbox = dict(type="workspaceWrite", networkAccess=False,
                   excludeSlashTmp=True, excludeTmpdirEnvVar=True, writableRoots=[])
    turn_id = "recheck" if resume else "demo"
    previous = [dict(id="demo", status="completed", items=[])] if resume else []
    start = answer("thread/resume" if resume else "thread/start",
                   thread=dict(id="simulated-session", turns=previous, status={"type": "idle"}),
                   model="fixture", modelProvider="openai", cwd=str(project),
                   runtimeWorkspaceRoots=[str(project)], approvalPolicy="never",
                   approvalsReviewer="user", sandbox=sandbox)
    assert start["sandbox"] == "workspace-write"
    if resume:
        assert start["threadId"] == "simulated-session"
    params = answer("turn/start", turn={"id": turn_id, "items": [], "status": "inProgress"})
    assert params["threadId"] == "simulated-session"
    policy = params["sandboxPolicy"]
    assert policy["writableRoots"] == [str(project)] and not policy["networkAccess"]
    prompt = params["input"][0]["text"]
    assert "Respect the rounding convention." in prompt
    event("turn/started", turn={"id": turn_id})
    if resume:
        assert prompt.endswith("Recheck the invoice without editing.")
        test("verify", 0, "PASS tie.json: 62 cents")
        event("turn/completed", turn=dict(id=turn_id, status="completed", items=[]))
        return
    assert prompt.endswith("Fix the invoice total and add a regression.")
    test("red", 1, "FAIL bulk.json: expected 8 cents, got 6")

    changes = ["pricing.py", "suite.json", "tie.json"]
    # Match v2 FileUpdateChange. No pending diff before the writes; completed
    # changes carry the same observed hunks as the final turn patch.
    item = dict(type="fileChange", id="changed", changes=[
        dict(path=name, kind={"type": "add"} if name == "tie.json"
             else {"type": "update", "move_path": None}, diff="") for name in changes
    ])
    event("item/started", item=dict(item, status="inProgress"))
    before = {p: Path(p).read_text() for p in changes[:2]}
    price = before["pricing.py"].replace(" * 100", " * 100 * quantity").replace(
        "ROUND_HALF_EVEN)) * quantity", "ROUND_HALF_EVEN))")
    Path("pricing.py").write_text(price)
    with Path("tie.json").open("x") as output:
        output.write('["0.125", 5, 62]\n')
    suite = json.loads(before["suite.json"])
    suite.append("tie.json")
    Path("suite.json").write_text(json.dumps(suite) + "\n")
    patch = ""
    for change in item["changes"]:
        path = change["path"]
        old = before.get(path, "")
        new = Path(path).read_text()
        patch += f"diff --git a/{path} b/{path}\n"
        if path not in before:
            patch += "new file mode 100644\n"
        change["diff"] = "".join(unified_diff(old.splitlines(True), new.splitlines(True),
                                              f"a/{path}" if old else "/dev/null", f"b/{path}"))
        patch += change["diff"]
    event("item/completed", item=dict(item, status="completed"))
    event("turn/diff/updated", diff=patch)
    test("green", 0, "PASS tie.json: 62 cents")
    summary = "Controlled run: one failing line fixed. All three checks now pass."
    event("item/agentMessage/delta", itemId="result", delta=summary)
    event("item/completed", item=dict(type="agentMessage", id="result", text=summary))
    event("turn/completed", turn=dict(id=turn_id, status="completed", items=[]))


if __name__ == "__main__":
    main()
