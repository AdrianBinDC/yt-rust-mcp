When to use: you want to inspect today's PT quota day, remaining local daily budgets (`search`, `non_search`, `transcript`), and SQLite cache usage before running calls.
When not to use: you need YouTube data or Google Cloud Monitoring totals (this reports only this server's local SQLite ledger and cache).
Quota: 0. Read-only local SQLite check with zero external HTTP calls and no quota debit.
