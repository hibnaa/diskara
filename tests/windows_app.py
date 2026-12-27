"""End-to-end test of the release application on a temporary folder tree.

Usage: python tests/windows_app.py [BINARY] [--shots DIR] [--cpu | --gpu | --adaptive]
Uses its own data directory and indexes no disk."""
import csv
import json
import os
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from time import sleep

import win32clipboard

sys.path.insert(0, str(Path(__file__).parent))
from drive import Window  # noqa: E402


def make_tree(root):
    files = {
        "docs/report.txt": b"first line\nneedle in a haystack\nlast line\n",
        "docs/İstanbul günlüğü.md": "Güneş doğdu\nİğne burada: needle\n".encode(),
        "src/main.rs": b"fn main() {\n    let needle = 1;\n}\n",
        "src/target/out.rs": b"needle generated\n",
        "src/.gitignore": b"target/\n",
        "media/movie.mp4": os.urandom(3_000_000),
        "media/photo.jpg": os.urandom(400_000),
        "backup/data.zip": os.urandom(1_500_000),
    }
    for name, data in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    (root / "docs/utf16.txt").write_bytes("başlık\nneedle ünlü\n".encode("utf-16"))
    for i in range(300):
        path = root / f"many/item-{i:03}.dat"
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(b"x" * i)


def clipboard():
    win32clipboard.OpenClipboard()
    try:
        return win32clipboard.GetClipboardData(win32clipboard.CF_UNICODETEXT)
    finally:
        win32clipboard.CloseClipboard()


