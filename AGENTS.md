# AGENTS.md

Guide for AI coding agents working in `yt-rust-mcp` — setting it up, running
it, using its tools, or changing the code. Read [`CONTRIBUTING.md`](./CONTRIBUTING.md)
and [`docs/SCOPE.md`](./docs/SCOPE.md) before editing code.

## What this repo is

`yt-rust-mcp` is a lean, **read-only** Rust MCP server for public YouTube
Data API v3 metadata plus an opt-in experimental transcript fetcher. Single
local SQLite database: cache-first responses and daily Pacific Time
(`America/Los_Angeles`) quota counters.

- **Read-only, public data, API key only** — no OAuth, uploads, comments,
  subscriptions, live chat, or video downloads.
- **Transports:** stdio (default) and Streamable HTTP
  (`--http --bind 127.0.0.1:8087`, endpoint `/mcp`, health check `/health`,
  optional `--stateless` / `YT_RUST_MCP_STATELESS`,
  `YT_RUST_MCP_ALLOWED_HOSTS`, `YT_RUST_MCP_ALLOWED_ORIGINS`).
- **MCP `2026-07-28` surface:** Tools (with `ToolAnnotations`,
  `outputSchema`, `structuredContent`, runtime `prompts/tools/*.md`),
  zero-quota local Resources (`youtube://quota/status`,
  `youtube://diagnostics`, `youtube://server/config`), SEP-2640 Skills
  (`skills/`, `YT_RUST_MCP_SKILLS`), Prompts (`channel-digest`,
  `video-brief`, `playlist-audit`, `quota-check`), and Completions.

## Code map

| Path | What it owns |
|---|---|
| `src/main.rs` | Entry point: config/env, HTTP vs stdio dispatch, client construction |
| `src/server.rs` | Tool routers + blocking runners (`run*`) and async `finish*` wrappers; records `total`/`store_lock` perf |
| `src/youtube.rs` | `prepare` (arg validation/refusal, quota-counter mapping), `Method`, live `ReqwestYoutube` |
| `src/call.rs` | Cache-first page loop for the 5 Data API tools; `cache_lookup`/`parse`/`http`/`cache_store` perf |
| `src/channel_recent.rs` | `channels.list` → `playlistItems.list` → optional `videos.list` chain; `channel_resolve`/`playlist_page`/`video_details` perf |
| `src/transcript/` | Experimental caption fetcher: `execute.rs` (cache-first flow), `model.rs`, `parse.rs`, `render.rs`, `select.rs` |
| `src/store.rs` | SQLite: `cache`, quota counters, `tool_metrics`/`error_metrics`, `perf_metrics`/`perf_histograms` |
| `src/diagnostics.rs` | `build_diagnostics_report`: `perf[]`, recommendations (quota/cache/payload/errors/performance) |
| `src/perf.rs` | **Single perf emit point** (`observe`), `slow_threshold_ms`, histogram buckets |
| `src/resources.rs` | Local resource reads (`youtube://*`) |
| `src/config.rs`, `config/default.toml` | Defaults: budgets, TTLs, `max_entries`, `sqlite_page_cache_kib` |
| `prompts/tools/*.md`, `skills/*/`, `src/mcp_prompts.rs` | Runtime tool descriptions, skills, prompts |
| `fixtures/youtube/`, `tests/` | Fixtures-only tests; `stdio_smoke.rs`, `http_smoke.rs` |

## How a call flows

1. `finish*` (async) → `tokio::task::spawn_blocking` → blocking `run*`
   (SQLite + `reqwest::blocking` must never run on an async worker).
2. `prepare*` validates/refuses args **before** touching cache, quota, or
   HTTP. Unknown, camelCase, auth-only, or paging args on non-paging tools
   are refused, never stripped.
3. `run*` locks the single `Mutex<Store>`, then `execute*` checks the
   SQLite cache first; a hit costs 0 quota. On a miss it debits the daily
   counter **before** the network call (failed attempts still cost), then
   fetches and caches the raw body.
4. `run*` records `record_tool_call` on success; `finish*` records
   `record_tool_error` on failure. Perf `total` is recorded in `run*`
   (not `finish*`) — no double counting; `spawn_blocking` queue wait is
   deliberately excluded.

## Invariants (do not break)

- Logs to **stderr only** (stdout is stdio MCP framing). Never log
  `YOUTUBE_API_KEY`, query strings, ids, URLs, or transcript bodies.
- Refuse, never strip. Keep stateful apps (favorites, topic DBs,
  summarizers) in a separate companion service.
- Cache-first, O(1) SQLite reads. Never cache error bodies.
- No new MCP tool, config key, or env var without a scope discussion in
  `docs/SCOPE.md` — thresholds and phases are constants in `src/perf.rs`.
- Perf is cumulative, never reset (same as `tool_metrics`). Percentiles in
  diagnostics are histogram-bucket approximations. Add phases only via
  `src/perf.rs::observe` — never a second emit point.
- `cargo test` is fixtures-only: zero live network calls, deterministic
  clocks/budgets. Never use fixture ids (`UC_example_1`) against live APIs.

