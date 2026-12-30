"""Generate the safe, synthetic demo library used for committed screenshots
and repository UI smoke tests.

No real collection images are committed or uploaded. All 21 pictures here are
procedural, non-sensitive illustrations with realistic Automatic1111 or
ComfyUI metadata embedded in PNG text chunks. Real-data benchmarks are
separate (`meirai-lens-bench`) and never use this demo library.

Usage: python scripts/make_demo_images.py
"""

from __future__ import annotations

import json
import math
import random
import struct
import zlib
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent / "demo" / "images"


def lerp(a, b, t):
    return tuple(int(a[i] + (b[i] - a[i]) * t) for i in range(3))


def gradient(size, top, bottom):
    w, h = size
    img = Image.new("RGB", size)
    px = img.load()
    for y in range(h):
        t = y / max(1, h - 1)
        c = lerp(top, bottom, t) if t < 0.5 else lerp(lerp(top, bottom, 0.5), bottom, (t - 0.5) * 2)
        if t < 0.5:
            c = lerp(top, lerp(top, bottom, 0.5), t * 2)
        for x in range(w):
            px[x, y] = c
    return img


def add_grain(img, rng, strength=7):
    w, h = img.size
    px = img.load()
    for y in range(0, h, 2):
        for x in range(0, w, 2):
            n = rng.randint(-strength, strength)
            r, g, b = px[x, y]
            c = (max(0, min(255, r + n)), max(0, min(255, g + n)), max(0, min(255, b + n)))
            for dy in range(2):
                for dx in range(2):
                    if x + dx < w and y + dy < h:
                        px[x + dx, y + dy] = c
    return img


PALETTES = {
    "alpine_dawn": {"sky_top": (22, 34, 66), "sky_bottom": (240, 164, 128), "sun": (255, 224, 170), "sun_x": 0.64, "ridge_far": (86, 92, 132), "ridge_near": (40, 50, 82), "snow": (255, 228, 214), "water_top": (54, 74, 112), "water_bottom": (16, 26, 48), "reflect": (255, 206, 164), "foreground": (12, 18, 30)},
    "moonlit": {"sky_top": (8, 14, 36), "sky_bottom": (44, 68, 112), "sun": (230, 236, 240), "sun_x": 0.74, "ridge_far": (34, 48, 82), "ridge_near": (18, 28, 50), "snow": (150, 180, 214), "water_top": (26, 42, 70), "water_bottom": (8, 14, 28), "reflect": (200, 220, 250), "foreground": (6, 10, 18)},
    "emerald": {"sky_top": (24, 70, 82), "sky_bottom": (168, 206, 178), "sun": (255, 246, 197), "sun_x": 0.35, "ridge_far": (72, 124, 112), "ridge_near": (32, 78, 76), "snow": (214, 238, 214), "water_top": (74, 134, 128), "water_bottom": (16, 52, 60), "reflect": (240, 246, 214), "foreground": (10, 32, 32)},
    "ember": {"sky_top": (40, 22, 44), "sky_bottom": (250, 142, 86), "sun": (255, 214, 150), "sun_x": 0.55, "ridge_far": (118, 72, 92), "ridge_near": (58, 34, 54), "snow": (255, 200, 170), "water_top": (110, 62, 70), "water_bottom": (32, 16, 30), "reflect": (255, 180, 120), "foreground": (20, 10, 18)},
}
DESERT = {"sky_top": (48, 38, 96), "sky_bottom": (250, 176, 122), "sun": (255, 235, 190), "dunes": [((196, 116, 96), 0.62, 0.035), ((158, 86, 82), 0.70, 0.045), ((108, 58, 70), 0.79, 0.055), ((62, 34, 54), 0.88, 0.05)]}
BOTANICAL = {"bg": (14, 38, 34), "blobs": [(46, 116, 92), (212, 184, 94), (26, 84, 74), (180, 102, 86)], "stem": (130, 168, 122, 255), "leaves": [(70, 152, 112), (44, 112, 92), (152, 186, 108), (222, 194, 112)]}
ABSTRACT = {"bg_top": (22, 24, 44), "bg_bottom": (68, 42, 84), "shapes": [(138, 180, 248), (255, 92, 138), (244, 190, 110), (120, 214, 180), (190, 160, 255)]}
WARM_ABSTRACT = {"bg_top": (44, 24, 32), "bg_bottom": (108, 58, 42), "shapes": [(255, 180, 120), (255, 108, 136), (244, 222, 170), (138, 180, 248), (206, 160, 255)]}


