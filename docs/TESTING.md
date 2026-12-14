# Testing policy (v1)

## Rules

1. **Unit-test the logic.** Parsers, tool handlers, quota ledger, request builders, response mappers, error paths — each gets tests.
2. **Fixtures only.** Tests load JSON (and similar) from `fixtures/`. They must not open sockets to YouTube or Google.
3. **No live endpoint in CI or `cargo test`.** If a test needs HTTP, inject a fake transport / `wiremock`-style local mock fed by fixtures — still no real `googleapis.com`.
4. **Quota tests are local.** Assert counters and refusal behavior; do not query Cloud Monitoring in unit tests.
5. **Deterministic.** Fixed clocks / budgets where time or daily reset matters.

## Fixture layout

```
fixtures/youtube/
  channels.list.ok.json
  channels.list.empty.json
  channels.list.no-uploads.json
  playlistItems.list.ok.json
  playlistItems.list.page2.json
  playlistItems.list.empty.json
  search.list.ok.json
  search.list.page2.json
  videos.list.ok.json
  videos.list.recent.json
  error.quotaExceeded.json
  error.forbidden.json
  transcript.timed.json
  transcript.timed.text
  transcript.timed.srt
  transcript.timed.vtt
  transcript.player.ok.json
  transcript.player.no-tracks.json
  transcript.player.token.json
  transcript.empty.json
```

Transcript tests render the saved timed list and never call YouTube.

Names mirror the API method and the outcome. Bodies are synthetic.

`search.list.ok.json`, `search.list.page2.json`, and `videos.list.ok.json` feed the call-path tests. `channels.list.*.json`, `playlistItems.list.*.json`, and `videos.list.recent.json` feed the `youtube_channel_recent` tests. `error.quotaExceeded.json` and `error.forbidden.json` feed the Google error mapper and upstream error tests.

## What the suite covers

| Area | Covered now |
|---|---|
| Request build | default `part`, page size 25, auth-only and unknown arguments, `videos.list` paging refusal |
| Call path | a second identical search is a cache hit and does not debit again; two pages merge `items` and debit twice |
| Channel recent | `for_handle` and `channel_id` resolution, optional batched `videos.list` enrichment, early `published_after` cutoff without fetching page 2, SQLite cache hit + `bypass_cache`, mid-chain quota exhaustion, empty uploads, unknown channel, missing uploads playlist, and Google error mapping |
| Quota ledger | debit stops at the budget, resets on a new day, `search` does not change `non_search`, and `youtube_quota_status` reports fresh/partial/exhausted/rolled-over counters and cache occupancy with zero HTTP calls or debit |
| Errors | `quotaExceeded` JSON maps to status and reason; the message does not contain an API key |
| Tools | refusal still happens after the MCP JSON path; `outputSchema` and documented `inputSchema` properties on all tools; `structuredContent` + text output; runtime `prompts/tools/*.md` validation |
| Process | default log filter is `warn`; stdio and HTTP smoke cover `2026-07-28` `server/discover`, SEP-2549 cache hints, SEP-2243 headers (`-32020` mismatch), Origin/Host validation, Skills, Resources, Prompts, Completions, and legacy `<= 2025-11-25` compatibility without calling YouTube |

Manual smoke against a real key is **allowed for a human**, outside the test suite (a `cargo run` check). It is **not** a unit test.
