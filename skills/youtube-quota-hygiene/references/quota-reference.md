# Quota & Cache Reference

## Daily Counters (Pacific Time Reset)

| Counter | Default Budget | Tools | Cost per Live Page / Call |
|---|---|---|---|
| `search` | `100` | `youtube_search` | `1` per live page |
| `non_search` | `10000` | `youtube_videos_list`, `youtube_channels_list`, `youtube_playlists_list`, `youtube_playlist_items_list`, `youtube_channel_recent` | `1` per live page (`1-3` uncached for `youtube_channel_recent`) |
| `transcript` | `200` | `youtube_transcript` (opt-in) | `1` per live fetch |
| None | Unlimited | `youtube_quota_status`, `youtube://quota/status`, `youtube://server/config`, `skill://*` | `0` (local only) |

## Default Cache TTLs (`config/default.toml`)

- `search`: `3600` seconds (1 hour)
- `videos`: `86400` seconds (24 hours)
- `playlist_items`: `86400` seconds (24 hours)
- `channels`: `604800` seconds (7 days)
- `playlists`: `604800` seconds (7 days)
- `transcript`: `2592000` seconds (30 days)
