"""Run inside a disconnected namespace. Never write raw process streams."""
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile

expected = "".join(
    f"id={name}_{phase} status={status}\n"
    for phase in ("first", "replay")
    for name, status in (("project_foreign", 409), ("project_absent", 422), ("write_denied", 422))
).encode()
with tempfile.TemporaryDirectory() as directory:
    markers = {name: "QA-" + secrets.token_hex(24)
               for name in ("QA_PROMPT_MARKER", "QA_ID_MARKER", "QA_PROJECT_MARKER")}
    child = subprocess.run([str(Path(sys.argv[1]).resolve())], cwd=directory, timeout=25,
                           env={"HOME": directory, "TMPDIR": directory, "PATH": "/usr/bin:/bin", **markers},
                           capture_output=True)
    if (child.returncode or child.stdout != expected or child.stderr
            or any(s.encode() in child.stdout + child.stderr for s in markers.values())):
        raise SystemExit("denial receipt check failed; child streams withheld")
    sys.stdout.buffer.write(expected)
