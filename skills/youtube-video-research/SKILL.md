---
name: youtube-video-research
description: Discovery-to-inspection playbook for researching public YouTube videos, playlists, and channels with minimal quota.
---

# YouTube Video Research

Use this workflow to move from discovery to detailed inspection while preserving the scarce `search` budget.

## Rules

1. **Never use `youtube_search` when an ID or handle is known:**
   - Known video ID(s) -> `youtube_videos_list` (batch up to 50 comma-separated IDs in a single `1 non_search` call; never pass paging args).
   - Known channel ID/handle/username -> `youtube_channels_list` or `youtube_channel_recent`.
   - Known playlist ID -> `youtube_playlist_items_list` (items) or `youtube_playlists_list` (playlist metadata).

2. **Keep `youtube_search` bounded:**
   - Default `max_pages` is `1` (hard cap `5`).
   - Narrow queries with `type` (`video`, `channel`, `playlist`), `published_after`, and `channel_id` when applicable.

3. **Choose the right `youtube_transcript` format:**
   - Use `format: "text"` (default) for summarization and reading.
   - Use `format: "srt"` or `"vtt"` when exact cue timestamps are needed.
   - Switching formats for the same `(video_id, lang)` reuses cached cues at `0` transcript quota.
