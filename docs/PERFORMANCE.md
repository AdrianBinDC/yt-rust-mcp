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

## 2026-12-19 — shake-down baseline: cold, warm, concurrent (issue #100, `perf-harness`)

Docker image `yt-rust-mcp:local` built from commit `b47acaf` plus the
`scripts/perf_shakedown.py` harness (same PR), HTTP transport on a free
host port (8087 was occupied by the deployed instance), fresh cache
volume per mode, `ENABLE_MCP_TRANSCRIPT=1`, `RUST_LOG=yt_rust_mcp=debug`.
Sample size `n=20` per workload (concurrent: `n=20` rounds × 8 workers =
160 calls per tool). `p95_ms` values below are approx (histogram-bucket
upper bounds). `diagnostics_perf` counts include the unmeasured
discovery/warmup calls made before sampling, so phase `n` can exceed 20
(e.g. cold `cache_store` counts pages within one call).

### Cold (`bypass_cache: true` on every sampled call)

| Tool | Phase | n | avg_ms | p95_ms | max_ms |
|---|---|---|---|---|---|
| `youtube_channel_recent` | `channel_resolve` | 21 | 96 | 250 | 136 |
| `youtube_channel_recent` | `playlist_page` | 21 | 146 | 250 | 262 |
| `youtube_channel_recent` | `store_lock` | 21 | 0 | 1 | 0 |
| `youtube_channel_recent` | `total` | 21 | 384 | 500 | 538 |
| `youtube_channel_recent` | `video_details` | 21 | 99 | 250 | 140 |
| `youtube_channels_list` | `cache_lookup` | 1 | 0 | 1 | 0 |
| `youtube_channels_list` | `cache_store` | 41 | 3 | 25 | 11 |
| `youtube_channels_list` | `http` | 41 | 62 | 100 | 96 |
| `youtube_channels_list` | `store_lock` | 20 | 0 | 1 | 0 |
| `youtube_channels_list` | `total` | 20 | 107 | 250 | 137 |
| `youtube_playlist_items_list` | `cache_lookup` | 1 | 0 | 1 | 0 |
| `youtube_playlist_items_list` | `cache_store` | 41 | 3 | 25 | 12 |
| `youtube_playlist_items_list` | `http` | 41 | 94 | 250 | 223 |
| `youtube_playlist_items_list` | `store_lock` | 20 | 0 | 1 | 0 |
| `youtube_playlist_items_list` | `total` | 20 | 127 | 250 | 186 |
| `youtube_playlists_list` | `cache_lookup` | 1 | 0 | 1 | 0 |
| `youtube_playlists_list` | `cache_store` | 21 | 2 | 25 | 12 |
| `youtube_playlists_list` | `http` | 21 | 94 | 250 | 185 |
| `youtube_playlists_list` | `store_lock` | 21 | 0 | 1 | 0 |
| `youtube_playlists_list` | `total` | 21 | 144 | 250 | 265 |
| `youtube_quota_status` | `total` | 21 | 0 | 1 | 0 |
| `youtube_search` | `cache_lookup` | 3 | 3 | 10 | 9 |
| `youtube_search` | `cache_store` | 22 | 7 | 25 | 11 |
| `youtube_search` | `http` | 22 | 349 | 500 | 444 |
| `youtube_search` | `parse` | 1 | 0 | 1 | 0 |
| `youtube_search` | `store_lock` | 23 | 0 | 1 | 0 |
| `youtube_search` | `total` | 23 | 396 | 500 | 499 |
| `youtube_transcript` | `cache_lookup` | 1 | 0 | 1 | 0 |
| `youtube_transcript` | `cache_store` | 21 | 3 | 10 | 11 |
| `youtube_transcript` | `store_lock` | 21 | 0 | 1 | 0 |
| `youtube_transcript` | `total` | 21 | 243 | 500 | 399 |
| `youtube_transcript` | `transcript_parse` | 21 | 1 | 5 | 2 |
| `youtube_transcript` | `transcript_player` | 21 | 99 | 250 | 151 |
| `youtube_transcript` | `transcript_render` | 21 | 0 | 1 | 0 |
| `youtube_transcript` | `transcript_timedtext` | 21 | 62 | 100 | 197 |
| `youtube_videos_list` | `cache_lookup` | 2 | 0 | 1 | 0 |
| `youtube_videos_list` | `cache_store` | 42 | 3 | 10 | 12 |
| `youtube_videos_list` | `http` | 42 | 60 | 100 | 106 |
| `youtube_videos_list` | `store_lock` | 21 | 0 | 1 | 0 |
| `youtube_videos_list` | `total` | 21 | 106 | 250 | 163 |

