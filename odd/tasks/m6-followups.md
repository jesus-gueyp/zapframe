# M6 follow-up issues (#8-#18)
Objective: close the engine gaps found in the M6 exit run (GitHub issues #8-#18), then start M7.
Delivery: 3 PRs by area, each from its own worktree off main d14114c. Test runner: `cargo test --workspace`.

## Specs
- S1 User 2026-12-07: "Ataca primero todos los issues y al terminar pasemos al M7".
- S2 User 2026-12-07, delivery: "3 PRs por área (Recomendado)" — "Escena y tiempo (#8, #9, #11, #12, #13); audio (#10, #16, #17, #18); sprites y densidad (#14, #15). Cada PR cierra sus issues."
- S3 User 2026-12-07, #18: "Opcional en doctor (Recomendado)" — "`zapframe doctor --install-listen` lo instala aparte. Si está instalado, cada sonido de earshot pasa por `match` y los que no encajan salen como warning. Sin él, solo hay descriptores ligeros: onset, nivel por parte y silencios."
- S4 User 2026-12-07, #17: "Solo recetas" — "zapframe lleva recetas para los huecos (risa infantil, sorbo, papel), documenta cómo redactar las peticiones" (no upstream issue).
- S5 User 2026-12-07, #14: "Import grande + rellenos DSL (Recomendado)" — "`sprite import` hasta 960 px para fondos a pantalla completa, y rellenos pictóricos en el DSL (degradados con dither, formas sombreadas) para no depender de scripts. Se mantiene el tope de 540×960."
- S6 Issue bodies #8-#18 on GitHub are the acceptance text of each item.

## Tasks
- T1 S2 S6 scene and time: #8 layer time windows and cuts with own lights, #9 opacity and fades, #11 auto sounds follow layer windows, #12 `frame --overlays`, #13 ellipsis and punctuation glyphs. Route: delegate_task worktree (parallel unit; disjoint area). Status: done, PR #21 (2068555).
- T2 S2 S3 S4 S6 audio: #10 music sections, #16 earshot failure detection and fallback reporting, #17 recipes, #18 listening checks. Route: delegate_task worktree. Status: done, PR #20 (0ab9bc1).
- T3 S2 S5 S6 sprites: #14 large import and painterly DSL fills, #15 bone/part coherence and variant checks. Route: delegate_task worktree. Status: done, PR #22 (6ffdd93).

## Log
- L1 2026-12-07 User: "Ataca primero todos los issues y al terminar pasemos al M7". Choices in S2-S5.
- L2 2026-12-07 Parent fixes in review: delegate argv/MCP exposure kept; scene child moved overlay snapshots off a predictable /tmp path; AAC true peak overshot -1 dBTP with procedural chiptune, fixed with `aac_safe` (AAC 256k round trip, lowers the limiter ceiling until the decoded peak is <= -1.2 dBTP; tempfile dir); Windows checkouts turned role files and question JSON into CRLF (`.gitattributes` eol=lf plus CRLF-tolerant frontmatter).
- L3 2026-12-08 Windows WARP failed compiling `compose` ("FXC internal error: no storage type for block output"), release only (debug passes SKIP_OPTIMIZATION). Bisected on CI: `layer_on` inside the reflection loop indexed the BAYER4/BAYER2 const arrays; `bayer8` now builds the threshold from bits (same 64 values). North-star pins are Apple M4 only (other GPUs differ in the last bit). Auto-bed fade test checks RMS, not peak (the limiter flattens peaks).
- L4 2026-12-08 Merged #22 (6ffdd93), #20 (0ab9bc1), #21 (2068555); issues #8-#18 closed. Opened #23: a fire-only soundtrack stays at -17.4 LUFS and fails verify. Next: M7.
