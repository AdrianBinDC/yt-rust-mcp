When to use: you have a channel id or handle and want its recent uploads, optionally filtered by published_after and enriched with video duration and statistics (include_video_details, default false).
When not to use: you need a keyword search across YouTube (use youtube_search), or you already have a non-uploads playlist id (use youtube_playlist_items_list).
Quota: 1-3 non_search calls when uncached (channels.list, playlistItems.list page(s), and optional single videos.list batch). Cached entries cost 0. Does not spend search.