### Warm (one unmeasured warmup pass, then `n=20` cache hits)

| Tool | Phase | n | avg_ms | p95_ms | max_ms |
|---|---|---|---|---|---|
| `youtube_channel_recent` | `channel_resolve` | 22 | 27 | 50 | 137 |
| `youtube_channel_recent` | `playlist_page` | 22 | 27 | 50 | 131 |
| `youtube_channel_recent` | `store_lock` | 22 | 0 | 1 | 0 |
| `youtube_channel_recent` | `total` | 22 | 122 | 250 | 413 |
| `youtube_channel_recent` | `video_details` | 22 | 25 | 50 | 105 |
| `youtube_channels_list` | `cache_lookup` | 43 | 1 | 10 | 14 |
| `youtube_channels_list` | `cache_store` | 1 | 8 | 10 | 8 |
| `youtube_channels_list` | `http` | 1 | 85 | 100 | 85 |
| `youtube_channels_list` | `parse` | 42 | 0 | 1 | 0 |
| `youtube_channels_list` | `store_lock` | 21 | 0 | 1 | 0 |
| `youtube_channels_list` | `total` | 21 | 31 | 50 | 45 |
| `youtube_playlist_items_list` | `cache_lookup` | 43 | 1 | 10 | 13 |
| `youtube_playlist_items_list` | `cache_store` | 2 | 10 | 10 | 10 |
| `youtube_playlist_items_list` | `http` | 2 | 88 | 100 | 98 |
| `youtube_playlist_items_list` | `parse` | 41 | 0 | 1 | 0 |
| `youtube_playlist_items_list` | `store_lock` | 21 | 0 | 1 | 0 |
| `youtube_playlist_items_list` | `total` | 21 | 37 | 50 | 158 |
| `youtube_playlists_list` | `cache_lookup` | 22 | 1 | 10 | 9 |
| `youtube_playlists_list` | `cache_store` | 1 | 9 | 10 | 9 |
| `youtube_playlists_list` | `http` | 1 | 82 | 100 | 82 |
| `youtube_playlists_list` | `parse` | 21 | 0 | 1 | 0 |
| `youtube_playlists_list` | `store_lock` | 22 | 0 | 1 | 0 |
| `youtube_playlists_list` | `total` | 22 | 36 | 50 | 140 |
| `youtube_quota_status` | `total` | 21 | 0 | 1 | 0 |
| `youtube_search` | `cache_lookup` | 23 | 1 | 10 | 10 |
| `youtube_search` | `cache_store` | 2 | 11 | 25 | 12 |
| `youtube_search` | `http` | 2 | 342 | 500 | 399 |
| `youtube_search` | `parse` | 21 | 0 | 1 | 0 |
| `youtube_search` | `store_lock` | 23 | 0 | 1 | 0 |
| `youtube_search` | `total` | 23 | 65 | 500 | 481 |
| `youtube_transcript` | `cache_lookup` | 22 | 1 | 10 | 10 |
| `youtube_transcript` | `cache_store` | 1 | 11 | 25 | 11 |
| `youtube_transcript` | `store_lock` | 22 | 0 | 1 | 0 |
| `youtube_transcript` | `total` | 22 | 46 | 50 | 327 |
| `youtube_transcript` | `transcript_parse` | 1 | 2 | 5 | 2 |
| `youtube_transcript` | `transcript_player` | 1 | 139 | 250 | 139 |
| `youtube_transcript` | `transcript_render` | 22 | 0 | 1 | 0 |
| `youtube_transcript` | `transcript_timedtext` | 1 | 80 | 100 | 80 |
| `youtube_videos_list` | `cache_lookup` | 44 | 1 | 25 | 12 |
| `youtube_videos_list` | `cache_store` | 2 | 10 | 10 | 10 |
| `youtube_videos_list` | `http` | 2 | 69 | 100 | 88 |
| `youtube_videos_list` | `parse` | 42 | 0 | 1 | 0 |
| `youtube_videos_list` | `store_lock` | 22 | 0 | 1 | 0 |
| `youtube_videos_list` | `total` | 22 | 37 | 50 | 152 |

Notes: warm client-observed median was ~53ms for single-call Data API /
transcript tools vs. server `total` approx-p50 50ms, and
`youtube_channel_recent` client median 126ms — the per-phase
`record_perf` transactions under the store lock dominate warm `total`.
Warm `youtube_search` `total` approx-p95 stays 500ms because the two
discovery/warmup misses are in the same histogram.

