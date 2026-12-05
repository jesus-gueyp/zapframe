# zapframe

Turn a human message into a short vertical pixel-art video for Reels, Shorts and TikTok.
Your AI agent (Claude Code, Codex, OpenCode, Pi) orchestrates; zapframe is the engine:
rendering, simulation, audio, HyperFrames composition, export and the social package.

Status: M1 walking skeleton (flat GPU render, 60 fps export, metadata scrub, verify, text overlay).
See [docs/PLAN.md](docs/PLAN.md) and [docs/adr/](docs/adr/).

## Usage

Requires Rust 1.88+, ffmpeg/ffprobe 7.1+, Node 22 and HyperFrames (only for scenes with text overlays).

```sh
cargo run -p zapframe -- doctor                      # check the toolchain and GPU adapter
cargo run -p zapframe -- validate examples/scenes/m1-skeleton.json
cargo run -p zapframe -- render examples/scenes/m1-skeleton.json --out out --profile master
cargo run -p zapframe -- verify out/m1-skeleton-master.mp4 --profile master
```

Every command accepts `--json` and prints a `{ok, data, errors, warnings}` envelope.

License: MIT.
