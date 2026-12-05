"""Bake-off metrics: palette exactness, x4 nearest upscale, flicker in static regions, timing.

Run: uv run --with numpy --with pillow python bakeoff/tools/metrics.py
"""
import json
import pathlib

import numpy as np
from PIL import Image

ROOT = pathlib.Path(__file__).resolve().parent.parent
SCENE = json.loads((ROOT / "scene" / "lake-drop.json").read_text())
CANDIDATES = ["a-wgpu", "b-hyperframes"]
FRAMES = [0, 60, 61, 156, 250, 300, 359]


def hex_rgb(h):
    return tuple(int(h[i:i + 2], 16) for i in (1, 3, 5))


PALETTE = np.array([hex_rgb(h) for h in SCENE["palette"]], dtype=np.int32)


def mulberry32(a):
    a &= 0xFFFFFFFF

    def r():
        nonlocal a
        a = (a + 0x6D2B79F5) & 0xFFFFFFFF
        t = ((a ^ (a >> 15)) * (1 | a)) & 0xFFFFFFFF
        t = (t ^ (t + (((t ^ (t >> 7)) * (61 | t)) & 0xFFFFFFFF))) & 0xFFFFFFFF
        return ((t ^ (t >> 14)) & 0xFFFFFFFF) / 4294967296
    return r


def star_mask(w, h):
    r = mulberry32(SCENE["seed"])
    m = np.zeros((h, w), bool)
    for _ in range(SCENE["stars"]["count"]):
        x, y = int(r() * 270), int(r() * 230)
        r(); r()
        m[max(0, y - 1):y + 2, max(0, x - 1):x + 2] = True  # 1 px of slack around each star
    return m


def load(c, n):
    p = ROOT / "out" / c / "frames" / f"f{n}.png"
    return np.asarray(Image.open(p).convert("RGB"), dtype=np.int32) if p.exists() else None


def analyse(c):
    out = {"candidate": c}
    d = ROOT / "out" / c
    if not d.exists():
        return {**out, "error": "no output"}
    t = d / "timing.json"
    out["timing"] = json.loads(t.read_text()) if t.exists() else None
    s = d / "frames.sha256"
    out["sha256"] = s.read_text().split()[0] if s.exists() else None
    off, blocky, internal = 0, True, {}
    for n in FRAMES:
        img = load(c, n)
        if img is None:
            out.setdefault("missing", []).append(n)
            continue
        small = img[::4, ::4]
        if not np.array_equal(np.repeat(np.repeat(small, 4, 0), 4, 1), img):
            blocky = False
        flat = small.reshape(-1, 3)
        dist = ((flat[:, None, :] - PALETTE[None, :, :]) ** 2).sum(-1).min(1)
        off += int((dist > 0).sum())
        internal[n] = small
    out["off_palette_pixels"] = off
    out["x4_nearest_exact"] = blocky
    if 60 in internal and 61 in internal:
        a, b = internal[60], internal[61]
        h, w = a.shape[:2]
        region = np.zeros((h, w), bool)
        region[:SCENE["sky"]["y1"], :] = True
        region &= ~star_mask(w, h)
        changed = (np.abs(a - b).max(-1) > 0) & region
        out["static_sky_changed_px_f60_f61"] = int(changed.sum())
        out["static_sky_px"] = int(region.sum())
    out["_internal"] = internal
    return out


def main():
    res = [analyse(c) for c in CANDIDATES]
    if all("_internal" in r for r in res):
        ia, ib = res[0]["_internal"], res[1]["_internal"]
        out = {}
        for n in FRAMES:
            if n in ia and n in ib:
                out[n] = round(100 * float((np.abs(ia[n] - ib[n]).max(-1) > 0).mean()), 2)
        print("pct internal pixels differing A vs B per frame:", out)
    for r in res:
        r.pop("_internal", None)
    print(json.dumps(res, indent=1))
    (ROOT / "out" / "metrics.json").write_text(json.dumps(res, indent=1))


if __name__ == "__main__":
    main()
