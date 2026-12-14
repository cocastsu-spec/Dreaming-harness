"""Small disposable project. Run from its root with python3 -I -B -S check.py."""
import json
from pathlib import Path
from runpy import run_path

line_cents = run_path("pricing.py")["line_cents"]
checks = json.loads(Path("suite.json").read_text())
failed = False
for name in checks:
    price, quantity, expected = json.loads(Path(name).read_text())
    actual = line_cents(price, quantity)
    if actual != expected:
        failed = True
        print(f"FAIL {name}: expected {expected} cents, got {actual}")
    else:
        print(f"PASS {name}: {actual} cents")
raise SystemExit(int(failed))
