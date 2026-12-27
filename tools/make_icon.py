"""Draw assets/diskara.ico and assets/diskara.png. Same shape as look::app_icon."""
from math import atan2, hypot
from pathlib import Path

from PIL import Image

BLUE = (31, 95, 196, 255)


def sample(x, y):
    dx, dy = x - 0.42, y - 0.42
    r = hypot(dx, dy)
    if r < 0.40:
        angle = atan2(dy, dx)
        if r > 0.32:
            return BLUE
        if r < 0.08:
            return (255, 255, 255, 255)
        if 0.4 < angle < 2.2:
            return (244, 114, 48, 255)
        return (0, 184, 148, 255) if -1.6 <= angle <= 0.4 else (122, 176, 255, 255)
    along, across = (dx + dy) * 0.5 ** 0.5, abs(dx - dy) * 0.5 ** 0.5
    return BLUE if 0.36 < along < 0.74 and across < 0.07 else (0, 0, 0, 0)


n = 1024
image = Image.new("RGBA", (n, n))
image.putdata([sample((x + 0.5) / n, (y + 0.5) / n) for y in range(n) for x in range(n)])
# Premultiplied resizing avoids dark edges.
big = image.convert("RGBa")
sizes = {s: big.resize((s, s), Image.LANCZOS).convert("RGBA") for s in (16, 20, 24, 32, 48, 64, 256)}
assets = Path(__file__).resolve().parent.parent / "assets"
sizes[256].save(assets / "diskara.png", optimize=True)
sizes[256].save(assets / "diskara.ico", sizes=[(s, s) for s in sizes],
                append_images=[i for s, i in sizes.items() if s != 256])
