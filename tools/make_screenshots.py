"""Create docs/images from a synthetic folder, so that no private name is published."""
import random
import shutil
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from time import sleep

root = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(root / "tests"))
from drive import Window  # noqa: E402

demo = Path(r"C:\Users\Public\Demo")
FOLDERS = {
    "Photos/2025 Summer": ("jpg", 40, 4), "Photos/2026 Winter": ("jpg", 60, 5),
    "Videos": ("mp4", 7, 45), "Videos/Drafts": ("mov", 5, 20), "Music": ("flac", 30, 7),
    "Projects/diskara/src": ("rs", 25, 0.05), "Projects/website": ("js", 30, 0.2),
    "Projects/website/dist": ("dll", 6, 6), "Documents/Reports": ("pdf", 24, 1.5),
    "Documents/Letters": ("docx", 18, 0.4), "Backups": ("zip", 5, 40), "Tools": ("exe", 8, 9),
    "Data": ("dat", 14, 6),
}
WORDS = ["report", "budget", "holiday", "draft", "final", "review", "summary", "invoice", "plan", "notes"]

demo.mkdir()  # fails when the folder exists, so nothing of yours is removed below
try:
    r = random.Random(7)
    for folder, (extension, count, megabytes) in FOLDERS.items():
        (demo / folder).mkdir(parents=True, exist_ok=True)
        for i in range(count):
            name = f"{r.choice(WORDS)}-{r.choice(WORDS)}-{i + 1:02}.{extension}"
            with open(demo / folder / name, "wb") as f:
                f.truncate(int(megabytes * 2**20 * r.uniform(0.2, 1.8)))
    with TemporaryDirectory() as data:
        (Path(data) / "settings.conf").write_text(
            "volume.default = no\nlanguage = en\ntheme = light\n", encoding="utf8")
        with Window(sys.argv[1], data, "--files", demo) as w:
            w.type("File name", "report size:>1mb")
            w.wait(lambda s: "results" in s, "results")
            sleep(0.5)
            w.image(root / "docs/images/files.png")
            w.close()
        (Path(data) / "settings.conf").write_text(
            "volume.default = no\nlanguage = en\ntheme = dark\n", encoding="utf8")
        with Window(sys.argv[1], data, "--analyze", demo) as w:
            w.wait(lambda s: "Files" in s and "·" in s, "totals")
            w.go("Map")
            sleep(0.5)
            w.image(root / "docs/images/map.png")
            w.close()
finally:
    shutil.rmtree(demo)
