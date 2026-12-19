# yt-rust-mcp docs (start here)

Product overview lives in the root [`README.md`](../README.md). This folder is the operator and agent contract.

**Mode:** **read-only**. **Auth:** API key via `YOUTUBE_API_KEY` only. No OAuth in v0.4.0.

**Transcripts:** optional **experimental** tool — undocumented caption path; see [`SCOPE.md`](./SCOPE.md) and [`QUOTA.md`](./QUOTA.md).

## Read in this order

1. [`SETUP.md`](./SETUP.md) — clone → `.env` → Cursor / other MCP clients
2. [`SCOPE.md`](./SCOPE.md) — hard product rails (what v0.4.0 includes and what it refuses)
3. [`TESTING.md`](./TESTING.md) — unit tests + fixtures only; never live endpoints
4. [`QUOTA.md`](./QUOTA.md) — local counters for Data API and transcript
5. [`MCP_CONFORMANCE.md`](./MCP_CONFORMANCE.md) — MCP `2026-07-28` conformance matrix, cache hints, HTTP hardening, and explicit non-goals
6. [`PERFORMANCE.md`](./PERFORMANCE.md) — latency ledger: measured baselines and how to capture future runs
7. [`v1-methods.catalog.json`](./v1-methods.catalog.json) — v1 tools are methods with `"v1_status": "in_scope"` (deferred methods stay in the file as reference)
8. [`youtube-v3-discovery.v1-readonly.json`](./youtube-v3-discovery.v1-readonly.json) — trimmed Discovery doc for those methods + schemas
