"""Independent check: every pixel of the sample PNGs is an exact palette colour.
Usage: check_palette.py <scene.json> <frames dir>. Stdlib only (zlib + json)."""
import json, struct, sys, zlib, os

def read_png(path):
    data = open(path, "rb").read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG"
    pos, idat, ihdr = 8, b"", None
    while pos < len(data):
        n, typ = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + n]
        pos += 12 + n
        if typ == b"IHDR":
            ihdr = struct.unpack(">IIBBBBB", body)
        elif typ == b"IDAT":
            idat += body
    w, h, depth, ctype, _, _, interlace = ihdr
    assert (depth, ctype, interlace) == (8, 2, 0), "expected 8-bit RGB non-interlaced"
    raw = zlib.decompress(idat)
    stride = w * 3
    out = bytearray()
    prev = bytearray(stride)
    for y in range(h):
        ft = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        if ft == 1:
            for i in range(3, stride): line[i] = (line[i] + line[i - 3]) & 255
        elif ft == 2:
            for i in range(stride): line[i] = (line[i] + prev[i]) & 255
        elif ft == 3:
            for i in range(stride):
                a = line[i - 3] if i >= 3 else 0
                line[i] = (line[i] + ((a + prev[i]) >> 1)) & 255
        elif ft == 4:
            for i in range(stride):
                a = line[i - 3] if i >= 3 else 0
                c = prev[i - 3] if i >= 3 else 0
                p = a + prev[i] - c
                pa, pb, pc = abs(p - a), abs(p - prev[i]), abs(p - c)
                pr = a if pa <= pb and pa <= pc else (prev[i] if pb <= pc else c)
                line[i] = (line[i] + pr) & 255
        out += line
        prev = line
    return w, h, bytes(out)

scene = json.load(open(sys.argv[1]))
pal = {tuple(int(c[i:i + 2], 16) for i in (1, 3, 5)) for c in scene["palette"]}
bad_total = 0
files = [f"f{n}.png" for n in (0, 60, 61, 156, 250, 300, 359)]
for name in files:
    w, h, px = read_png(os.path.join(sys.argv[2], name))
    assert (w, h) == (1080, 1920), (name, w, h)
    colours = set(zip(px[0::3], px[1::3], px[2::3]))
    bad = len(colours - pal)
    if bad:  # count pixels only when needed
        bad = sum(1 for c in zip(px[0::3], px[1::3], px[2::3]) if c not in pal)
    bad_total += bad
    print(f"{name}: {w}x{h}, {len(colours)} distinct colours, off-palette pixels: {bad}")
print(f"off-palette pixels (7 PNGs): {bad_total}")
sys.exit(1 if bad_total else 0)
