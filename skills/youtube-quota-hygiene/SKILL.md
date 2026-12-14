---
name: youtube-quota-hygiene
description: Rules for Pacific Time daily quota counters, SQLite cache TTLs, bypass_cache, and read-only API-key constraints.
---

# YouTube Quota Hygiene

`yt-rust-mcp` enforces local daily budgets in SQLite and resets counters at **Pacific Time (`America/Los_Angeles`) midnight**.

## Key Principles

1. **Independent counters:** `search` (`100`/day default), `non_search` (`10000`/day default), and `transcript` (`200`/day default) are tracked separately.
2. **Cache-first:** Cache hits cost `0` quota and make `0` external HTTP calls. Only set `bypass_cache: true` when fresh upstream data is explicitly required.
3. **Read-only, public data, API key only:** OAuth/auth-only parameters (`forMine`, `mine`, `onBehalfOfContentOwner`, etc.), camelCase typos, and paging args on `youtube_videos_list` are refused before touching cache or quota.

For exact counter costs and default TTL tiers, see [references/quota-reference.md](references/quota-reference.md).