## Available tools

Default (always registered): `youtube_channel_recent` (preferred channel
poll; `for_handle` or `channel_id`, optional `published_after` cutoff and
`include_video_details`; `non_search`, 1 per live call),
`youtube_videos_list` / `youtube_channels_list` / `youtube_playlists_list`
/ `youtube_playlist_items_list` (ID lookups; `non_search`, 1 per live
page), `youtube_search` (`search`, 1 per live page; scarce 100/day —
prefer ID lookups or `youtube_channel_recent` when the id/channel is
known), `youtube_quota_status` and `youtube_diagnostics` (0 quota, 0
network).

Opt-in (`ENABLE_MCP_TRANSCRIPT=1` or `true` only): `youtube_transcript`
(public caption track; `transcript` counter, 30-day cache; pass
`bypass_cache: true` to force a refresh).

## Setting this up for a user

1. **Create `.env` from `.env.example`** and ask the user for their
   `YOUTUBE_API_KEY` (Google Cloud → APIs & Services → enable
   **YouTube Data API v3**). Never commit `.env` or put the key directly in
   MCP client JSON when `.env` or `--env-file` can be used.
2. **Enable transcripts** if the user wants summaries/digests:
   `ENABLE_MCP_TRANSCRIPT=1`, `DEFAULT_TRANSCRIPT_LANGUAGE=en` (or theirs).
3. **Raise budgets** for heavy digests/batching in `.env` or
   `config/default.toml`: `YOUTUBE_TRANSCRIPT_BUDGET` (default `200`),
   `YOUTUBE_SEARCH_BUDGET` (default `100`),
   `YOUTUBE_NON_SEARCH_BUDGET` (default `10000`). TTLs (including
   `ttl_seconds.transcript`, default `2592000` = 30 days) also live in
   `config/default.toml`.
4. **Run:** `cargo build --release` with `cwd` = repo root (so `config/`
   and `prompts/` resolve), or HTTP:
   `cargo run --release -- --http --bind 127.0.0.1:8087` and verify
   `curl -s http://127.0.0.1:8087/health` returns `{"ok":true}`.
   Docker: `docker build -t yt-rust-mcp:local .`, `--env-file .env`,
   writable volume at `/data` (`YT_RUST_MCP_CACHE_DIR=/data`),
   `--http --bind 0.0.0.0:8087`.
5. **Wire the client** (full snippets in [`docs/SETUP.md`](./docs/SETUP.md)):
   HTTP `"url": "http://127.0.0.1:8087/mcp"`; stdio `"command": "cargo"`,
   `"args": ["run", "--release", "--quiet"]`,
   `"cwd": "/ABS/PATH/TO/yt-rust-mcp"`.

## Using the tools efficiently

- Call `youtube_quota_status` before a large batch of polls/fetches.
- Use `youtube_channel_recent` (`for_handle` + `published_after`) instead
  of `youtube_search` for "what's new".
- Reuse cached results; only pass `bypass_cache: true` when fresh data is
  explicitly needed.

## Documentation — where to look

| Question | Read |
|---|---|
| What is/isn't in scope | `docs/SCOPE.md` |
| Setup / client snippets | `docs/SETUP.md` |
| Quota counters, budgets, cache TTLs | `docs/QUOTA.md` |
| How tests must be written | `docs/TESTING.md` |
| MCP conformance matrix | `docs/MCP_CONFORMANCE.md` |
| **Latency baselines / recording perf** | **`docs/PERFORMANCE.md`** |
| Docs index | `docs/README.md` |
| Release / PR process | `CONTRIBUTING.md` |

## Recording performance

The live aggregates live in each SQLite file (`perf_metrics` /
`perf_histograms`) and are lost when the DB is replaced — the durable
record is [`docs/PERFORMANCE.md`](./docs/PERFORMANCE.md). Add an entry
there after any change that could affect latency, and after live
verification runs:

1. Run the workload against a **fresh cache volume** with
   `RUST_LOG=yt_rust_mcp=debug` (perf lines on stderr).
2. Read `youtube_diagnostics` `perf[]` (avg/max/approx-p50/p95,
   `slow_calls`); keep the sample `perf` lines from stderr.
3. Append one entry to `docs/PERFORMANCE.md`: date, commit/PR, transport,
   cache state (cold/warm), sample size, and a `tool`/`phase`/`n`/
   `avg_ms`/`p95_ms`/`max_ms` table. For `n=1`, record the single observed
   duration and label it — never present a bucket p95 as a real percentile.
   Phases, durations, counts only — no ids, queries, URLs, or keys.

## Verification before opening a PR

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

Plus, for behavior changes, a live check: rebuild the Docker image,
exercise every tool/resource, and confirm `perf` lines + a non-empty
diagnostics `perf` array (use a free host port if `8087` is taken).
Branch from `main` as `feat/issue-<N>-<slug>`, reference the issue in the
PR (`Fixes #<N>`), commit only this change's files, push, and watch CI
to completion. Do not merge.
