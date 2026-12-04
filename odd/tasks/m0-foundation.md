Objective: M0 foundation. Cargo workspace, the `--json` envelope contract, `zapframe doctor`, scene schema v0, the project store and a CI matrix on macOS, Linux and Windows.
Branch: m0/foundation (based on bakeoff/render). Delivery: single-pr. Test runner: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`.

## Specs
- S1 PLAN §7 M0: "Workspace, CI matrix (macOS/Linux/Windows), `doctor`, scene schema v0, project store, `--json` contract". Exit criteria: "CI green on 3 OS; `zapframe doctor --json` reports every dependency".
- S2 Envelope contract (PLAN §6): "Every command is idempotent and returns `{ok, data, errors[{code, path, hint}]}`, so agents self-correct from `hint`."
  - Implemented in `crates/zf-core`: `Issue{code,path,message,hint}`, `Envelope{ok,data,errors,warnings}`, `Outcome<T> = Result<Reported<T>, Vec<Issue>>`.
  - Exit codes: 0 ok, 1 errors reported, 2 usage error.
- S3 Scene schema v0 (`crates/zf-scene`). Covers everything `bakeoff/scene/lake-drop.json` expresses, as a general format.
  - Top level:
    - `version` (must be 0) and `name` (kebab-case, 1–64 chars).
    - `canvas{internal_w, internal_h, scale, fps, duration_s}` and `seed` (u32).
    - `palette` (array of `#rrggbb`, 2–64 entries).
    - `layers` (array of tagged objects `{"type": ..., "id": ...}`, drawn back to front).
    - `lights` (optional array of tagged objects) and `sprites` (optional array).
  - Layer types: `sky_gradient`, `stars`, `disc` (moon, with optional halo), `silhouette` (treeline), `water` (sim, reflection, drops, splash), `rect` (with `lit` bool), `sprite_instance` (sprite id, anchor, optional `breath`).
  - Light types: `ambient`, `directional`, `point` (radius, intensity, flicker list, `casts_shadows`).
  - Sprite: `{id, legend: {char: palette_index | null}, grid: [string], occludes_light}`.
  - Colour fields accept a palette index (integer) or a hex string.
  - Validation errors, each with code, a JSON-pointer path (e.g. `/layers/2/color`) and an actionable hint:
    - Unknown field, using `deny_unknown_fields`; the hint lists the allowed fields.
    - Parse or type errors, with the path from `serde_path_to_error`.
    - `canvas.internal_w*scale` must equal 1080 and `internal_h*scale` must equal 1920. Hint: valid combinations 270×480×4, 360×640×3, 540×960×2.
    - `fps` ∈ {30, 60}.
    - `duration_s` within [5, 90] (D6).
    - Palette has 2–64 entries and each one is valid hex. A duplicate entry is a warning.
    - A hex colour that is not in the palette is an error; the hint names the nearest palette entry in OKLab. A palette index out of range is an error.
    - Duplicate layer or sprite ids. A `sprite_instance` whose sprite id is unknown.
    - Sprite grid rows of unequal width (path to the row). A grid char missing from the legend. A legend index out of range.
    - Geometry outside the internal canvas is a warning.
  - `schema()` returns the schemars JSON Schema.
  - `load_and_validate(path)` returns `SceneSummary{name, duration_s, fps, frames, internal:[w,h], scale, palette_len, layers}`.
  - Fixture `examples/scenes/lake-drop.json`: lake-drop converted to v0. It must validate, and there is one negative test per rule above.
- S4 Project store (`crates/zf-project`).
  - `init(dir, name)` creates `dir` if missing and writes `.zapframe/project.json`. Fields:
    - `{format_version: 1, name, created_unix, phase: "intake", phase_history: [], assets: [], answers: [], feedback: []}`.
    - Phases enum: intake, analysis, grilling, drafting, building, validating, review, export, package, publish, done.
  - The name defaults to the directory name. It must be non-empty, ≤ 64 chars, with no control characters.
  - Idempotent: an existing valid project is returned with `created: false` and is never overwritten. An existing unreadable or invalid file gives error `project.corrupt`, and the file is left untouched.
  - Writes are atomic: write a temp file, then rename.
  - `load(dir)` returns the project.
  - `ProjectInfo{name, root, project_file, phase, created}`, where `root` is an absolute path.
  - `schema()` returns the JSON Schema.
