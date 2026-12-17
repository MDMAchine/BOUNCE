"""Crop the Windows OS caption (title) bar off README screenshots and fix manifest sizes.

The capture harness (crates/bounce-cli/tests/app_screenshots.rs) grabs the DWM window rect, which
includes the OS caption bar in the user's accent colour. README shots show the app only.
Usage: uv run --no-project --with pillow python tools/crop_titlebar.py [docs/screenshots]
"""
import json
import sys
from pathlib import Path

from PIL import Image


def caption_rows(im):
    """Number of top rows that are mostly the OS accent blue."""
    px, (w, h) = im.load(), im.size
    xs = range(0, w, 4)
    n = 0
    for y in range(min(h, 80)):
        blue = sum(1 for x in xs if px[x, y][2] > 150 and px[x, y][2] - px[x, y][0] > 80)
        if blue / len(xs) <= 0.5:
            break
        n += 1
    return n


def main(folder):
    folder = Path(folder)
    man_path = folder / "manifest.json"
    man = json.loads(man_path.read_text(encoding="utf-8"))
    for shot in man["shots"]:
        p = folder / shot["file"]
        im = Image.open(p).convert("RGB")
        rows = caption_rows(im)
        if rows:
            im = im.crop((0, rows, im.width, im.height))
            im.save(p, optimize=True)
        shot["width"], shot["height"] = im.size
        print(f"{shot['file']}: cropped {rows} caption rows -> {im.size}")
    man["crop"] = "OS caption bar removed by tools/crop_titlebar.py"
    man_path.write_text(json.dumps(man, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "docs/screenshots")
