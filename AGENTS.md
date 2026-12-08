# AGENTS.md

Guide for AI coding agents helping users set up, run, use, or contribute to `yt-rust-mcp`.

## What this repo is

`yt-rust-mcp` is a lean, **read-only** Rust MCP server for public YouTube Data API v3 metadata plus an opt-in experimental transcript fetcher. It uses a single local SQLite database for cache-first responses and daily Pacific Time (`America/Los_Angeles`) quota counters.

- **Read-only, public data, API key only** — no OAuth, uploads, comments, subscriptions, live chat, or video downloads.
- **Transports:** stdio (default) and Streamable HTTP (`--http --bind 127.0.0.1:8087`, endpoint `/mcp`, health check `/health`).
- **Source-of-truth docs:** [`docs/SCOPE.md`](./docs/SCOPE.md), [`docs/SETUP.md`](./docs/SETUP.md), [`docs/QUOTA.md`](./docs/QUOTA.md), and [`docs/TESTING.md`](./docs/TESTING.md).

## Available tools

Default tools (always registered):

- `youtube_channel_recent` — preferred way to poll recent uploads for a channel (`for_handle` or `channel_id`), with optional `published_after` early cutoff and optional `include_video_details` (`non_search`, 1 per live call)
- `youtube_videos_list`, `youtube_channels_list`, `youtube_playlists_list`, `youtube_playlist_items_list` — cheap ID-based lookups (`non_search`, 1 per live page)
- `youtube_search` — keyword search (`search`, 1 per live page; scarce 100/day default budget — prefer ID lookups or `youtube_channel_recent` when the channel/ID is known)
- `youtube_quota_status` — inspect today's PT quota balances (`search`, `non_search`, `transcript`) and SQLite cache occupancy (0 quota, 0 network calls)

Opt-in experimental tool (registered only when `ENABLE_MCP_TRANSCRIPT=1` or `true`):

- `youtube_transcript` — fetches YouTube's public caption track (`transcript` counter, 30-day default SQLite cache; pass `bypass_cache: true` to force a refresh)

## Setting this up for a user

1. **Create `.env` from `.env.example`** (`cp .env.example .env`) and ask the user for their `YOUTUBE_API_KEY` (Google Cloud → APIs & Services → enable **YouTube Data API v3**). Never commit `.env` or put the API key directly in MCP client JSON when `.env` or `--env-file` can be used.
2. **Enable transcripts if the user wants summaries/digests:** set `ENABLE_MCP_TRANSCRIPT=1` and `DEFAULT_TRANSCRIPT_LANGUAGE=en` (or their preferred language).
3. **Upgrade daily budgets for heavy channel digests / batching:**
   - Default `transcript_budget` is `200` live fetches/day (cached repeats cost `0` for 30 days). If a user tracks multiple high-volume channels or backfills history, set `YOUTUBE_TRANSCRIPT_BUDGET=1000` (or their desired limit) in `.env` or `config/default.toml`.
   - `YOUTUBE_SEARCH_BUDGET` (default `100`) and `YOUTUBE_NON_SEARCH_BUDGET` (default `10000`) can also be tuned via `.env` or `config/default.toml`.
   - Cache TTLs (including `ttl_seconds.transcript`, default `2592000` = 30 days) live in `config/default.toml`.
4. **Run locally (stdio) or shared (Streamable HTTP / Docker):**
   - Local release binary: `cargo build --release` (run with `cwd` = repo root so `config/` and `prompts/` resolve).
   - Shared HTTP server: `cargo run --release -- --http --bind 127.0.0.1:8087` and verify `curl -s http://127.0.0.1:8087/health` returns `{"ok":true}`.
   - Docker: `docker build -t yt-rust-mcp:local .` and run with `--env-file .env`, a writable host cache volume mounted at `/data` (`YT_RUST_MCP_CACHE_DIR=/data`), and `--http --bind 0.0.0.0:8087`.
5. **Wire the MCP client** (see [`docs/SETUP.md`](./docs/SETUP.md) for full snippets):
   - Streamable HTTP: `"url": "http://127.0.0.1:8087/mcp"`
   - Stdio: `"command": "cargo"`, `"args": ["run", "--release", "--quiet"]`, `"cwd": "/ABS/PATH/TO/yt-rust-mcp"`

## Using the tools efficiently

- Call `youtube_quota_status` before starting a large batch of channel polls or transcript fetches.
- Use `youtube_channel_recent` (with `for_handle` + `published_after`) instead of `youtube_search` to check what is new on a channel.
- Reuse cached results; only pass `bypass_cache: true` when fresh data is explicitly needed.

## Contributing rules (read before editing code)

- **Respect [`docs/SCOPE.md`](./docs/SCOPE.md):** keep the server lean, read-only, and API-key-only. Refuse OAuth/content-owner arguments instead of stripping them. Put stateful apps (favorites CRUD, topic databases, summarizers) in a separate companion service that calls `yt-rust-mcp`.
- **Keep prompts and config outside code:** TOML in `config/`, tool/server prompts in `prompts/`, secrets in env. Every tool description must state when to use, when not to use, and its quota counter.
- **Fixtures-only tests ([`docs/TESTING.md`](./docs/TESTING.md)):** never call live YouTube/Google endpoints in `cargo test`. Use synthetic fixtures in `fixtures/youtube/`, fake transports, and deterministic fixed clocks/budgets.
- **Run all CI checks before opening a PR:**
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test --all-targets`
  - Validate JSON files (`python3 -m json.tool`), TOML (`taplo fmt --check && taplo lint`), and Markdown (`.markdownlint-cli2.yaml`).
