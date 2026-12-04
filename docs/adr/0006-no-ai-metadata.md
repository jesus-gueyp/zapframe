# 0006 — Output files carry no AI-related metadata

Date: 2026-12-04. Status: accepted.

**Decision.**
- Exports strip container metadata (`-map_metadata -1`, bitexact flags).
- The `filter_units=remove_types=6` bitstream filter strips the SEI.
- No C2PA, XMP or IPTC is written.
- `zapframe verify` scans the boxes and the streams against a denylist and fails on any hit.
- Descriptions are written by the user's agent from the user's message. The social pack states
  each network's labelling rule (realistic synthetic media) and leaves disclosure to the user.
