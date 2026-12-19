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

## 2026-12-19 — batch perf writes (issue #100, `perf-write-batch`)

Before = `perf-harness` (#101) baseline; after = this PR. `n=20` per
workload (concurrent: 8 workers × 20 rounds), fresh volume per mode,
`ENABLE_MCP_TRANSCRIPT=1`, `RUST_LOG=yt_rust_mcp=debug`. Server `p95_ms`
values are approx (histogram-bucket upper bounds); phase `n` includes
discovery/warmup calls. Change: `perf::observe` pushes a
`PerfObservation` to a per-call sink and `Store::record_perf_batch`
writes all phases in one transaction (log lines stay immediate), instead
of one transaction per phase under the store lock.

### Cold — server `total` (before → after)

| Tool | n (before) | avg_ms | p95_ms | max_ms | n (after) | avg_ms | p95_ms | max_ms |
|---|---|---|---|---|---|---|---|---|
| `youtube_channel_recent` | 21 | 384 | 500 | 538 | 21 | 279 | 500 | 476 |
| `youtube_channels_list` | 20 | 107 | 250 | 137 | 20 | 79 | 250 | 105 |
| `youtube_playlist_items_list` | 20 | 127 | 250 | 186 | 20 | 97 | 250 | 135 |
| `youtube_playlists_list` | 21 | 144 | 250 | 265 | 21 | 98 | 250 | 128 |
| `youtube_quota_status` | 21 | 0 | 1 | 0 | 21 | 0 | 1 | 0 |
| `youtube_search` | 23 | 396 | 500 | 499 | 22 | 389 | 500 | 481 |
| `youtube_transcript` | 21 | 243 | 500 | 399 | 21 | 174 | 250 | 313 |
| `youtube_videos_list` | 21 | 106 | 250 | 163 | 21 | 77 | 250 | 107 |

### Cold — client-observed latency (before → after)

| Tool | median_ms | p95_ms | max_ms | median_ms | p95_ms | max_ms |
|---|---|---|---|---|---|---|
| `youtube_quota_status` | 11.1 | 12.8 | 13.2 | 10.8 | 11.5 | 11.5 |
| `youtube_search` | 428.1 | 497.8 | 521.5 | 410.0 | 461.0 | 477.0 |
| `youtube_videos_list` | 127.1 | 160.8 | 186.3 | 100.1 | 125.1 | 129.5 |
| `youtube_channels_list` | 128.7 | 156.2 | 158.0 | 102.3 | 125.4 | 127.5 |
| `youtube_playlists_list` | 157.0 | 181.0 | 181.7 | 123.1 | 155.3 | 160.6 |
| `youtube_playlist_items_list` | 145.9 | 186.4 | 207.9 | 119.9 | 153.1 | 169.8 |
| `youtube_channel_recent` | 398.9 | 495.0 | 496.3 | 287.2 | 417.0 | 502.7 |
| `youtube_transcript` | 244.6 | 340.3 | 420.4 | 193.8 | 227.9 | 228.9 |

### Warm — server `total` (before → after)

| Tool | n (before) | avg_ms | p95_ms | max_ms | n (after) | avg_ms | p95_ms | max_ms |
|---|---|---|---|---|---|---|---|---|
| `youtube_channel_recent` | 22 | 122 | 250 | 413 | 22 | 16 | 50 | 260 |
| `youtube_channels_list` | 21 | 31 | 50 | 45 | 21 | 0 | 10 | 9 |
| `youtube_playlist_items_list` | 21 | 37 | 50 | 158 | 21 | 7 | 10 | 143 |
| `youtube_playlists_list` | 22 | 36 | 50 | 140 | 22 | 5 | 10 | 102 |
| `youtube_quota_status` | 21 | 0 | 1 | 0 | 21 | 0 | 1 | 0 |
| `youtube_search` | 23 | 65 | 500 | 481 | 23 | 38 | 500 | 499 |
| `youtube_transcript` | 22 | 46 | 50 | 327 | 22 | 11 | 10 | 240 |
| `youtube_videos_list` | 22 | 37 | 50 | 152 | 22 | 4 | 25 | 69 |

### Warm — client-observed latency (before → after)

| Tool | median_ms | p95_ms | max_ms | median_ms | p95_ms | max_ms |
|---|---|---|---|---|---|---|
| `youtube_quota_status` | 10.6 | 11.3 | 11.6 | 11.3 | 13.9 | 14.9 |
| `youtube_search` | 54.0 | 62.0 | 68.1 | 21.7 | 25.4 | 32.5 |
| `youtube_videos_list` | 53.1 | 62.7 | 67.5 | 20.0 | 31.5 | 32.7 |
| `youtube_channels_list` | 52.5 | 59.8 | 69.6 | 19.5 | 22.8 | 32.1 |
| `youtube_playlists_list` | 53.1 | 59.6 | 62.4 | 20.0 | 30.3 | 32.1 |
| `youtube_playlist_items_list` | 52.0 | 64.1 | 66.2 | 19.5 | 21.6 | 27.5 |
| `youtube_channel_recent` | 126.1 | 163.6 | 174.9 | 19.5 | 52.9 | 54.5 |
| `youtube_transcript` | 55.1 | 60.4 | 69.8 | 21.5 | 24.8 | 32.2 |

### Concurrent — server `total` (before → after, 160 calls per tool)

| Tool | n (before) | avg_ms | p95_ms | max_ms | n (after) | avg_ms | p95_ms | max_ms |
|---|---|---|---|---|---|---|---|---|
| `youtube_channel_recent` | 162 | 765 | 2500 | 1133 | 162 | 167 | 250 | 249 |
| `youtube_channels_list` | 161 | 407 | 500 | 449 | 161 | 150 | 250 | 175 |
| `youtube_playlist_items_list` | 161 | 413 | 500 | 464 | 161 | 155 | 250 | 173 |
| `youtube_quota_status` | 161 | 462 | 1000 | 999 | 161 | 105 | 250 | 175 |
| `youtube_videos_list` | 162 | 258 | 500 | 436 | 162 | 116 | 250 | 166 |

### Concurrent — client-observed latency (before → after)

| Tool | median_ms | p95_ms | max_ms | median_ms | p95_ms | max_ms |
|---|---|---|---|---|---|---|
| `youtube_quota_status` | 458.9 | 924.0 | 1010.1 | 118.5 | 162.1 | 186.3 |
| `youtube_videos_list` | 285.9 | 431.9 | 458.0 | 138.7 | 182.4 | 190.8 |
| `youtube_channels_list` | 432.0 | 461.4 | 471.3 | 172.2 | 190.0 | 198.4 |
| `youtube_playlist_items_list` | 438.3 | 470.7 | 488.0 | 178.6 | 192.0 | 197.2 |
| `youtube_channel_recent` | 799.9 | 1062.2 | 1153.0 | 192.3 | 212.1 | 218.8 |

Notes: the per-phase transaction was the dominant warm cost — every
phase (not just HTTP) was committing under the store lock. Batching
removes one transaction per phase; warm `total` improves by several
buckets for every Data API tool and concurrent `store_lock` wait falls
with it. Remaining approx-p95 movements are one bucket (10 → 25ms) on
`cache_store`/`http` phases with `n ≤ 3` (discovery/warmup only, not
sampled calls), and warm `youtube_search` `total` approx-p95 stays at
500ms because the two discovery/warmup misses sit at the top of the
histogram in both runs.

## 2026-12-19 — transcript render once (issue #100, `transcript-render-once`)

Before = main (with #104 batching); after = this PR. Isolated A/B on
`youtube_transcript` only (fresh volume per build; `n=20` cold
`bypass_cache: true` then `n=20` warm hits on the same container).
`p95_ms` values are approx (histogram-bucket upper bounds). Change:
uncapped first-page calls reuse the single `render_chunk` result for
`total_char_count` instead of rendering the whole window a second time
for the count; capped/cursor calls unchanged.

### Cold — client-observed latency, transcript only (before → after)

|  | median_ms | p95_ms | max_ms | median_ms | p95_ms | max_ms |
|---|---|---|---|---|---|---|
| `youtube_transcript` | 204.3 | 261.0 | 261.1 | 214.0 | 276.4 | 342.4 |

### Cold — server phases (before → after)

| Phase | n | avg_ms | p95_ms | max_ms | n | avg_ms | p95_ms | max_ms |
|---|---|---|---|---|---|---|---|---|
| `cache_store` | 20 | 5 | 25 | 25 | 20 | 5 | 25 | 21 |
| `store_lock` | 20 | 0 | 1 | 0 | 20 | 0 | 1 | 0 |
| `total` | 20 | 175 | 250 | 240 | 20 | 197 | 250 | 318 |
| `transcript_parse` | 20 | 1 | 5 | 2 | 20 | 1 | 5 | 2 |
| `transcript_player` | 20 | 96 | 250 | 134 | 20 | 99 | 250 | 152 |
| `transcript_render` | 20 | 0 | 1 | 0 | 20 | 0 | 1 | 0 |
| `transcript_timedtext` | 20 | 60 | 100 | 110 | 20 | 78 | 250 | 115 |

### Warm — client-observed latency, transcript only (before → after)

|  | median_ms | p95_ms | max_ms | median_ms | p95_ms | max_ms |
|---|---|---|---|---|---|---|
| `youtube_transcript` | 21.4 | 24.9 | 28.9 | 21.9 | 25.0 | 27.5 |

Notes: this transcript renders in <1ms, so `transcript_render` is 0ms
before and after and live `total` is dominated by HTTP (differences are
network noise, within one histogram bucket on every phase). The speedup
is by construction only — one full-window render instead of two on the
uncapped first-page path — and is pinned by the new
`uncapped_first_page_reports_total_as_full_render` unit test. Not
measured for long transcripts; expect the saving to grow with cue
count.

## 2026-12-19 — `store_hold` instrumentation (issue #100, `store-hold-phase`)

Measurement only. Added `store_hold` (lock-acquired → `record_tool_call`
complete, success path) to `run`/`run_channel_recent`/`run_transcript`
and to the diagnostics `store_lock` recommendation arm. Concurrency
probe: warm volume, 8 workers × 20 rounds per tool (160 calls per tool),
no `search` (quota day exhausted for search; probe uses cached IDs
locally). Before = #101 concurrent baseline; after = this PR
(`store_lock`/`store_hold` only; client latency also shown).

### Concurrent — server phases (before → after)

| Tool | Phase | n (before) | avg_ms | p95_ms | max_ms | n (after) | avg_ms | p95_ms | max_ms |
|---|---|---|---|---|---|---|---|---|---|
| `youtube_channel_recent` | `store_lock` | 162 | 652 | 1000 | 1026 | 161 | 239 | 500 | 275 |
| `youtube_channel_recent` | `store_hold` | — | — | — | — | 161 | 25 | 50 | 244 |
| `youtube_channels_list` | `store_lock` | 161 | 374 | 500 | 409 | 161 | 221 | 250 | 243 |
| `youtube_channels_list` | `store_hold` | — | — | — | — | 161 | 21 | 50 | 121 |
| `youtube_playlist_items_list` | `store_lock` | 161 | 379 | 500 | 429 | 161 | 227 | 250 | 249 |
| `youtube_playlist_items_list` | `store_hold` | — | — | — | — | 161 | 22 | 50 | 152 |
| `youtube_videos_list` | `store_lock` | 162 | 224 | 500 | 406 | 161 | 155 | 250 | 247 |
| `youtube_videos_list` | `store_hold` | — | — | — | — | 161 | 22 | 50 | 120 |

### Concurrent — client-observed latency, lock probe (before → after)

| Tool | median_ms | p95_ms | max_ms | median_ms | p95_ms | max_ms |
|---|---|---|---|---|---|---|
| `youtube_quota_status` | 458.9 | 924.0 | 1010.1 | 157.5 | 239.6 | 277.4 |
| `youtube_videos_list` | 285.9 | 431.9 | 458.0 | 190.2 | 271.0 | 283.1 |
| `youtube_channels_list` | 432.0 | 461.4 | 471.3 | 257.8 | 270.6 | 275.4 |
| `youtube_playlist_items_list` | 438.3 | 470.7 | 488.0 | 264.8 | 275.3 | 282.4 |
| `youtube_channel_recent` | 799.9 | 1062.2 | 1153.0 | 276.1 | 298.8 | 308.7 |

Gate for step 8 (`lock-across-http`): `store_hold` p95 dominating
`store_lock`. **Not met** — `store_hold` approx-p95 is 50ms for every
tool while `store_lock` approx-p95 is 250–500ms (acquisition queueing
behind ~20ms warm holds, not hold time itself). Step 8 is skipped per
the plan; the lock is not restructured. (The large client-latency drop
vs. the #101 baseline is the #104 perf-batching effect, already
recorded.)
