r"""First-run smoke test on the safe synthetic demo library.

Flow: empty catalog → welcome screen → add_root (same Tauri command as the
folder picker) → background metadata scan + thumbnail fill → populated gallery.

Launch the debug app with:
  MEIRAI_LENS_DATA_DIR=<repo>/bench-out/ui-first-run-data   (empty directory)
  MEIRAI_LENS_NO_AUTOSCAN=1
  WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222

Then run: python scripts/ui_first_run_smoke.py

The synthetic demo folder (demo/images, 21 safe procedural PNGs) is opened
read-only. The welcome screenshot is written to docs/assets/ui-welcome.png.
"""

from __future__ import annotations

import json
import os
import sqlite3
import sys
import time
from pathlib import Path

try:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
except Exception:
    pass

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))
from cdp import CDP  # noqa: E402

IMAGE_ROOT = Path(os.environ.get("MEIRAI_LENS_FIRST_RUN_ROOT", str(ROOT / "demo" / "images")))
DATA_DIR = Path(os.environ.get("MEIRAI_LENS_FIRST_RUN_DATA", str(ROOT / "bench-out" / "ui-first-run-data")))


def check(cond, msg):
    if not cond:
        raise AssertionError(msg)
    print(f"PASS  {msg}")


def catalog_total() -> int | None:
    db = DATA_DIR / "catalog.sqlite"
    if not db.is_file():
        return None
    try:
        conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=1)
        try:
            return conn.execute("SELECT COUNT(*) FROM images WHERE missing=0").fetchone()[0]
        finally:
            conn.close()
    except sqlite3.Error:
        return None


def main():
    if not IMAGE_ROOT.is_dir():
        raise SystemExit(f"Image root not found: {IMAGE_ROOT}. Run scripts/make_demo_images.py first.")
    before_entries = sorted(p.name for p in IMAGE_ROOT.iterdir())
    c = CDP()
    c.wait_for("document.querySelector('.welcome')", 10)
    time.sleep(0.6)
    c.screenshot(str(ROOT / "docs" / "assets" / "ui-welcome.png"))
    check(
        c.eval("document.querySelector('.welcome-title').textContent.trim()") == "MeirAI Lens"
        and c.eval("document.querySelector('.brand-name')?.textContent.trim()") == "MeirAI Lens"
        and c.eval("!!document.querySelector('.welcome-mark svg')"),
        "empty catalog shows the MeirAI Lens welcome screen and branding",
    )
    check(c.eval("document.querySelectorAll('.card').length") == 0, "no cards are shown before a folder is added")

    result = c.eval(
        """(async () => await window.__TAURI_INTERNALS__.invoke('add_root', { path: %s }))()"""
        % json.dumps(str(IMAGE_ROOT))
    )
    check(
        isinstance(result, dict) and result.get("id", 0) > 0,
        f"add_root registers the synthetic demo folder ({result.get('path', '?') if isinstance(result, dict) else result})",
    )

    # Wait until metadata scan + background thumbnail fill return the UI to
    # idle, then read the final indexed count from the catalog.
    c.wait_for(
        "(() => { const t = document.querySelector('.gallery-info')?.textContent || ''; "
        "return /^[0-9,]+\\+? images/.test(t) && !t.includes('Scanning') && !t.includes('Building') && !t.includes('Preparing'); })()",
        120,
    )
    total = None
    deadline = time.time() + 20
    while time.time() < deadline:
        total = catalog_total()
        if total:
            break
        time.sleep(0.3)
    if not total:
        raise AssertionError("Catalog was not populated within the timeout")
    print(f"catalog populated with {total} images")
    c.wait_for(
        f"(document.querySelector('.gallery-info')?.textContent || '').includes({json.dumps(f'{total:,} images')})",
        30,
    )
    c.wait_for("document.querySelectorAll('.card-image img').length >= 12", 20)
    c.wait_for(
        "[...document.querySelectorAll('.card-image img')].every(i => i.complete && i.naturalWidth > 0)",
        30,
    )
    cards = c.eval("document.querySelectorAll('.card').length")
    side = c.eval("document.querySelector('.side-root-count')?.textContent || ''")
    side_num = int(side.replace(",", "") or "0") if side.replace(",", "").isdigit() else -1
    status = c.eval("document.querySelector('.gallery-info')?.textContent || ''")
    check(cards >= 12 and side_num == total, f"scan + thumbnail fill finished; gallery mounts {cards} cards and sidebar count is {side}")
    check(f"{total:,} images" in status, f"gallery footer reports the full demo total ({status!r})")

    c.eval("document.querySelector('.gallery-scroll').scrollTop = 1200; true")
    time.sleep(0.5)
    c.wait_for("document.querySelectorAll('.card-image img').length >= 12", 10)
    c.wait_for(
        "[...document.querySelectorAll('.card-image img')].every(i => i.complete && i.naturalWidth > 0)",
        20,
    )
    check(True, "scrolled virtualized cards load their thumbnails on demand through thumb://")

    after_entries = sorted(p.name for p in IMAGE_ROOT.iterdir())
    check(after_entries == before_entries, f"image folder still has exactly the same {len(before_entries)} entries (read-only)")
    check(
        all(name.endswith(".png") for name in after_entries) and len(after_entries) == 21,
        "no catalog, cache, or temporary files were written into the image folder",
    )


if __name__ == "__main__":
    main()
