"""v0.1.0 review fixes (2026-12-16): user-facing strings are US English, README screenshots carry no
Windows OS title bar.

Run: uv run --with pillow --with pytest pytest tests/test_v01_us_english_titlebar.py -v
"""
import json
import re
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
SHOTS = ROOT / "docs" / "screenshots"

# Files whose string literals reach a user: app UI, Explorer menu, FFI preset list, CLI help/output,
# built-in preset names, screenshot captions.
UI_FILES = [
    "crates/bounce-core/src/preset.rs",
    "crates/bounce-ffi/src/lib.rs",
    "crates/bounce-cli/src/main.rs",
    "crates/bounce-cli/tests/app_screenshots.rs",
    "shell/win/src/lib.rs",
    *[str(p.relative_to(ROOT)).replace("\\", "/") for p in (ROOT / "app" / "lib").glob("*.dart")],
]
UK = re.compile(
    r"\b(normalis\w*|analys(e|es|ed|ing)|licences|organis\w*|customis\w*|"
    r"initialis\w*|optimis\w*|recognis\w*|colour\w*|behaviour\w*|favourite\w*)\b",
    re.I,
)
STRING_LIT = re.compile(r"\"(?:[^\"\\\n]|\\.)*\"|'(?:[^'\\\n]|\\.)*'")
# 'licence' alone is fine as an identifier (JSON key licence_warnings) but not in shown text.
UK_SHOWN = re.compile(UK.pattern + r"|\blicence\b", re.I)


def _uk_hits():
    hits = []
    for rel in UI_FILES:
        for n, line in enumerate((ROOT / rel).read_text(encoding="utf-8").splitlines(), 1):
            code = line.split("//")[0] if not line.lstrip().startswith(("\"", "'")) else line
            for m in STRING_LIT.finditer(code):
                lit = m.group(0)
                if code[max(0, m.start() - 4):m.start()] == "Key(":
                    continue  # Flutter widget key, never rendered
                if lit.startswith("'") and len(lit) <= 3:
                    continue  # Rust char literal
                if lit.strip("\"'") in ("analyse",):
                    continue  # CLI alias accepted on input ("analyze" | "analyse"), never shown
                if UK_SHOWN.search(lit):
                    hits.append(f"{rel}:{n}: {lit}")
    for shot in json.loads((SHOTS / "manifest.json").read_text(encoding="utf-8"))["shots"]:
        if UK_SHOWN.search(shot["caption"]):
            hits.append(f"docs/screenshots/manifest.json: {shot['caption']}")
    return hits


def _blue_titlebar_rows(path):
    """Rows at the top of the image that are Windows accent blue (the OS caption bar)."""
    im = Image.open(path).convert("RGB")
    w, h = im.size
    px = im.load()
    rows = 0
    for y in range(min(h, 80)):
        blue = sum(1 for x in range(0, w, 4) if px[x, y][2] > 150 and px[x, y][2] - px[x, y][0] > 80)
        if blue / len(range(0, w, 4)) > 0.5:
            rows += 1
    return rows


def test_ui_strings_are_us_english():
    hits = _uk_hits()
    print(f"UK-spelling user-facing strings: {len(hits)}")
    for h in hits:
        print("  " + h)
    assert hits == []


def test_readme_screenshots_have_no_os_title_bar():
    pngs = sorted(SHOTS.glob("*.png"))
    assert len(pngs) >= 3
    bad = {}
    for p in pngs:
        rows = _blue_titlebar_rows(p)
        print(f"{p.name}: blue title-bar rows={rows} size={Image.open(p).size}")
        if rows:
            bad[p.name] = rows
    assert bad == {}


def test_manifest_sizes_match_pngs():
    for shot in json.loads((SHOTS / "manifest.json").read_text(encoding="utf-8"))["shots"]:
        size = Image.open(SHOTS / shot["file"]).size
        assert size == (shot["width"], shot["height"]), (shot["file"], size)