def scene_lake(size, pal, seed, sun=True, stars=False, moon=False):
    rng = random.Random(seed)
    w, h = size
    img = gradient(size, pal["sky_top"], pal["sky_bottom"])
    d = ImageDraw.Draw(img, "RGBA")
    if stars:
        for _ in range(160):
            x, y = rng.randrange(w), rng.randrange(int(h * 0.55))
            r = rng.choice([1, 1, 1, 2])
            d.ellipse((x, y, x + r, y + r), fill=(255, 255, 255, rng.randint(120, 240)))
    horizon = int(h * 0.58)
    if sun:
        cx, cy, r = int(w * pal.get("sun_x", 0.62)), int(h * 0.34), int(min(w, h) * 0.105)
        glow = Image.new("RGBA", size, (0, 0, 0, 0))
        gd = ImageDraw.Draw(glow)
        gd.ellipse((cx - r * 3, cy - r * 3, cx + r * 3, cy + r * 3), fill=(*pal["sun"], 48))
        gd.ellipse((cx - r * 1.8, cy - r * 1.8, cx + r * 1.8, cy + r * 1.8), fill=(*pal["sun"], 90))
        glow = glow.filter(ImageFilter.GaussianBlur(r * 0.6))
        img = Image.alpha_composite(img.convert("RGBA"), glow).convert("RGB")
        d = ImageDraw.Draw(img, "RGBA")
        d.ellipse((cx - r, cy - r, cx + r, cy + r), fill=pal["sun"])
    if moon:
        cx, cy, r = int(w * 0.74), int(h * 0.26), int(min(w, h) * 0.085)
        d.ellipse((cx - r, cy - r, cx + r, cy + r), fill=(236, 238, 225))
    for layer, (col, amp, step) in enumerate(
        [(pal["ridge_far"], 0.14, 14), (pal["ridge_near"], 0.09, 9)]
    ):
        pts = [(0, horizon + layer * h * 0.03)]
        x = 0
        yb = horizon + layer * h * 0.03
        while x <= w:
            yb += rng.uniform(-h * 0.05, h * 0.035)
            yb = max(horizon - h * amp, min(horizon + h * (0.08 if layer else 0.01), yb))
            pts.append((x, yb))
            x += w / step
        pts += [(w, h), (0, h)]
        d.polygon(pts, fill=col)
    water_top = horizon + int(h * 0.08)
    water = gradient((w, h - water_top), pal["water_top"], pal["water_bottom"])
    img.paste(water, (0, water_top))
    d = ImageDraw.Draw(img, "RGBA")
    for i in range(34):
        y = water_top + int((h - water_top) * (i / 34) ** 1.25) + rng.randint(0, 3)
        half = int(w * rng.uniform(0.05, 0.24) * (0.4 + i / 34))
        cx = int(w * (pal.get("sun_x", 0.62) + rng.uniform(-0.06, 0.06)))
        d.line([(cx - half, y), (cx + half, y)], fill=(*pal["reflect"], max(25, 150 - i * 4)), width=max(1, int(h * 0.004)))
    fg = [(0, h)]
    for i in range(9):
        fg.append((w * i / 8, h - h * rng.uniform(0.07, 0.17)))
    fg.append((w, h))
    d.polygon(fg, fill=pal["foreground"])
    return add_grain(img, rng)


def scene_desert(size, pal, seed):
    rng = random.Random(seed)
    w, h = size
    img = gradient(size, pal["sky_top"], pal["sky_bottom"])
    d = ImageDraw.Draw(img, "RGBA")
    cx, cy, r = int(w * 0.5), int(h * 0.36), int(min(w, h) * 0.13)
    d.ellipse((cx - r, cy - r, cx + r, cy + r), fill=pal["sun"])
    for layer, (col, base, amp) in enumerate(pal["dunes"]):
        pts = [(0, h)]
        x = 0
        while x <= w:
            y = h * base + math.sin(x / w * math.pi * (1.1 + layer * 0.35) + layer * 1.7) * h * amp + math.sin(x / w * 9 + layer) * h * 0.012
            pts.append((x, y))
            x += w / 40
        pts += [(w, h)]
        d.polygon(pts, fill=col)
    return add_grain(img, rng)


