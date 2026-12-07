# zapframe

Turn a human message into a short vertical pixel-art video for Reels, Shorts and TikTok.
Your AI agent (Claude Code, Codex, OpenCode, Pi) orchestrates; zapframe is the engine:
rendering, simulation, audio, HyperFrames composition, export and the social package.

Status: M3 sprites (agent-authorable sprite DSL, bone rig with keyframes, variants and secondary
motion, import from reference images and videos), with a character library seed in
`examples/scenes/test/`: `cat-lick`, `macaws`, `seated` and `walking`. Built on the M2 render core
(lights, shadows, palette dither, water, fire, smoke, cloth, rain on glass, perfect loops) and its
north-star clips in `examples/scenes/north-star/` (`lake-drop`, `campfire-knight`, `rain-window`).
See [docs/PLAN.md](docs/PLAN.md) and [docs/adr/](docs/adr/).

## Usage

Requires Rust 1.88+, ffmpeg/ffprobe 7.1+, Node 22 and HyperFrames (only for scenes with text overlays).

```sh
cargo run -p zapframe -- doctor                      # check the toolchain and GPU adapter
cargo run -p zapframe -- validate examples/scenes/m1-skeleton.json
cargo run -p zapframe -- render examples/scenes/m1-skeleton.json --out out --profile master
cargo run -p zapframe -- verify out/m1-skeleton-master.mp4 --profile master
cargo run -p zapframe -- frame examples/scenes/m1-skeleton.json --at 2 --out frame.png   # one pixel-layer frame as PNG, no draft render needed
cargo run -p zapframe -- render examples/scenes/test/cat-rig.json --out out   # rigged cat: bones, sway, follow-through, ear twitch, breath
cargo run -p zapframe -- sprite preview examples/scenes/test/sprite-dsl.json --sprite robot --out robot.png   # contact sheet: silhouette, dark, light, lit, breath frames
cargo run -p zapframe -- sprite check examples/scenes/test/sprite-dsl.json   # lint sprites (orphans, materials, colours; parts and details in DSL v1.1)
cargo run -p zapframe -- sprite import ref.png --scene examples/scenes/m1-skeleton.json --height 40 --materials --out ref.sprite.json --preview ref.cmp.png   # reference image -> DSL sprite (pixelize, palette map, outline, ramps)
cargo run -p zapframe -- sprite reference clip.mov --scene examples/scenes/m1-skeleton.json --out ref/   # reference video -> key poses as sprites, timing.json (holds, moves, ease), contact sheet, motion graph
cargo run -p zapframe -- render examples/scenes/test/walking.json --out out   # library character: walk cycle over a scrolling street, stop, drink
```

Every command accepts `--json` and prints a `{ok, data, errors, warnings}` envelope.

`render` writes `<name>-<profile>.report.json` next to the video. Besides the file checks it holds
the render QA: `qa.flicker` (share of static cells whose palette colour changes, threshold 0.015)
and, for a looping scene, `qa.loop_seam` (the wrap change over the larger of the median frame step and the steps next to the wrap, threshold 2.0),
plus `timings.internal_fps` (render throughput without the encoder). A QA value over its threshold
fails `render` and, through that report, `verify`.

License: MIT.
