"""Fresh synthetic markers and strict status-only receipt. Never persist raw replies."""
import pathlib
import secrets
import subprocess
import sys
import tempfile

expected = b"""id=a_saved admission=200 receipts=1 selections=1 user_turns=1 inert_starts=1 provider_result=none
id=b_readback status=200 reused_a_prefix=no full_b_transcript=yes foreign_markers=0
id=b_view_model stale_a_workspace=refused stale_a_selection=unresolved b_selection=resolved
id=b_denials old_project=409 old_selection=409 a_chat_delta=0 b_chat_delta=0 inert_start_delta=0
id=return_a replay=200 same_receipt=yes same_selection=yes same_turn=yes a_chat_delta=0 b_chat_delta=0 inert_start_delta=0
"""
exe = pathlib.Path(sys.argv[1]).resolve(strict=True)
with tempfile.TemporaryDirectory() as tmp:
    marks = {k: "QA-" + secrets.token_hex(24) for k in ("QA_ID", "QA_A", "QA_B")}
    result = subprocess.run([str(exe)], cwd=tmp, timeout=30, capture_output=True,
                            env={"HOME": tmp, "TMPDIR": tmp, "PATH": "/usr/bin:/bin", **marks})
    if result.returncode or result.stderr or result.stdout != expected or any(
            m.encode() in result.stdout + result.stderr for m in marks.values()):
        sys.exit("project_scope failed; raw streams withheld")
    sys.stdout.buffer.write(result.stdout)
