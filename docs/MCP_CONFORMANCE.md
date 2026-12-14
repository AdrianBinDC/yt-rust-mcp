# MCP 2026-07-28 Conformance Matrix (`yt-rust-mcp`)

`yt-rust-mcp` targets the [Model Context Protocol `2026-07-28` specification](https://modelcontextprotocol.io/specification/2026-07-28) via `rmcp 3.12.1` while preserving its core posture: **lean, read-only, API-key-only, cache-first, and deterministic fixtures-only tests**.

## Supported Capabilities & Primitives

| Primitive / Extension | Status | Details |
|---|---|---|
| `server/discover` | **Supported** | Advertises `yt-rust-mcp` `Implementation` metadata, `capabilities`, `instructions`, and `ttlMs: 300000` / `cacheScope: "public"`. |
| `tools` | **Supported** | 8 core tools (+ opt-in `youtube_transcript`), `ToolAnnotations` (`readOnlyHint`, `destructiveHint`, `idempotentHint`, `openWorldHint`), `outputSchema`, `structuredContent` + backwards-compatible `content[0].text`, and runtime descriptions from `prompts/tools/*.md`. |
| `resources` | **Supported** | Strictly zero-quota local resources: `youtube://quota/status` (`ttlMs: 0`, `cacheScope: "private"`), `youtube://diagnostics` (`ttlMs: 0`, `cacheScope: "private"`), `youtube://server/config` (sanitized, secret-free, `ttlMs: 300000`, `cacheScope: "public"`), and `skill://*` entries. |
| `io.modelcontextprotocol/skills` (SEP-2640) | **Supported** | `directoryRead: true`. Serves `skills/` (`youtube-channel-monitor`, `youtube-video-research`, `youtube-quota-hygiene` + `references/quota-reference.md`) with `sha256:` manifests via `skills/list`, `skills/get`, `resources/directory/read`, and `resources/read`. |
| `prompts` | **Supported** | 4 user-invocable workflows (`channel-digest`, `video-brief`, `playlist-audit`, `quota-check` embedding live `youtube://quota/status`) via `prompts/list` (`ttlMs: 300000`, `cacheScope: "public"`) and `prompts/get`. |
| `completions` | **Supported** | Static, prefix-filtered suggestions for prompt arguments (`include_transcript`, `include_transcripts`, `lang`, `max_results`) via `completion/complete` (zero network calls). |

## SEP-2549 Cache Hints (`2026-07-28+`)

- `server/discover`, `tools/list`, `resources/list`, `skills/list`, `prompts/list`, `skill://*`, and `youtube://server/config` emit `ttlMs: 300000` and `cacheScope: "public"`.
- `youtube://quota/status` and `youtube://diagnostics` emit `ttlMs: 0` and `cacheScope: "private"`.
- Legacy peers (`<= 2025-11-25`) automatically have `ttlMs`, `cacheScope`, and `resultType` stripped by `rmcp`.

## Streamable HTTP & SEP-2243 Transport Conformance

- **Direct JSON responses:** `json_response: true` returns `application/json` on stateless `2026-07-28` `POST /mcp` calls without SSE framing or `Mcp-Session-Id`.
- **Legacy session compatibility:** `legacy_session_mode: true` by default so `<= 2025-11-25` clients continue to work; pass `--stateless` or `YT_RUST_MCP_STATELESS=1` to disable legacy sessions.
- **SEP-2243 standard headers:** Supports `MCP-Protocol-Version`, `Mcp-Method`, and `Mcp-Name`; mismatched `Mcp-Method` / `Mcp-Name` returns HTTP `400` and JSON-RPC `-32020`.
- **Host & Origin hardening:** Loopback `Host` allowlist (`localhost`, `127.0.0.1`, `::1`) by default (`YT_RUST_MCP_ALLOWED_HOSTS` overrides). Origin validation is enforced (`403` on disallowed browser `Origin`, allowed when `Origin` is absent for non-browser MCP clients or matches `YT_RUST_MCP_ALLOWED_ORIGINS`).
- **Health & shutdown:** `GET /health` returns `200 OK` with `content-type: application/json` (`{"ok":true}`); `SIGINT` / `SIGTERM` triggers graceful shutdown.

## Error Code Mapping

- Unknown resource URIs return `ErrorData::resource_not_found`, mapped by `rmcp` to `-32602` on `2026-07-28+` and `-32002` on legacy peers.
- Auth-only, unknown, camelCase, and invalid tool arguments are refused before touching cache, quota, or YouTube.

## Intentionally Omitted `2026-07-28` Features (Non-Goals)

| Feature / Extension | Decision | Rationale |
|---|---|---|
| `logging/setLevel`, `roots`, `sampling`, `ping`, legacy `resources/subscribe` | **Omit** | Deprecated in `2026-07-28` (SEP-2577); `tracing` logs safely to stderr. |
| `io.modelcontextprotocol/tasks` (SEP-2663) | **Omit** | Every tool is bounded (`<= 5` pages) and completes synchronously. |
| Multi Round-Trip Requests (MRTR, SEP-2322) / Elicitation | **Omit** | Read-only lookups fail loudly with clear `ToolError`s rather than mid-call prompts. |
| MCP Apps (`io.modelcontextprotocol/ui`) | **Omit** | Headless server by design; UIs belong in companion clients. |
| `subscriptions/listen` | **Omit** | Capabilities, tools, prompts, and skill catalogs are static per process. |
| OAuth 2.1 / RFC 9207 | **Omit** | Public data, `YOUTUBE_API_KEY` only; no user/private OAuth in scope. |