def scene_botanical(size, pal, seed):
    rng = random.Random(seed)
    w, h = size
    img = Image.new("RGB", size, pal["bg"])
    d = ImageDraw.Draw(img, "RGBA")
    for _ in range(22):
        r = rng.randint(int(min(w, h) * 0.06), int(min(w, h) * 0.28))
        x, y = rng.randint(-r // 2, w + r // 2), rng.randint(-r // 2, h + r // 2)
        col = rng.choice(pal["blobs"])
        d.ellipse((x - r, y - r, x + r, y + r), fill=(*col, rng.randint(35, 90)))
    img = img.filter(ImageFilter.GaussianBlur(min(w, h) * 0.012))
    d = ImageDraw.Draw(img, "RGBA")
    for _ in range(7):
        x0 = rng.uniform(w * 0.12, w * 0.88)
        y0 = h * 0.98
        top = (x0 + rng.uniform(-w * 0.18, w * 0.18), h * rng.uniform(0.18, 0.5))
        ctrl = ((x0 + top[0]) / 2 + rng.uniform(-w * 0.07, w * 0.07), (y0 + top[1]) / 2)
        pts = [((1 - t) ** 2 * x0 + 2 * (1 - t) * t * ctrl[0] + t ** 2 * top[0], (1 - t) ** 2 * y0 + 2 * (1 - t) * t * ctrl[1] + t ** 2 * top[1]) for t in [i / 30 for i in range(31)]]
        d.line(pts, fill=pal["stem"], width=max(3, int(w * 0.008)))
        for j in range(3, 29, 4):
            px, py = pts[j]
            side = -1 if (j // 4) % 2 else 1
            length = min(w, h) * rng.uniform(0.07, 0.13)
            ang = math.radians(rng.uniform(35, 65)) * side
            dx, dy = math.cos(ang) * length, math.sin(ang) * length * 0.75 - length * 0.15
            up, down = [], []
            for s in range(11):
                t = s / 10
                lx, ly = px + dx * t, py + dy * t
                wdt = math.sin(math.pi * t) * length * 0.32
                up.append((lx - wdt * 0.45, ly - wdt))
                down.append((lx + wdt * 0.45, ly + wdt))
            d.polygon(up + down[::-1], fill=(*rng.choice(pal["leaves"]), rng.randint(190, 245)))
    return add_grain(img, rng)


def scene_abstract(size, pal, seed):
    rng = random.Random(seed)
    w, h = size
    img = gradient(size, pal["bg_top"], pal["bg_bottom"])
    d = ImageDraw.Draw(img, "RGBA")
    for i in range(14):
        r = rng.randint(int(min(w, h) * 0.08), int(min(w, h) * 0.33))
        x, y = rng.randint(0, w), rng.randint(0, h)
        col = pal["shapes"][i % len(pal["shapes"])]
        if i % 3 == 0:
            d.ellipse((x - r, y - r, x + r, y + r), outline=(*col, 220), width=max(3, int(w * 0.008)))
        elif i % 3 == 1:
            d.rectangle((x - r, y - r * 0.7, x + r, y + r * 0.7), fill=(*col, 55), outline=(*col, 200), width=3)
        else:
            d.polygon([(x, y - r), (x + r, y + r * 0.8), (x - r, y + r * 0.8)], fill=(*col, 70), outline=(*col, 220))
    return add_grain(img, rng)


def png_chunk(tag: bytes, data: bytes) -> bytes:
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)


def save_png_with_text(img: Image.Image, path: Path, texts: dict[str, str]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    img.save(tmp, format="PNG", optimize=True)
    raw = tmp.read_bytes()
    tmp.unlink()
    extra = b"".join(png_chunk(b"tEXt", k.encode("latin-1") + b"\0" + v.encode("utf-8")) for k, v in texts.items())
    idx = raw.rfind(b"\x00\x00\x00\x00IEND")
    path.write_bytes(raw[:idx] + extra + raw[idx:])


def a1111(prompt, neg, steps, sampler, cfg, seed, w, h, model, extra=""):
    line = f"Steps: {steps}, Sampler: {sampler}, CFG scale: {cfg}, Seed: {seed}, Size: {w}x{h}, Model hash: 44E876939E, Model: {model}, Clip skip: 2"
    if extra:
        line += ", " + extra
    return f"{prompt}\nNegative prompt: {neg}\n{line}"


def comfy(prompt, neg, steps, sampler, scheduler, cfg, seed, model, w, h):
    graph = {
        "1": {"class_type": "CLIPTextEncode", "inputs": {"text": prompt, "clip": ["4", 1]}},
        "2": {"class_type": "CLIPTextEncode", "inputs": {"text": neg, "clip": ["4", 1]}},
        "3": {"class_type": "KSampler", "inputs": {"seed": seed, "steps": steps, "cfg": cfg, "sampler_name": sampler, "scheduler": scheduler, "denoise": 1, "model": ["4", 0], "positive": ["1", 0], "negative": ["2", 0], "latent_image": ["5", 0]}},
        "4": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": model}},
        "5": {"class_type": "EmptyLatentImage", "inputs": {"width": w, "height": h, "batch_size": 1}},
        "6": {"class_type": "VAEDecode", "inputs": {"samples": ["3", 0], "vae": ["4", 2]}},
        "7": {"class_type": "SaveImage", "inputs": {"filename_prefix": "demo", "images": ["6", 0]}},
    }
    return json.dumps(graph, separators=(",", ":"))


NEG = "blurry, lowres, watermark, text, people"
A1111_SPECS = [
    ("alpine_dawn", "serene mountain lake at sunrise, soft mist, layered peaks, cinematic lighting, masterpiece, best quality", 1024, 1536, 32, "DPM++ 2M", 6.5),
    ("alpine_dawn", "golden hour over a quiet alpine lake, pine silhouettes, reflections, highly detailed landscape, masterpiece", 1536, 1024, 28, "Euler a", 5.5),
    ("moonlit", "moonlit mountain lake, starry sky, cold blue tones, peaceful night landscape, masterpiece", 1024, 1536, 30, "DPM++ 2M SDE", 5.0),
    ("moonlit", "night valley with mirrored lake and stars, atmospheric landscape, masterpiece, best quality", 1344, 768, 24, "Euler", 7.0),
    ("emerald", "misty green valley lake at dawn, pine forest, soft fog, painterly landscape, masterpiece", 1024, 1536, 36, "DPM++ 2M", 6.0),
    ("emerald", "emerald mountain lake surrounded by pine trees, fresh morning air, detailed matte painting, masterpiece", 1536, 1024, 20, "Euler a", 4.5),
    ("ember", "sunset over a volcanic lake, warm orange sky, dramatic clouds, cinematic landscape, masterpiece", 1024, 1024, 40, "DPM++ 2M SDE", 6.5),
    ("ember", "crimson dusk on a desert lake, dramatic light, painterly landscape, wide shot, masterpiece", 1344, 768, 30, "Euler a", 5.5),
]
COMFY_SPECS = [
    ("emerald", "un faro solitario en la costa al atardecer, olas suaves, cielo naranja, niña con globo en acción junto al mar", 1024, 1536, "euler_ancestral", "karras", 6.0),
    ("moonlit", "red fox in snow under a full moon, quiet winter forest, soft blue light", 1536, 1024, "dpmpp_2m", "karras", 7.0),
    ("alpine_dawn", "remote cabin beside a calm lake at dawn, warm window light, mountains, storybook illustration", 1024, 1024, "euler", "simple", 5.5),
    ("emerald", "old stone bridge over a forest stream, moss, sunbeams, fantasy landscape", 768, 1344, "euler_ancestral", "normal", 6.5),
    ("ember", "desert dunes at dusk, long shadows, lone traveler silhouette, minimal wide composition", 1344, 768, "dpmpp_2m_sde", "karras", 5.0),
    ("alpine_dawn", "pastel desert canyon under a clear sky, geometric rock layers, warm light, illustration", 1024, 1536, "euler", "simple", 5.5),
    ("moonlit", "a quiet harbor town at night, lantern reflections on the water, cozy atmosphere", 1024, 1024, "dpmpp_2m", "karras", 6.0),
    ("emerald", "a lone lighthouse at sunset on the coast, gentle waves, orange sky", 1024, 1536, "euler_ancestral", "karras", 6.0),
]


def make_scene(palette, w, h, seed, kind=None):
    if kind == "desert" or palette == "desert":
        return scene_desert((w, h), DESERT, seed)
    pal = PALETTES[palette]
    return scene_lake((w, h), pal, seed, sun=palette != "moonlit", stars=palette == "moonlit", moon=palette == "moonlit")


def main() -> None:
    ROOT.mkdir(parents=True, exist_ok=True)
    for old in ROOT.glob("*.png"):
        old.unlink()
    n = 0
    for i, (palette, prompt, w, h, steps, sampler, cfg) in enumerate(A1111_SPECS):
        img = make_scene(palette, w, h, 100 + i)
        params = a1111(prompt, NEG, steps, sampler, cfg, 700000000000000000 + i * 7919 + 11, w, h, "toonimaSeries_toonimaFizz" if i % 2 else "juggernautXL_v9", "Denoising strength: 0.45" if i % 2 else "Version: v1.8.0")
        n += 1
        save_png_with_text(img, ROOT / f"{n:02d}_{palette}.png", {"parameters": params})
    for i, (palette, prompt, w, h, sampler, scheduler, cfg) in enumerate(COMFY_SPECS):
        kind = None
        if "desert" in prompt:
            kind = "desert"
        img = make_scene(palette, w, h, 200 + i, kind=kind)
        graph = comfy(prompt, NEG, 25 + i % 5, sampler, scheduler, cfg, 123456789 + i * 101, "waiIllustrious_v16.safetensors" if i % 2 else "flux1-dev.safetensors", w, h)
        n += 1
        save_png_with_text(img, ROOT / f"{n:02d}_comfy_{palette}.png", {"prompt": graph})
    # Botanical trio
    botanical = scene_botanical((1024, 1280), BOTANICAL, 501)
    n += 1
    save_png_with_text(botanical, ROOT / f"{n:02d}_botanical.png", {"parameters": a1111("botanical study, monstera and fern leaves, deep green, gold accents, decorative art print, masterpiece", NEG, 26, "Euler a", 6.0, 501234567890, 1024, 1280, "illustriousXL_v01", "Denoising strength: 0.35")})
    warm = {**BOTANICAL, "bg": (36, 28, 22), "blobs": [(152, 102, 60), (72, 122, 96), (220, 176, 104), (64, 88, 104)]}
    botanical_warm = scene_botanical((1280, 1024), warm, 502)
    n += 1
    save_png_with_text(botanical_warm, ROOT / f"{n:02d}_botanical_warm.png", {"parameters": a1111("warm botanical print, olive branches, terracotta background, folk art style, flat illustration, masterpiece", NEG, 28, "DPM++ 2M", 5.5, 502345678901, 1280, 1024, "juggernautXL_v9", "Denoising strength: 0.4")})
    plum = {**BOTANICAL, "bg": (38, 20, 40), "blobs": [(108, 64, 128), (48, 128, 124), (216, 150, 120), (86, 100, 168)], "leaves": [(116, 168, 142), (84, 132, 150), (206, 150, 176), (230, 198, 138)]}
    bot_plum = scene_botanical((1024, 1024), plum, 503)
    n += 1
    graph = comfy("decorative botanical poster, eucalyptus leaves, muted plum and teal, flat vector illustration, square composition", NEG, 24, "euler", "normal", 6.0, 333333331, "sdxl-base-1.0.safetensors", 1024, 1024)
    save_png_with_text(bot_plum, ROOT / f"{n:02d}_comfy_botanical_plum.png", {"prompt": graph})
    # Abstract pair
    abstract = scene_abstract((1024, 1024), ABSTRACT, 601)
    n += 1
    save_png_with_text(abstract, ROOT / f"{n:02d}_abstract.png", {"parameters": a1111("abstract geometric composition, circles and triangles, midnight blue and rose, risograph print, balanced layout, masterpiece", NEG, 30, "DPM++ 2M SDE", 7.0, 603456789012, 1024, 1024, "dreamshaperXL_lightningDPMSDE", "Denoising strength: 0.5")})
    warm_abs = scene_abstract((1344, 768), WARM_ABSTRACT, 602)
    n += 1
    graph = comfy("abstract geometric poster, warm sunset palette, overlapping translucent shapes, bauhaus inspired, wide format", NEG, 28, "dpmpp_2m", "karras", 6.5, 444444443, "flux1-dev.safetensors", 1344, 768)
    save_png_with_text(warm_abs, ROOT / f"{n:02d}_comfy_abstract_warm.png", {"prompt": graph})
    print(f"wrote {n} safe synthetic demo images to {ROOT}")


if __name__ == "__main__":
    main()
