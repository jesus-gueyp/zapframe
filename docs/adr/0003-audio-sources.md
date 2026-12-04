# 0003 — Audio: user voice, procedural music, earshot ambience

Date: 2026-12-04. Status: accepted.

**Decision.**
- Voice comes only from audio files the user records elsewhere and supplies (zapframe does not record), from dialogue zapframe writes with them.
  FX in `zf-audio`: pitch (PSOLA), formant, saturation and distortion, EQ, reverb.
- Music is procedural and seeded.
- Ambience and SFX come from earshot (Python, MIT), run as an optional subprocess or MCP server,
  pinned in a `uv` venv.
- Mixing hits -16…-14 LUFS with a true peak ≤ -1 dBTP.

**Not in v1.** TTS (it creates realistic synthetic audio and so triggers disclosure rules) and
third-party music.
