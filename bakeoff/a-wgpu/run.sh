#!/usr/bin/env bash
# Candidate A: build (release) and render the lake-drop scene. Idempotent.
set -euo pipefail
cd "$(dirname "$0")"
cargo build --release --quiet
./target/release/a-wgpu ../scene/lake-drop.json ../out/a-wgpu
python3 -I check_palette.py ../scene/lake-drop.json ../out/a-wgpu/frames
echo "frames.sha256: $(cat ../out/a-wgpu/frames.sha256)"
echo "timing.json: $(cat ../out/a-wgpu/timing.json)"
