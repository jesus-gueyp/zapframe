# 0004 — Assisted publishing, no automation, no credentials

Date: 2026-12-04. Status: accepted.

**Context.** The networks' terms forbid automating them:
- TikTok ToS §5 forbids "automated scripts to … otherwise interact with the Services".
- YouTube forbids "any automated means".
- Meta §3.2 forbids automated access without permission, and allows programmatic access only
  through its APIs.

The official APIs have their own limits: TikTok posts stay private until an app audit,
Instagram needs a professional account, and Facebook publishes only to Pages.

**Decision.**
- zapframe opens each chosen network's upload page in the T3 side-panel browser, or the default
  browser outside T3.
- It shows the file path and the per-network texts ready to paste.
- The user signs in and clicks.
- No credentials are requested or stored, and no site is driven programmatically.
- The browser profile is temporary and deleted after the session.

**Revisit** if official API publishing becomes worthwhile, for example once the TikTok audit
passes. That would be a separate opt-in OAuth module.