- S5 Doctor (`crates/zf-doctor`).
  - Each check reports `{id, required, status: ok|warn|outdated|missing|error, found_version, required_version, path, hint}`.
  - Checks:
    - `node` ≥ 22, required.
    - `hyperframes`, pinned to 0.9.104, required. Lookup order: `$ZAPFRAME_HYPERFRAMES`, then `<data_dir>/node/node_modules/.bin/hyperframes`, then PATH. A version other than the pinned one is `warn`.
    - `ffmpeg` ≥ 7 with the libx264 encoder, required. `ffprobe` ≥ 7, required.
    - `python3` ≥ 3.10, `uv` and `earshot`, all optional (`<data_dir>/earshot/.venv`, then PATH).
    - `gpu`, required: a wgpu hardware adapter is `ok`; a software or CPU adapter is `warn`, the fallback; no adapter is `missing`.
  - `data_dir`: `$ZAPFRAME_HOME`, or the platform data dir + `zapframe`.
  - PATH lookup honours PATHEXT on Windows (`.cmd`/`.exe`).
  - Every probe has a 5 s timeout.
  - `ok()` is true when no required check is missing, outdated or error. An optional failure only adds a warning.
  - Probes go through an injectable runner, so version parsing and status logic are unit-tested without real tools.
  - `human()` prints an aligned table.
- S6 CI: `.github/workflows/ci.yml`.
  - Matrix: ubuntu-latest, macos-latest, windows-latest.
  - Steps: fmt check, clippy `-D warnings`, `cargo test --workspace`.
  - Runs `zapframe doctor --json` and asserts that the output is a valid envelope with one entry per check id. Doctor's exit code may be 1 on runners without the tools.

## Tasks
- T1 S2 workspace skeleton, zf-core envelope, CLI wiring (`doctor`, `schema`, `validate`, `init`) and crate stubs: inline, done.
- T2 S6 CI workflow: inline, done.
- T3 S3 zf-scene: done, delegated (writer trigger: parallel unit with T4 and T5, disjoint surface `crates/zf-scene`, `examples/scenes`).
- T4 S4 zf-project: done, delegated (parallel, `crates/zf-project`).
- T5 S5 zf-doctor: done, delegated (parallel, `crates/zf-doctor`).
- T6 S1 seam check, commit and push: inline, done (CI run 47438102800 green on 3 OS).

## Log
- L1 2026-12-04 User: "arranca" (start M0 after choosing the wgpu engine).
- L2 2026-12-04 T1 done: workspace (edition 2024, resolver 3), zf-core envelope with a test, `crates/zapframe/src/main.rs` wired to stub APIs. Builds and tests pass. The stub signatures are the contract the writers keep:
  - `zf_scene::{schema, load_and_validate, SceneSummary}`
  - `zf_project::{schema, init, ProjectInfo}`
  - `zf_doctor::{run, DoctorReport::{ok, errors, warnings, human}}`
- L3 2026-12-04 T2-T5 done. Writers: zf-scene (34 tests; the lantern light colour in the fixture became #ffd27a because #ffbe6e is off-palette), zf-project (9 tests), zf-doctor (15 tests, wgpu 31 adapter probe). Parent added crates/zapframe/tests/cli.rs (5 contract tests: envelope keys, exit codes 0/1/2, all schemas, all doctor check ids) and .github/workflows/ci.yml. Seam check: fmt, clippy -D warnings, 64 tests pass. Doctor on this Mac: everything ok except hyperframes missing from the managed prefix (required, exit 1) and earshot (optional).
- L4 2026-12-04 Review (balanced) found 1 major and 4 minor issues: the doctor pipe-read timeout, the CI exact-id assertion and python name, the init no-overwrite race, the scene BOM and io path, and a usage error with no JSON envelope. All 5 were fixed by one balanced writer. The parent fixed 2 follow-ups: a temp-name collision between threads in zf-project (a counter was added) and a Windows path-separator assertion in a doctor test (failed CI run 47437535553). 68 tests pass locally.
- L5 2026-12-04 M0 exit criteria met: CI run 47438102800 succeeded on ubuntu, macos and windows; `zapframe doctor --json` reports all 8 checks.
