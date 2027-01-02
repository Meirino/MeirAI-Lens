"""Generate the detailed v0.7.4 Phase 1 performance infographic (synthetic-free data)."""

from __future__ import annotations

from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "docs" / "assets" / "performance-v0.7.4.png"

W, H = 1800, 1580
BG = "#101112"
CARD = "#18191b"
CARD2 = "#1f2125"
BORDER = "#2a2c30"
TEXT = "#ecedef"
MUTED = "#8b9098"
FAINT = "#5f646d"
LAV = "#b4befe"
MAUVE = "#cba6f7"
PEACH = "#fab387"
TEAL = "#94e2d5"
GREEN = "#58c98a"
RED = "#ff8a8a"


def font(name: str, size: int) -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    paths = {
        "ui": "C:/Windows/Fonts/segoeui.ttf",
        "bold": "C:/Windows/Fonts/segoeuib.ttf",
        "mono": "C:/Windows/Fonts/consola.ttf",
    }
    try:
        return ImageFont.truetype(paths[name], size)
    except OSError:
        return ImageFont.load_default()


F_TITLE = font("bold", 44)
F_SUB = font("ui", 20)
F_H2 = font("bold", 24)
F_H3 = font("bold", 17)
F_BODY = font("ui", 16)
F_SMALL = font("ui", 14)
F_TINY = font("ui", 12)
F_MONO = font("mono", 13)
F_BIG = font("bold", 34)

img = Image.new("RGB", (W, H), BG)
d = ImageDraw.Draw(img)


def card(x, y, w, h, fill=CARD):
    d.rounded_rectangle((x, y, x + w, y + h), radius=16, fill=fill, outline=BORDER, width=2)


def pill(x, y, text, color, bg="#272a30"):
    f = F_SMALL
    box = d.textbbox((0, 0), text, font=f)
    tw, th = box[2] - box[0], box[3] - box[1]
    d.rounded_rectangle((x, y, x + tw + 22, y + th + 14), radius=14, fill=bg, outline=color, width=1)
    d.text((x + 11, y + 5), text, font=f, fill=color)
    return x + tw + 30


