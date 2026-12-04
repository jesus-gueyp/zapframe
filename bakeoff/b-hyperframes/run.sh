#!/usr/bin/env bash
# Candidate B (HyperFrames): render lake-drop to ../out/b-hyperframes/. Idempotent.
set -euo pipefail
cd "$(dirname "$0")"
HF=./node_modules/.bin/hyperframes
OUT=../out/b-hyperframes
SEQ=.render/seq
[ -x "$HF" ] || npm ci --no-audit --no-fund
rm -rf .render "$OUT"
mkdir -p .render "$OUT/frames"
node tools/embed-scene.mjs

# 1. PNG sequence via the hyperframes CLI (60 fps, 6 s = 360 frames; files are 1-based: frame_000001 = frame 0)
node tools/measure.mjs "$HF" render . -f 60 --format png-sequence -o "$SEQ" --quiet > .render/m_render.json
test "$(ls $SEQ | wc -l | tr -d ' ')" = 360

# 2. sha256 over all frames as raw RGB24
ffmpeg -loglevel error -framerate 60 -i "$SEQ/frame_%06d.png" -f rawvideo -pix_fmt rgb24 - | shasum -a 256 | cut -d' ' -f1 > "$OUT/frames.sha256"

# 3. the 7 required frames, lossless RGB
for n in 0 60 61 156 250 300 359; do
  ffmpeg -loglevel error -y -i "$SEQ/frame_$(printf %06d $((n + 1))).png" -frames:v 1 -pix_fmt rgb24 "$OUT/frames/f$n.png"
done

# 4. encode (explicit BT.709 conversion + tags so players show the exact palette colours)
node tools/measure.mjs ffmpeg -loglevel error -y -framerate 60 -i "$SEQ/frame_%06d.png" \
  -vf "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p" -colorspace bt709 -color_primaries bt709 -color_trc bt709 -color_range tv \
  -c:v libx264 -profile:v high -pix_fmt yuv420p -crf 14 -preset slow -movflags +faststart -r 60 -an "$OUT/clip.mp4" > .render/m_encode.json

# 5. timing.json
node -e '
const fs = require("fs");
const r = JSON.parse(fs.readFileSync(".render/m_render.json")), e = JSON.parse(fs.readFileSync(".render/m_encode.json"));
const f = (x) => Math.round(x * 100) / 100;
fs.writeFileSync(process.argv[1], JSON.stringify({ render_s: f(r.elapsed_s), encode_s: f(e.elapsed_s), total_s: f(r.elapsed_s + e.elapsed_s), max_rss_mb: f(Math.max(r.max_rss_mb, e.max_rss_mb)) }) + "\n");
' "$OUT/timing.json"
echo "frames.sha256 $(cat "$OUT/frames.sha256")"
cat "$OUT/timing.json"
