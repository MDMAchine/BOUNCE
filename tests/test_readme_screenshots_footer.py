"""README screenshots show the v0.1.0 footer brand link (2026-12-16 recapture).

The footer centre text grew from 'BOUNCE 0.1.0 | no ads, no telemetry | mdmachine.audio' to
'BOUNCE 0.1.0 | no ads, no telemetry   Built by MDMAchine Audio - mdmachine.audio' (app/lib/home.dart
brandText). Shots captured before the link landed have a ~296 px wide centre ink run in the footer
strip; shots of the current build measure ~441 px. The 400 px floor sits between the two.

Run: uv run --with pillow --with pytest pytest tests/test_readme_screenshots_footer.py -v
"""
import json
from pathlib import Path

import pytest
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
SHOTS = ROOT / "docs" / "screenshots"
MIN_SPAN_PX = 400  # old shots: 296, footer-link shots: 441
X_FROM = 450       # right of the left-hand codecs text


def footer_ink_span(path):
    """Width in px of the centre footer text: first to last column whose ink beats the strip background."""
    im = Image.open(path).convert("L")
    w, h = im.size
    px = im.load()
    ys = range(h - 24, h - 2)
    xs = range(X_FROM, w - 20)
    samples = sorted(px[x, y] for x in range(X_FROM, w, 7) for y in ys)
    bg = samples[len(samples) // 2]
    cols = [x for x in xs if max(px[x, y] for y in ys) - bg >= 25]
    return (cols[-1] - cols[0]) if cols else 0


def _shots():
    man = json.loads((SHOTS / "manifest.json").read_text(encoding="utf-8"))
    return [s["file"] for s in man["shots"]]


@pytest.mark.parametrize("name", _shots())
def test_readme_screenshot_shows_footer_brand_link(name):
    span = footer_ink_span(SHOTS / name)
    print(f"{name}: footer ink span {span} px (min {MIN_SPAN_PX})")
    assert span >= MIN_SPAN_PX, f"{name}: footer ink span {span} px < {MIN_SPAN_PX}: no brand link, recapture"
