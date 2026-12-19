# Performance ledger

Durable record of measured latency, so regressions survive restarts and
machine changes. The live aggregates are per-SQLite-file and ephemeral
(`perf_metrics` / `perf_histograms` in `src/store.rs`, surfaced as `perf[]`
by `youtube_diagnostics` / `youtube://diagnostics`); this file is the
cross-DB record. Do not record queries, ids, URLs, keys, or bodies here —
phases, durations, and counts only.

How to capture: run the workload against a fresh cache volume with
`RUST_LOG=yt_rust_mcp=debug`, then read `youtube_diagnostics` (`perf[]`:
avg/max/approx-p50/p95, bucket-approximated, plus `slow_calls`).
Slow-phase `warn!` thresholds are constants in `src/perf.rs`
(`slow_threshold_ms`).

Entry format — one section per measurement run:

- Date, commit/PR, transport, cache state (cold/warm), sample size.
- Table: `tool`, `phase`, `n`, `avg_ms`, `p95_ms`, `max_ms` (from `perf[]`).
  For `n = 1`, record the observed single duration and label it `n=1`;
  do not present a bucket p95 as a real percentile.

## 2026-12-19 — baseline (PR #99, commit `f54f29c`)

Docker image `yt-rust-mcp:local`, HTTP transport, fresh cache volume
(cold), one call per tool live against YouTube. `n=1` throughout — single
observed durations from `perf` log lines, not percentiles.

| Tool | Phase | Observed duration_ms |
|---|---|---|
| `youtube_quota_status` | `total` | 0 |
| `youtube_search` | `http` | 401 |
| `youtube_search` | `total` | 475 |
| `youtube_videos_list` | `http` | 67 |
| `youtube_videos_list` | `total` | 127 |
| `youtube_channels_list` | `http` | 95 |
| `youtube_channels_list` | `total` | 157 |
| `youtube_playlists_list` | `http` | 195 |
| `youtube_playlists_list` | `total` | 258 |
| `youtube_playlist_items_list` | `http` | 106 |
| `youtube_playlist_items_list` | `total` | 177 |
| `youtube_channel_recent` | `channel_resolve` | 29 (cache hit) |
| `youtube_channel_recent` | `playlist_page` | 136 |
| `youtube_channel_recent` | `video_details` | 114 |
| `youtube_channel_recent` | `total` | 321 |
| `youtube_transcript` | `transcript_player` | 174 |
| `youtube_transcript` | `transcript_timedtext` | 117 |
| `youtube_transcript` | `total` | 421 |
| `youtube_diagnostics` | `total` | 0 |

Notes: local phases (`cache_lookup`, `cache_store`, `parse`) were 0–11ms;
`store_lock` was 0ms on every call. The two `>50ms` local-threshold `warn!`
lines in this run were `youtube_channel_recent` `playlist_page` (136ms)
and `video_details` (114ms) — upstream time attributed to the sub-call,
not lock contention. Diagnostics `perf[]` was non-empty for all tools.
