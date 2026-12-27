"""Write THIRD-PARTY-LICENSES.txt for everything linked into the released programs.

With --check only compare, for CI. Packages without a license file are listed."""
import json
import re
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

root = Path(__file__).resolve().parent.parent
TARGETS = ("x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu")
NAMES = re.compile(r"^(licen[sc]e|copying|copyright|notice|unlicense|ofl)", re.I)


def run(*command):
    return subprocess.run(command, cwd=root, check=True, capture_output=True, text=True,
                          encoding="utf8").stdout


linked = set()
for target in TARGETS:
    # Normal dependencies only: build scripts and procedural macros run at compile time.
    tree = run("cargo", "tree", "--locked", "-p", "diskara", "--target", target,
               "-e", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}")
    linked |= {tuple(m.groups()) for m in re.finditer(r"^(\S+) v(\S+)", tree, re.M)}

packages = json.loads(run("cargo", "metadata", "--locked", "--format-version", "1"))["packages"]
own = re.compile(r"^diskara")
texts, listed, missing = defaultdict(list), [], []
for p in sorted(packages, key=lambda p: (p["name"], p["version"])):
    if (p["name"], p["version"]) not in linked or own.match(p["name"]):
        continue
    folder = Path(p["manifest_path"]).parent
    # Workspace members of Nativyra share the license of their repository, but its
    # patched copies of other packages have their own.
    own_text = p["source"] or any(NAMES.match(f.name) for f in folder.iterdir())
    places = [folder] if own_text else [folder.parent.parent]
    label = f"{p['name']} {p['version']}"
    listed.append(f"{label}  ({p['license'] or 'see license text'})  {p['repository'] or ''}".rstrip())
    files = sorted(f for place in places for f in place.rglob("*")
                   if f.is_file() and NAMES.match(f.name) and f.suffix not in (".rs", ".py", ".toml")
                   and len(f.relative_to(place).parts) <= (3 if p["source"] else 1))
    for f in files:
        text = f.read_text("utf8", errors="replace").replace("\r\n", "\n").strip("\n\ufeff ")
        text = "\n".join(line.rstrip() for line in text.split("\n"))
        if text and label not in texts[text]:
            texts[text].append(label)
    if not files:
        missing.append(label)

line = "=" * 78
out = [
    "Diskara is licensed under the Apache License 2.0, see LICENSE.",
    "Its programs contain the following packages. Their license texts follow.",
    "The list covers the Windows and Linux programs with GPU support. Where a package",
    "offers a choice of licenses, Diskara uses it under Apache-2.0 or MIT if available.",
    "",
    *listed,
    "",
    "The Rust standard library is part of the programs as well. Copyright (c) The Rust",
    "Project Contributors, Apache-2.0 OR MIT, https://github.com/rust-lang/rust",
]
if missing:
    out += ["", "These packages declare the license above but ship no license file. The standard",
            "texts are included below, except for CC0-1.0, which has no conditions:", *("  " + m for m in missing)]
for text, users in sorted(texts.items(), key=lambda i: (i[1], i[0])):
    out += ["", line, "Used by: " + ", ".join(users), line, "", text]
result = "\n".join(out) + "\n"
path = root / "THIRD-PARTY-LICENSES.txt"
if "--check" in sys.argv:
    if not path.exists() or path.read_text("utf8") != result:
        sys.exit("THIRD-PARTY-LICENSES.txt is outdated, run python tools/make_licenses.py")
else:
    path.write_text(result, "utf8", newline="\n")
print(f"{len(listed)} packages, {len(texts)} texts, {len(missing)} without a file")
