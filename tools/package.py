"""Create dist/diskara-VERSION-PLATFORM.zip from the release build."""
import re
import sys
import zipfile
from pathlib import Path

root = Path(__file__).resolve().parent.parent
version = re.search(r'^version = "(.+)"', (root / "Cargo.toml").read_text("utf8"), re.M)[1]
name = f"diskara-{version}-{sys.argv[1]}"
binary = "diskara.exe" if sys.argv[1].startswith("windows") else "diskara"
dist = root / "dist"
dist.mkdir(exist_ok=True)
with zipfile.ZipFile(dist / f"{name}.zip", "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    info = zipfile.ZipInfo(f"{name}/{binary}", (2026, 1, 1, 0, 0, 0))
    info.external_attr = 0o755 << 16
    info.compress_type = zipfile.ZIP_DEFLATED
    z.writestr(info, (root / "target/release" / binary).read_bytes())
    for file in ("LICENSE", "THIRD-PARTY-LICENSES.txt", "README.md", "CHANGELOG.md"):
        z.write(root / file, f"{name}/{file}")
print(dist / f"{name}.zip")