### Concurrent (warm volume, 8 workers × 20 rounds, no `search`)

Server `perf[]` (same shape as above):

| Tool | Phase | n | avg_ms | p95_ms | max_ms |
|---|---|---|---|---|---|
| `youtube_channel_recent` | `channel_resolve` | 162 | 22 | 50 | 134 |
| `youtube_channel_recent` | `playlist_page` | 162 | 23 | 50 | 126 |
| `youtube_channel_recent` | `store_lock` | 162 | 652 | 1000 | 1026 |
| `youtube_channel_recent` | `total` | 162 | 765 | 2500 | 1133 |
| `youtube_channel_recent` | `video_details` | 162 | 23 | 50 | 100 |
| `youtube_channels_list` | `cache_lookup` | 323 | 1 | 10 | 12 |
| `youtube_channels_list` | `cache_store` | 1 | 9 | 10 | 9 |
| `youtube_channels_list` | `http` | 1 | 86 | 100 | 86 |
| `youtube_channels_list` | `parse` | 322 | 0 | 1 | 0 |
| `youtube_channels_list` | `store_lock` | 161 | 374 | 500 | 409 |
| `youtube_channels_list` | `total` | 161 | 407 | 500 | 449 |
| `youtube_playlist_items_list` | `cache_lookup` | 323 | 1 | 10 | 13 |
| `youtube_playlist_items_list` | `cache_store` | 2 | 9 | 10 | 10 |
| `youtube_playlist_items_list` | `http` | 2 | 84 | 100 | 97 |
| `youtube_playlist_items_list` | `parse` | 321 | 0 | 1 | 0 |
| `youtube_playlist_items_list` | `store_lock` | 161 | 379 | 500 | 429 |
| `youtube_playlist_items_list` | `total` | 161 | 413 | 500 | 464 |
| `youtube_playlists_list` | `cache_lookup` | 2 | 4 | 10 | 9 |
| `youtube_playlists_list` | `cache_store` | 1 | 18 | 25 | 18 |
| `youtube_playlists_list` | `http` | 1 | 96 | 100 | 96 |
| `youtube_playlists_list` | `parse` | 1 | 0 | 1 | 0 |
| `youtube_playlists_list` | `store_lock` | 2 | 0 | 1 | 0 |
| `youtube_playlists_list` | `total` | 2 | 111 | 250 | 184 |
| `youtube_quota_status` | `total` | 161 | 462 | 1000 | 999 |
| `youtube_search` | `cache_lookup` | 3 | 3 | 10 | 9 |
| `youtube_search` | `cache_store` | 2 | 10 | 10 | 10 |
| `youtube_search` | `http` | 2 | 324 | 500 | 353 |
| `youtube_search` | `parse` | 1 | 0 | 1 | 0 |
| `youtube_search` | `store_lock` | 3 | 0 | 1 | 0 |
| `youtube_search` | `total` | 3 | 280 | 500 | 435 |
| `youtube_transcript` | `cache_lookup` | 2 | 4 | 10 | 9 |
| `youtube_transcript` | `cache_store` | 1 | 10 | 10 | 10 |
| `youtube_transcript` | `store_lock` | 2 | 0 | 1 | 0 |
| `youtube_transcript` | `total` | 2 | 176 | 500 | 310 |
| `youtube_transcript` | `transcript_parse` | 1 | 1 | 1 | 1 |
| `youtube_transcript` | `transcript_player` | 1 | 120 | 250 | 120 |
| `youtube_transcript` | `transcript_render` | 2 | 0 | 1 | 0 |
| `youtube_transcript` | `transcript_timedtext` | 1 | 85 | 100 | 85 |
| `youtube_videos_list` | `cache_lookup` | 324 | 1 | 10 | 12 |
| `youtube_videos_list` | `cache_store` | 2 | 9 | 10 | 10 |
| `youtube_videos_list` | `http` | 2 | 68 | 100 | 88 |
| `youtube_videos_list` | `parse` | 322 | 0 | 1 | 0 |
| `youtube_videos_list` | `store_lock` | 162 | 224 | 500 | 406 |
| `youtube_videos_list` | `total` | 162 | 258 | 500 | 436 |

Client-observed latency (client-observed, 160 calls per tool):

| Tool | median_ms | p95_ms | max_ms |
|---|---|---|---|
| `youtube_quota_status` | 458.9 | 924.0 | 1010.1 |
| `youtube_videos_list` | 285.9 | 431.9 | 458.0 |
| `youtube_channels_list` | 432.0 | 461.4 | 471.3 |
| `youtube_playlist_items_list` | 438.3 | 470.7 | 488.0 |
| `youtube_channel_recent` | 799.9 | 1062.2 | 1153.0 |

