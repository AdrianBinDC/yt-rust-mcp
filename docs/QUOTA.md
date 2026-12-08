# Quota (v1)

YouTube Data API projects get a **daily quota**. Defaults change; check Google Cloud → APIs → YouTube Data API v3 → Quotas.

Practical rules for this MCP:

1. **Three counters.** A live Data API page spends exactly one of `search` or `non_search`. A live transcript fetch spends one `transcript`. A cache hit spends none.

| Tool | API | Counter | Cost per live page | Default daily size |
|---|---|---|---|---|
| `youtube_search` | `search.list` | `search` | 1 | 100 (`YOUTUBE_SEARCH_BUDGET`) |
| `youtube_videos_list` | `videos.list` | `non_search` | 1 | 10,000 shared (`YOUTUBE_NON_SEARCH_BUDGET`) |
| `youtube_channels_list` | `channels.list` | `non_search` | 1 | same 10,000 |
| `youtube_playlists_list` | `playlists.list` | `non_search` | 1 | same 10,000 |
| `youtube_playlist_items_list` | `playlistItems.list` | `non_search` | 1 | same 10,000 |
| `youtube_channel_recent` | `channels.list` + `playlistItems.list` (+ optional `videos.list`) | `non_search` | 1 per live call | same 10,000 |
| `youtube_transcript` | experimental undocumented caption track | `transcript` | 1 live fetch | 200 (`YOUTUBE_TRANSCRIPT_BUDGET`) |
| `youtube_quota_status` | none (local SQLite) | none | 0 | n/a |

A cache hit spends nothing, and this counter does not change `search` or `non_search`. Successful transcript fetches are cached for 30 days by default (`ttl_seconds.transcript` in `config/default.toml`); pass `bypass_cache: true` to force a live refresh (which spends 1 `transcript`).

`search.list` does not spend `non_search`. The other Data API tools do not spend `search`. `youtube_transcript` spends only `transcript`. `youtube_quota_status` reads local SQLite state only (zero network calls, zero quota debit). The three counters live in the SQLite file named in the design spec.

Deferred catalog methods (`videoCategories.list`, `i18nLanguages.list`, `i18nRegions.list`) are not v1 tools. If added later, each costs 1 on `non_search`.

2. **Example:** one search, then three video lookups. `search` 100 → 99. `non_search` 10,000 → 9,997. After 100 searches, `search` is done for the day even if `non_search` is still full.
3. **Failed calls can still cost quota.** Validate inputs before HTTP.
4. **Pagination multiplies cost.** Each page of `playlistItems.list` / `search.list` is another call.
5. A call that cannot pay returns a tool error naming the counter and how many calls remain. A successful Data API result does not include that balance. When another page exists, the result includes `quota_note`.
6. **Inspecting balances (`youtube_quota_status`):** Call `youtube_quota_status` with no arguments to inspect the current `America/Los_Angeles` `quota_day` (`YYYY-MM-DD`), `counters` (`search`, `non_search`, and `transcript` — each with `spent`, `budget`, and `remaining` clamped at `0`, plus `enabled` on `transcript`), and `cache` (`entries` total rows currently stored in SQLite `cache` matching `max_entries` enforcement, and `max_entries`). Expired cache rows are removed lazily on read or evicted via LRU on write. Calling `youtube_quota_status` performs O(1) read-only SQLite queries, makes zero external HTTP calls, and spends `0` quota.

Tool descriptions name which counter they spend. The server refuses the call when the local counter cannot pay.
