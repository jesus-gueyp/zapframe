# 0001 — The host agent orchestrates; zapframe is the engine

Date: 2026-12-04. Status: accepted.

**Context.** The tool must stay agnostic to the AI provider, and it needs grilling, subagents by
effort tier, and validation loops. Every runtime (Claude Code, Codex, OpenCode, Pi) already has a
model, a question UI and subagents.

**Decision.** zapframe ships no LLM client. It exposes a CLI and an MCP server with JSON Schemas,
and installs skills and subagents into each runtime (the `agent-config` pattern). The skill drives
the phases; tiers (fast/balanced/deep) map to each runtime's models in `tiers.toml`.

**Consequences.**
- No API keys and no provider lock-in.
- Quality depends on the host model.
- Runtimes without subagents use the `zapframe delegate` fallback.
- A standalone mode (zapframe calling LLM APIs itself) is out of scope.