Notes: even warm cache hits serialize — `store_lock` approx-p95 is
500–1000ms while the work behind the lock (`cache_lookup`/`parse`,
25ms sub-phases) is unchanged from the warm run. Contention is
acquisition wait against the lock held across the whole `run*`, not
HTTP. `store_hold` instrumentation (issue #100 step 7) will split
acquisition wait from hold time.

## 2026-12-19 — single quota debit + HTTP timeout (issue #100, `quota-and-timeout`)

After-numbers for `youtube_search` and `youtube_transcript` only (the two
paths whose quota pre-check was removed); other tools were run by the
harness but are not re-recorded here. Baseline is the
`perf-harness` PR (#101) cold/warm `n=20` run from commit `b47acaf`.
Docker image `yt-rust-mcp:local`, HTTP transport, fresh cache volume per
mode, `ENABLE_MCP_TRANSCRIPT=1`, `RUST_LOG=yt_rust_mcp=debug`. `p95_ms`
values are approx (histogram-bucket upper bounds). Phase `n` includes
discovery/warmup calls. Gate: no phase `p95_ms` worse than one histogram
bucket vs. baseline — met (see notes).

### Cold (`bypass_cache: true`)

| Tool | Phase | n | avg_ms | p95_ms | max_ms |
|---|---|---|---|---|---|
| `youtube_search` | `cache_lookup` | 5 | 6 | 25 | 11 |
| `youtube_search` | `cache_store` | 42 | 7 | 25 | 11 |
| `youtube_search` | `http` | 42 | 350 | 500 | 463 |
| `youtube_search` | `parse` | 3 | 0 | 1 | 0 |
| `youtube_search` | `store_lock` | 45 | 0 | 1 | 0 |
| `youtube_search` | `total` | 45 | 387 | 500 | 513 |
| `youtube_transcript` | `cache_lookup` | 2 | 4 | 10 | 9 |
| `youtube_transcript` | `cache_store` | 41 | 2 | 10 | 11 |
| `youtube_transcript` | `store_lock` | 42 | 0 | 1 | 0 |
| `youtube_transcript` | `total` | 42 | 234 | 500 | 399 |
| `youtube_transcript` | `transcript_parse` | 41 | 1 | 5 | 2 |
| `youtube_transcript` | `transcript_player` | 41 | 96 | 250 | 151 |
| `youtube_transcript` | `transcript_render` | 42 | 0 | 1 | 0 |
| `youtube_transcript` | `transcript_timedtext` | 41 | 61 | 100 | 197 |

### Warm, after (one unmeasured warmup pass, then `n=20` cache hits)

| Tool | Phase | n | avg_ms | p95_ms | max_ms |
|---|---|---|---|---|---|
| `youtube_search` | `cache_lookup` | 46 | 1 | 10 | 10 |
| `youtube_search` | `cache_store` | 2 | 11 | 25 | 12 |
| `youtube_search` | `http` | 2 | 342 | 500 | 399 |
| `youtube_search` | `parse` | 44 | 0 | 1 | 0 |
| `youtube_search` | `store_lock` | 46 | 0 | 1 | 0 |
| `youtube_search` | `total` | 46 | 49 | 50 | 481 |
| `youtube_transcript` | `cache_lookup` | 44 | 1 | 10 | 10 |
| `youtube_transcript` | `cache_store` | 1 | 11 | 25 | 11 |
| `youtube_transcript` | `store_lock` | 44 | 0 | 1 | 0 |
| `youtube_transcript` | `total` | 44 | 38 | 50 | 327 |
| `youtube_transcript` | `transcript_parse` | 1 | 2 | 5 | 2 |
| `youtube_transcript` | `transcript_player` | 1 | 139 | 250 | 139 |
| `youtube_transcript` | `transcript_render` | 44 | 0 | 1 | 0 |
| `youtube_transcript` | `transcript_timedtext` | 1 | 80 | 100 | 80 |

Notes: cold `youtube_search` `cache_lookup` approx-p95 moved one bucket
(10 → 25ms) — within the one-bucket no-regression gate, and the removed
reads are below histogram resolution at this sample size as expected.
Warm `youtube_search` `total` approx-p95 dropped 500 → 50ms because the
discovery/warmup misses are diluted below the p95 rank at `n=46`; this
is a sampling artefact, not a fix effect. The 30s client timeouts do not
affect happy-path latencies.