def bar(x, y, w, h, frac, color, track="#272a30"):
    d.rounded_rectangle((x, y, x + w, y + h), radius=h // 2, fill=track)
    fill_w = max(h, int(w * frac))
    d.rounded_rectangle((x, y, x + fill_w, y + h), radius=h // 2, fill=color)


# Header
d.text((44, 36), "MeirAI Lens — Phase 1 Performance", font=F_TITLE, fill=TEXT)
d.text((46, 92), "Milestone 6 Phase 1: M6-01 HDD scan profile · M6-02 cached status + reader pool · M6-04 idle watcher · M6-06 prune/mtime throttling",
       font=F_SUB, fill=MUTED)
px = 46
px = pill(px, 126, "v0.6.7 baseline → v0.7.4", LAV)
px = pill(px, 126, "real libraries only", GREEN)
px = pill(px, 126, "no synthetic benchmark data", TEAL)

# Card 1: Cold HDD scan
card(40, 176, 870, 420)
d.text((66, 198), "Cold HDD metadata scan", font=F_H2, fill=TEXT)
d.text((66, 232), "J:\\Imagenes\\AI Slop · real spinning HDD · lower is better", font=F_SMALL, fill=MUTED)
d.line((66, 264, 884, 264), fill=BORDER, width=1)

scan_rows = [
    ("v0.6.7 · 2 workers", 642.96, "22,491 files · 28.59 ms/file", RED),
    ("v0.7.4 · HDD auto (1 worker)", 411.38, "23,999 files · 17.14 ms/file", GREEN),
    ("Phase 0 reference · 1 reader", 319.71, "22,491 files · single-reader baseline", FAINT),
]
max_scan = 700.0
for i, (label, secs, note, color) in enumerate(scan_rows):
    yy = 286 + i * 86
    d.text((66, yy), label, font=F_H3, fill=TEXT)
    d.text((66, yy + 23), note, font=F_TINY, fill=MUTED)
    bx, bw = 420, 330
    bar(bx, yy + 8, bw, 25, secs / max_scan, color)
    d.text((bx + bw + 12, yy + 8), f"{secs:.2f} s", font=F_MONO if False else F_BODY, fill=TEXT)

pill(66, 542, "-36% wall time with +6.7% more files", GREEN)
pill(416, 542, "-40% ms/file (28.59 → 17.14)", GREEN)
d.text((66, 578), "Auto-detection: C: SSD → 2 workers · J: HDD → 1 worker (StorageDeviceSeekPenaltyProperty)", font=F_TINY, fill=MUTED)

# Card 2: Idle engine work
card(930, 176, 830, 420)
d.text((956, 198), "Idle engine work (10 s idle sample)", font=F_H2, fill=TEXT)
d.text((956, 232), "v0.6.7 700 ms polling vs v0.7.4 cached status + pooled readers", font=F_SMALL, fill=MUTED)
d.line((956, 264, 1734, 264), fill=BORDER, width=1)

idle_rows = [
    ("Status DB recomputes / new connections", 14, 0, 14, "10 s", "14 → 0"),
    ("Status snapshots computed", 14, 1, 14, "10 s", "14 → 1 (cached)"),
    ("Watcher wakeups per second", 10, 0.5, 10, "/s", "10 → 0.5"),
]
for i, (label, old, new, scale, unit, delta) in enumerate(idle_rows):
    yy = 286 + i * 88
    d.text((956, yy), label, font=F_H3, fill=TEXT)
    d.text((956, yy + 23), f"old {old:g}{unit} · new {new:g}{unit}", font=F_TINY, fill=MUTED)
    bx, bw = 1320, 250
    bar(bx, yy + 3, bw, 16, old / scale, RED)
    bar(bx, yy + 25, bw, 16, max(new / scale, 0.004), GREEN if new > 0 else "#272a30")
    d.text((bx + bw + 10, yy + 4), delta, font=F_MONO, fill=GREEN if new < old else TEXT)

pill(956, 550, "read pool opened=3 (constant) · idle checkouts only watcher sync", TEAL)
d.text((956, 582), "Adaptive poll: 700 ms while scanning · 1500 ms idle; cached snapshot invalidated by catalog version.", font=F_TINY, fill=MUTED)

# Card 3: Search
card(40, 620, 870, 420)
d.text((66, 642), "Search latency — unchanged algorithm, run-to-run noise", font=F_H2, fill=TEXT)
d.text((66, 676), "p50 ms · lower is better · 4 search-bench runs on migrated real catalogs", font=F_SMALL, fill=MUTED)
d.line((66, 708, 884, 708), fill=BORDER, width=1)

search_groups = [
    ("FAST SSD (1,341 images)", 1.6, [
        ("browse", 0.22, 0.22, ""),
        ("broad text", 1.25, 1.26, ""),
        ("common model", 1.30, 1.32, ""),
        ("rare model", 0.65, 0.65, ""),
    ]),
    ("COLD HDD (22,491 images)", 8.6, [
        ("browse", 1.04, 1.02, ""),
        ("broad text", 7.50, 7.50, ""),
        ("common model", 3.45, 3.78, ""),
        ("rare model", 0.88, 1.00, ""),
    ]),
]
for gi, (gtitle, gmax, rows) in enumerate(search_groups):
    gy = 724 + gi * 148
    d.text((66, gy), gtitle, font=F_H3, fill=LAV if gi == 0 else PEACH)
    d.text((330, gy), "v0.6.7", font=F_TINY, fill=RED)
    d.text((410, gy), "v0.7.4", font=F_TINY, fill=GREEN)
    for ri, (name, old, new, _) in enumerate(rows):
        yy = gy + 26 + ri * 25
        d.text((66, yy), name, font=F_SMALL, fill=TEXT)
        bx, bw = 330, 390
        bar(bx, yy + 1, bw, 9, old / gmax, RED)
        bar(bx, yy + 12, bw, 9, new / gmax, GREEN)
        d.text((bx + bw + 10, yy), f"{old:.2f} → {new:.2f} ms", font=F_MONO, fill=MUTED)

d.text((66, 1000), "Search path untouched in Phase 1: deltas are within measured noise; M6-03 single-pass/cache remains pending.", font=F_TINY, fill=FAINT)

# Card 4: Verification / thresholds
card(930, 620, 830, 420)
d.text((956, 642), "Profiles, verification & thresholds", font=F_H2, fill=TEXT)
d.line((956, 682, 1734, 682), fill=BORDER, width=1)

tiles = [
    ("78", "workspace tests passed", LAV),
    ("46", "UI smoke checks passed", GREEN),
    ("15", "folder/spoiler smoke checks", TEAL),
    ("2 / 1", "SSD workers / HDD workers auto", PEACH),
]
for i, (big, label, color) in enumerate(tiles):
    tx = 956 + (i % 2) * 372
    ty = 704 + (i // 2) * 112
    d.rounded_rectangle((tx, ty, tx + 350, ty + 94), radius=10, fill=CARD2, outline=BORDER, width=1)
    d.text((tx + 16, ty + 12), big, font=F_BIG, fill=color)
    d.text((tx + 16, ty + 58), label, font=F_SMALL, fill=MUTED)

d.text((956, 946), "Prune pass: 18.18 ms (v0.6.7 16.47 ms, no change); folder tree 0.32 / 2.91 ms unchanged.", font=F_SMALL, fill=TEXT)
d.text((956, 974), "M6-06: full prune skipped when unchanged & last prune < 300 s; cache mtime touch throttled < 60 s.", font=F_SMALL, fill=TEXT)
d.text((956, 1002), "New tests: HDD/SSD resolver · reader pool reuse · cache maintenance · watcher timeout · mtime throttle.", font=F_TINY, fill=MUTED)

# Bottom summary card
card(40, 1070, 1720, 360)
d.text((66, 1094), "What changed in Phase 1 vs what is still pending", font=F_H2, fill=TEXT)
d.line((66, 1134, 1734, 1134), fill=BORDER, width=1)
cols = [
    ("M6-01 · HDD scan profile", GREEN, [
        "Typed scanProfile auto/ssd/hdd + Settings UI",
        "Windows seek-penalty probe per root",
        "Auto: HDD=1 reader, SSD/unknown=2; env override wins",
        "Cold HDD: 642.96 s → 411.38 s (more files scanned)",
    ]),
    ("M6-02 · status cache + reader pool", GREEN, [
        "4-connection query-only pool in AppState",
        "Catalog version invalidates cached snapshot",
        "Adaptive polling 700 ms scanning / 1500 ms idle",
        "10 s idle: new connections 0, recomputes 0",
    ]),
    ("M6-04 / M6-06 · idle & cache", GREEN, [
        "Watcher blocks until sync/debounce (10 → 0.5 wakes/s)",
        "Reader pool reused for root sync/any-online",
        "Unchanged scan skips full prune inside 300 s window",
        "Recent cache hit (<60 s) skips write-mtime open",
    ]),
    ("Pending · M6-03 / M6-05 / M6-07", FAINT, [
        "Single-pass search count/page + result cache",
        "Incremental masonry layout for large loaded sets",
        "Optional JPEG scaled-decode experiment",
        "M6-08 final benchmark/release is this release: v0.7.4",
    ]),
]
for i, (title, color, lines) in enumerate(cols):
    cx = 66 + i * 420
    d.text((cx, 1156), title, font=F_H3, fill=color)
    for li, line in enumerate(lines):
        d.text((cx, 1194 + li * 28), f"• {line}", font=F_SMALL, fill=TEXT if li == 0 else MUTED)

d.text((66, 1378), "Environment: Windows x64 · Rust release build · WebView2 · fast SSD C:\\Users\\JJMei\\ComfyUI\\output · cold HDD J:\\Imagenes\\AI Slop", font=F_TINY, fill=FAINT)
d.text((66, 1400), "Sources: benchmarks/history.csv · bench-out/m6-phase1 · CHANGELOG.md · docs/assets/performance-v0.7.4.png (generated by scripts/make_performance_graphic.py)", font=F_TINY, fill=FAINT)

# Footer
d.line((40, 1460, 1760, 1460), fill=BORDER, width=1)
d.text((44, 1482), "MeirAI Lens v0.7.4 · Milestone 6 Phase 1", font=F_H3, fill=TEXT)
d.text((44, 1512), "Numbers are real-library local measurements; search deltas are within observed run-to-run variation.", font=F_SMALL, fill=MUTED)
d.text((W - 330, 1502), "2027-01-02", font=F_MONO, fill=FAINT)

OUT.parent.mkdir(parents=True, exist_ok=True)
img.save(OUT)
print("wrote", OUT, img.size)