def check(binary, shots, *extra):
    with TemporaryDirectory() as temporary:
        base = Path(temporary).resolve()
        root, data = base / "tree", base / "data"
        data.mkdir()
        make_tree(root)
        (data / "settings.conf").write_text(
            "volume.default = no\nlanguage = en\ntheme = light\n", encoding="utf8")

        # The setting for the GPU instead of the command line.
        if "--adaptive" in extra:
            extra = [a for a in extra if a != "--adaptive"]
            with (data / "settings.conf").open("a", encoding="utf8") as f:
                f.write("gpu = yes\n")

        def shot(name):
            if shots:
                sleep(0.3)
                w.image(Path(shots) / f"{name}.png")

        with Window(binary, data, *extra, "--files", root) as w:
            # Name search: everything in the folder, then narrower queries.
            w.wait(lambda s: s.startswith("315 results"), "all entries")
            w.type("File name", "istanbul")
            w.wait(lambda s: s.startswith("1 results"), "folded Turkish match")
            w.type("File name", "ext:rs;txt")
            w.wait(lambda s: s.startswith("4 results"), "extension filter")
            w.type("File name", "size:>1mb")
            w.wait(lambda s: s.startswith("2 results"), "size filter")
            w.press("Size ▾")
            w.click(w.button("> 100 MB", "MenuItem"))
            w.wait(lambda s: s.startswith("0 results"), "filter from the menu")
            assert w.button("File name", "Edit").iface_value.CurrentValue == "size:>100mb"
            w.press("Regex", "CheckBox")
            w.type("File name", "^item-00[1-5]\\.dat$")
            w.wait(lambda s: s.startswith("5 results"), "regular expression")
            w.type("File name", "(")
            w.wait(lambda s: s.startswith("Invalid regular"), "regex error")
            w.press("Regex", "CheckBox")
            w.type("File name", "item-")
            w.wait(lambda s: s.startswith("300 results"), "plain text")
            w.click(w.button("Size", "DataItem"))  # largest first
            w.wait(lambda s: s.startswith("item-299"), "sorted row", kind="DataItem")
            w.click(w.button("item-299", "DataItem"), right=True)
            w.click(w.button("Copy path", "MenuItem"))
            w.wait(lambda s: s == "Copied", "copy notice")
            assert clipboard() == str(root / "many" / "item-299.dat")
            shot("files")

            # Columns change their width by dragging and fit after a double click.
            def wide():
                r = w.button("Name", "DataItem").rectangle()
                return r.right - r.left

            before = wide()
            w.drag(w.button("Name", "Separator"), 90)
            w.until(lambda: abs(wide() - before - 90) <= 2, "a wider column")
            w.click(w.button("Name", "Separator"), times=2)
            w.until(lambda: wide() < before, "a column that fits its content")

            # Content search with .gitignore, encodings, preview and folding.
            w.type("File name", "folder: docs")
            w.click(w.button("docs", "DataItem"), right=True)
            w.click(w.button("Search content here", "MenuItem"))
            w.type("Search inside files", "NEEDLE")
            w.press("Search")
            w.wait(lambda s: s.startswith("3 matches · 3 files"), "content matches")
            row = w.wait(lambda s: s.startswith("2: needle in a"), "line", kind="DataItem")
            w.click(w.button(row, "DataItem"))
            w.wait(lambda s: s == "3: last line", "preview", kind="DataItem")
            shot("content")
            w.press("Match case", "CheckBox")
            w.press("Search")
            w.wait(lambda s: s.startswith("0 matches"), "case-sensitive search")
            w.close()

        settings = (data / "settings.conf").read_text(encoding="utf8")
        assert "history = folder: docs" in settings, settings

        with Window(binary, data, *extra, "--content", root) as w:
            w.type("Search inside files", "needle")
            w.press("Search")
            w.wait(lambda s: s.startswith("4 matches"), "ignored folder")
            w.press(".gitignore", "CheckBox")
            w.press("Search")
            w.wait(lambda s: s.startswith("5 matches"), "ignored folder included")
            w.close()

        with Window(binary, data, *extra, "--analyze", root) as w:
            line = w.wait(lambda s: "309 Files" in s, "totals")
            assert " 6 Folders" in line, line
            w.wait(lambda s: s.startswith("media, 3."), "largest folder", kind="DataItem")
            shot("tree")
            w.click(w.button("media", "DataItem"), times=2)
            w.wait(lambda s: s.startswith("movie.mp4"), "expanded", kind="DataItem")
            w.key("left")
            w.key("left")
            exported = True
            for kind in ("CSV", "JSON"):
                w.press("Export")
                w.click(w.wait_for(kind, "MenuItem", ending="all files"))
                exported &= w.choose_folder(base)
                if exported:
                    w.wait(lambda s: s.startswith("Saved: ") and s.endswith(kind.lower()), "report")
            if exported:
                rows = list(csv.DictReader(next(base.glob("*.csv")).open(encoding="utf-8-sig")))
                # The scanned folder, its folders and all files.
                assert len(rows) == 316, len(rows)
                assert json.loads(next(base.glob("*.json")).read_text(encoding="utf8"))
            else:
                print("SKIPPED: export through the dialog of Windows")
            w.go("Largest files")
            w.wait(lambda s: s.startswith("movie.mp4"), "largest file", kind="DataItem")
            w.go("Largest folders")
            w.wait(lambda s: s.startswith("backup"), "largest folders", kind="DataItem")
            w.go("File types")
            w.wait(lambda s: s.startswith(".dat, "), "types", kind="DataItem")
            shot("types")
            w.go("Map")
            w.wait(lambda s: s.startswith("Map: " + str(root)), "map", kind="Image")
            shot("map")
            w.click(w.button("Map: ", "Image"), x=60)
            w.wait(lambda s: s.startswith("Map: " + str(root / "media")), "zoom", kind="Image")
            w.press("Parent folder")
            w.wait(lambda s: s.startswith(f"Map: {root} "), "zoom out", kind="Image")
            w.type("Filter", "ext:mp4")
            w.press("Analyze")
            w.wait(lambda s: "1 Files" in s, "filtered totals")
            w.go("Folders")
            w.wait(lambda s: s.startswith("media, "), "filtered folder", kind="DataItem")
            assert not [s for s in w.texts("DataItem") if s.startswith(("many", "docs"))]

            w.go("Settings")
            w.type("Folder path", "*.cache")
            w.press("Add")
            w.wait(lambda s: s == "*.cache", "exclusion")
            w.press("*.cache: Remove")
            w.press("Theme: Light")
            w.click(w.button("Dark", "CheckBox"))
            w.press("Language: English")
            w.click(w.button("Türkçe", "CheckBox"))
            w.wait(lambda s: s == "Görünüm", "Turkish settings")
            shot("settings")
            w.go("Disk Analizi")
            shot("map-dark")
            w.go("Klasörler")
            shot("tree-dark")
            w.close()
        settings = (data / "settings.conf").read_text(encoding="utf8")
        assert "theme = dark" in settings and "language = tr" in settings, settings
        assert "exclude" not in settings, settings
    print("Application test passed", *extra)


if __name__ == "__main__":
    args = sys.argv[1:]
    shots = None
    if "--shots" in args:
        i = args.index("--shots")
        shots = args[i + 1]
        del args[i:i + 2]
    options = [a for a in args if a.startswith("--")]
    binary = next((a for a in args if not a.startswith("--")), "target/release/diskara.exe")
    check(binary, shots, *options)
