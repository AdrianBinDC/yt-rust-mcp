# yt-rust-mcp

[![CI](https://github.com/AdrianBinDC/yt-rust-mcp/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/AdrianBinDC/yt-rust-mcp/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](./LICENSE)
[![Rust 1.89+](https://img.shields.io/badge/rust-1.89%2B-blue.svg)](https://www.rust-lang.org)
[![MCP stdio](https://img.shields.io/badge/MCP-stdio-informational.svg)](./docs/SETUP.md)

Unofficial, not affiliated with Google or YouTube.

## 🎯 What it is

**v0.4.1.** A small Rust server that plugs into AI coding assistants (via [MCP](https://modelcontextprotocol.io/)) so they can look up public YouTube data: search, video details, channels, playlists, recent channel uploads, daily quota status, and local cache/telemetry diagnostics. Read-only. API key only.

## 💬 What you can ask

- What’s new on this channel this week?
- Summarize the metadata for this video URL.
- List everything on this playlist, in order.
- Find recent videos about X and pull titles, lengths, and view counts.

Optional experimental transcript fetch is available (off by default), with cue/cursor slicing and size metadata for large videos.

## ⚙️ How it behaves

- Speaks MCP `2026-07-28` (plus legacy `<= 2025-11-25`) over stdio or hardened Streamable HTTP (`/mcp` + `/health`, Host/Origin checks, SEP-2243 headers).
- Exposes read-only tools (with `ToolAnnotations`, `outputSchema`, `structuredContent`, and JSON Schema enums), zero-quota local resources (`youtube://quota/status`, `youtube://diagnostics`, `youtube://server/config`), SEP-2640 Skills (`skills/`), user-invocable Prompts, and static Completions.
- Cache-first SQLite store with local daily quota counters, token-efficient payloads, and layered partial user config overrides (`config/local.toml` / env).
- Tests use fixtures only — `cargo test` never hits YouTube.
- Refuses writes and anything that needs OAuth or private data.

## 🚀 Get started

Follow [`docs/SETUP.md`](./docs/SETUP.md) (clone → API key → Cursor or another MCP client).

## 📚 Docs

- [`docs/MCP_CONFORMANCE.md`](./docs/MCP_CONFORMANCE.md) — MCP `2026-07-28` conformance matrix & non-goals
- [`docs/SCOPE.md`](./docs/SCOPE.md) — what v0.4.1 includes and what it refuses
- [`docs/TESTING.md`](./docs/TESTING.md) — unit tests and fixtures-only policy
- [`docs/QUOTA.md`](./docs/QUOTA.md) — local counters for Data API and transcript
- [`docs/v1-methods.catalog.json`](./docs/v1-methods.catalog.json) — in-scope methods

## 🚫 Out of scope

No uploads, comments, private accounts, or downloading video files.
