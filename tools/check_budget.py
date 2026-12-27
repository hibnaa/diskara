"""Fail when the release binary or dependency graph grows beyond tools/budget.json.

Raise a limit only together with the reason, in the same commit."""
import json
import re
import subprocess
import sys
from pathlib import Path

root = Path(__file__).resolve().parent.parent
budget = json.loads((root / "tools/budget.json").read_text("utf8")).get(sys.platform, {})
binary = root / "target/release" / ("diskara.exe" if sys.platform == "win32" else "diskara")
tree = subprocess.run(
    ["cargo", "tree", "--locked", "-p", "diskara", "-e", "normal", "--prefix", "none"],
    cwd=root, check=True, capture_output=True, text=True, encoding="utf8").stdout
crates = {re.match(r"\S+ v\S+", line)[0] for line in tree.splitlines() if line}
actual = {"binary_bytes": binary.stat().st_size, "crates": len(crates)}
failed = False
for key, value in actual.items():
    limit = budget.get(key)
    over = limit is not None and value > limit
    failed |= over
    # Record a limit for this platform after the first measured build.
    print(f"{key}: {value:,} of {limit or 'no recorded limit'}{'  OVER BUDGET' if over else ''}")
sys.exit(failed)
