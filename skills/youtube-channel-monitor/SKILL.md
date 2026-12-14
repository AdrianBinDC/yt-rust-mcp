---
name: youtube-channel-monitor
description: Quota-efficient playbook for polling a public YouTube channel's recent uploads without spending search quota.
---

# YouTube Channel Monitor

Use this workflow when checking one or more public channels for new uploads.

## Steps

1. **Check local quota first (0 cost):**
   Call `youtube_quota_status` or read `youtube://quota/status` to confirm remaining `non_search` (and optional `transcript`) budget.

2. **Poll recent uploads without `youtube_search`:**
   Call `youtube_channel_recent` with `for_handle` (e.g. `@aiDotEngineer`) or `channel_id` (`UC...`):
   - Pass `published_after` (RFC 3339, e.g. `2026-03-01T00:00:00Z`) to stop pagination early once older uploads are reached.
   - Keep `include_video_details: false` for lightweight discovery; set `include_video_details: true` only when duration or view/like/comment counts are needed (adds at most 1 batched `videos.list` call).
   - Keep `bypass_cache: false` (default) so repeated polls within the cache TTL cost `0` quota.

3. **Fetch transcripts selectively (only if enabled):**
   When `counters.transcript.enabled` is `true`, call `youtube_transcript` only for the specific `video_id`s you need to summarize. Cached transcripts stay fresh for 30 days by default.
