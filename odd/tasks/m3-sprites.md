Objective: M3 sprites. An agent-authorable sprite DSL, a bone rig with secondary motion, import from reference images and a seed character library, proven by an agent drawing a character from a text brief.
Branch: m3/sprites (from main). Delivery: single-pr, conventional commits per unit. Test runner: `cargo test --workspace`, clippy `-D warnings`, fmt, CI on 3 OS.

## Specs
- S1 PLAN §7 M3: "`zf-sprite` DSL, rig and import; character library seed (seated figure, standing figure, animals)". Exit criteria: "An agent authors a new character from a text brief that passes QA within 2 correction rounds".
- S2 PLAN §2 `zf-sprite`: "Agent-authorable sprite DSL (palette-indexed text grids plus named anchors), a bone rig with keyframes and procedural secondary motion (breathing, sway), sprite import from reference images (pixelize + palette map)."
- S3 PLAN §4: "Characters use a bone rig with secondary motion (breath, weight shift, follow-through)." / "Sub-pixel motion is expressed through palette-ramp shading, never blur."
- S4 PLAN §8 risks: "Sprite DSL with palette ramps and anchors, a curated rig library, import from reference images, a deep-tier sprite artist with a QA loop. Spike in M3 before scaling." and "also evaluate Aseprite/LibreSprite CLI scripting as a sprite authoring backend in M3."
- S5 User decisions 2026-12-06 (verbatim choices):
  - Approach: "Spike primero (Recomendado)" — a minimal DSL (grids with palette ramps + anchors) and an agent draws 1 character from a brief; the user reviews it. Rig, import and library are built only if it passes.
  - Library: "Persona sentada, Persona de pie / caminando, Gato, Pájaro".
  - Import: "Sí, en M3 (Recomendado)".
  - Aseprite/LibreSprite: "Solo si el spike falla (Recomendado)".
- S6 DSL v1 (technical design, assumption; backward compatible: every M2 scene parses and renders bit-identically):
  - `materials`: named ramps of palette colours, dark to light; a legend value may be `"<material>.<shade>"` besides a palette index or `null`.
  - Palette colours may be referenced by index or by hex that exists in the scene palette.
  - `anchors`: named points (`[x, y]` grid cells) for attachment and the rig.
  - `mirror`: author the left half and mirror it (`"x"`), for symmetric sprites.
  - `outline`: an automatic outline around opaque cells with a colour (or a material's darkest shade), selective where the material is lit.
  - Expansion produces the plain palette-index grid the renderer already consumes.
- S7 Sprite QA tool (assumption): `zapframe sprite preview` writes a contact sheet PNG (sprite scaled up on dark and light grounds, lit by a sample light) and `zapframe sprite check` lints with the `--json` envelope (orphan pixels, unused or single-shade materials, colour count, broken outline, anchors outside the grid). Agents use both in their QA loop.

## Tasks
- T1 S2 S6 S7 `zf-sprite` crate: DSL v1 types, expansion into the plain grid, validation, `sprite preview` / `sprite check`, docs, tests. Route: delegated (context backstop). Status: done.
- T2 S1 S4 S5 spike: a deep-tier agent, given only the docs and a text brief, authors one character with the QA loop (≤ 2 correction rounds); user reviews. Route: delegated (independent author by design). Status: pending.
- T3 S2 S3 rig: bones from anchors, keyframes, procedural breath / sway / weight shift / follow-through. Status: blocked on T2.
- T4 S2 S5 import from reference images (pixelize + palette map). Status: blocked on T2.
- T5 S1 S5 library seed: seated person, standing / walking person, cat, bird; one review video per character. Status: blocked on T3.
- T6 S1 close: docs, PLAN/README, CI. Status: blocked.

## Log
- L1 2026-12-06 User: "Haz merge y continua con el trabajo" (after M2 PR #4). PR #4 squash-merged as bd5aae6. M3 decisions S5 taken via questions.
- L2 2026-12-06 T1 done by a writer: crate `zf-sprite` (DSL v1 types, validation, one `expand` path used by the renderer, lint `check`), `zapframe sprite preview` (dark, light and lit panels via the real renderer) and `sprite check` (`sprite.check.*` warnings). Mirror has two modes: `x` (width 2w) and `x_centre` (2w-1). Outline grows the sprite 1 px on each side. Four baseline scenes bit-identical; all tests pass; tests written after the code (no RED).
