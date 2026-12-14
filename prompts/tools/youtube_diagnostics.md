When to use: you want local telemetry (cache hit/miss rates, payload sizes, error counts, quota pressure) and actionable optimization recommendations for config or tool usage.
When not to use: you need live YouTube data or only want today's raw quota numbers (use youtube_quota_status).
Quota: 0 (read-only local SQLite check, zero network calls).
