use crate::error::ToolError;
use rusqlite::{params, Connection, OptionalExtension};
use schemars::JsonSchema;
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Copy)]
pub struct QuotaLimits {
    pub search_budget: i64,
    pub non_search_budget: i64,
    pub transcript_budget: i64,
    pub transcript_enabled: bool,
    pub max_entries: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct CounterStatus {
    /// Units spent today (Pacific Time).
    pub spent: i64,
    /// Configured daily budget for this counter.
    pub budget: i64,
    /// Remaining units available today.
    pub remaining: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct TranscriptCounterStatus {
    /// Whether `youtube_transcript` is enabled.
    pub enabled: bool,
    /// Live transcript fetches spent today (Pacific Time).
    pub spent: i64,
    /// Configured daily transcript budget.
    pub budget: i64,
    /// Remaining transcript fetches available today.
    pub remaining: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct CountersStatus {
    /// Daily `youtube.search.list` counter (`100`/day default).
    pub search: CounterStatus,
    /// Daily non-search Data API counter (`10000`/day default).
    pub non_search: CounterStatus,
    /// Daily experimental transcript fetch counter.
    pub transcript: TranscriptCounterStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct CacheStatus {
    /// Current number of cached responses in SQLite.
    pub entries: i64,
    /// Configured maximum cache entries before LRU eviction.
    pub max_entries: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct QuotaStatus {
    /// Current YouTube quota day in `America/Los_Angeles` (`YYYY-MM-DD`).
    pub quota_day: String,
    /// Daily quota counters.
    pub counters: CountersStatus,
    /// Local SQLite cache occupancy.
    pub cache: CacheStatus,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path, page_cache_kib: i64) -> Result<Self, ToolError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ToolError::Store(e.to_string()))?;
        }
        let conn = Connection::open(path).map_err(|e| ToolError::Store(e.to_string()))?;
        // A negative cache_size tells SQLite that the value is in kibibytes.
        conn.pragma_update(None, "cache_size", -page_cache_kib.min(2048))
            .map_err(|e| ToolError::Store(e.to_string()))?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS cache (
                cache_key TEXT PRIMARY KEY,
                body TEXT NOT NULL,
                expires_at INTEGER NOT NULL,
                last_used INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS quota (
                name TEXT PRIMARY KEY,
                spent INTEGER NOT NULL,
                day TEXT NOT NULL
            );",
        )
        .map_err(|e| ToolError::Store(e.to_string()))?;
        Ok(Self { conn })
    }

    pub fn get_fresh(&self, key: &str, now: i64) -> Result<Option<String>, ToolError> {
        let row: Option<(String, i64)> = self
            .conn
            .query_row(
                "SELECT body, expires_at FROM cache WHERE cache_key = ?1",
                params![key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| ToolError::Store(e.to_string()))?;
        let Some((body, expires_at)) = row else {
            return Ok(None);
        };
        if expires_at <= now {
            self.conn
                .execute("DELETE FROM cache WHERE cache_key = ?1", params![key])
                .map_err(|e| ToolError::Store(e.to_string()))?;
            return Ok(None);
        }
        self.conn
            .execute(
                "UPDATE cache SET last_used = ?1 WHERE cache_key = ?2",
                params![now, key],
            )
            .map_err(|e| ToolError::Store(e.to_string()))?;
        Ok(Some(body))
    }

    pub fn put(
        &self,
        key: &str,
        body: &str,
        expires_at: i64,
        now: i64,
        max_entries: i64,
    ) -> Result<(), ToolError> {
        self.conn
            .execute(
                "INSERT INTO cache (cache_key, body, expires_at, last_used)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(cache_key) DO UPDATE SET
                    body = excluded.body,
                    expires_at = excluded.expires_at,
                    last_used = excluded.last_used",
                params![key, body, expires_at, now],
            )
            .map_err(|e| ToolError::Store(e.to_string()))?;
        let count = self.cache_count()?;
        if count > max_entries {
            self.conn
                .execute(
                    "DELETE FROM cache WHERE cache_key IN (
                        SELECT cache_key FROM cache ORDER BY last_used ASC LIMIT ?1
                    )",
                    params![count - max_entries],
                )
                .map_err(|e| ToolError::Store(e.to_string()))?;
        }
        Ok(())
    }

    /// Total rows currently in SQLite `cache` (matches `put`'s `max_entries` cap;
    /// expired rows are removed lazily on `get_fresh` or evicted via LRU in `put`).
    pub fn cache_count(&self) -> Result<i64, ToolError> {
        self.conn
            .query_row("SELECT COUNT(*) FROM cache", [], |row| row.get(0))
            .map_err(|e| ToolError::Store(e.to_string()))
    }

    /// Read-only snapshot of daily quota counters and cache occupancy for `today` (PT `YYYY-MM-DD`).
    pub fn quota_status(&self, today: &str, limits: QuotaLimits) -> Result<QuotaStatus, ToolError> {
        let search_spent = self.spent_today("search", today)?;
        let non_search_spent = self.spent_today("non_search", today)?;
        let transcript_spent = self.spent_today("transcript", today)?;
        let entries = self.cache_count()?;
        Ok(QuotaStatus {
            quota_day: today.to_string(),
            counters: CountersStatus {
                search: CounterStatus {
                    spent: search_spent,
                    budget: limits.search_budget,
                    remaining: (limits.search_budget - search_spent).max(0),
                },
                non_search: CounterStatus {
                    spent: non_search_spent,
                    budget: limits.non_search_budget,
                    remaining: (limits.non_search_budget - non_search_spent).max(0),
                },
                transcript: TranscriptCounterStatus {
                    enabled: limits.transcript_enabled,
                    spent: transcript_spent,
                    budget: limits.transcript_budget,
                    remaining: (limits.transcript_budget - transcript_spent).max(0),
                },
            },
            cache: CacheStatus {
                entries,
                max_entries: limits.max_entries,
            },
        })
    }

    pub fn can_spend(
        &self,
        counter: &str,
        cost: i64,
        budget: i64,
        today: &str,
    ) -> Result<bool, ToolError> {
        Ok(self.spent_today(counter, today)? + cost <= budget)
    }

    pub fn remaining(&self, counter: &str, budget: i64, today: &str) -> Result<i64, ToolError> {
        Ok(budget - self.spent_today(counter, today)?)
    }

    pub fn debit(
        &self,
        counter: &str,
        cost: i64,
        budget: i64,
        today: &str,
    ) -> Result<(), ToolError> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| ToolError::Store(e.to_string()))?;
        let spent = spent_today_tx(&tx, counter, today)?;
        if spent + cost > budget {
            return Err(ToolError::QuotaExhausted {
                counter: match counter {
                    "search" => "search",
                    "transcript" => "transcript",
                    _ => "non_search",
                },
                remaining: budget - spent,
                cost,
            });
        }
        tx.execute(
            "INSERT INTO quota (name, spent, day) VALUES (?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET spent = ?2, day = ?3",
            params![counter, spent + cost, today],
        )
        .map_err(|e| ToolError::Store(e.to_string()))?;
        tx.commit().map_err(|e| ToolError::Store(e.to_string()))?;
        Ok(())
    }

    fn spent_today(&self, counter: &str, today: &str) -> Result<i64, ToolError> {
        spent_today_tx(&self.conn, counter, today)
    }
}

fn spent_today_tx(conn: &Connection, counter: &str, today: &str) -> Result<i64, ToolError> {
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT spent, day FROM quota WHERE name = ?1",
            params![counter],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| ToolError::Store(e.to_string()))?;
    match row {
        Some((spent, day)) if day == today => Ok(spent),
        _ => Ok(0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> Store {
        let path = std::env::temp_dir().join(format!(
            "yt-store-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        Store::open(&path, 2048).unwrap()
    }

    #[test]
    fn open_caps_page_cache_at_two_mibibytes() {
        let path = std::env::temp_dir().join(format!(
            "yt-store-cache-cap-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let store = Store::open(&path, 4096).unwrap();

        let cache_size: i64 = store
            .conn
            .pragma_query_value(None, "cache_size", |row| row.get(0))
            .unwrap();
        assert_eq!(cache_size, -2048);
    }

    #[test]
    fn fresh_row_hits_and_expired_row_misses() {
        let store = temp_store();
        store.put("k", "{\"items\":[]}", 200, 100, 10).unwrap();
        assert!(store.get_fresh("k", 150).unwrap().is_some());
        assert!(store.get_fresh("k", 200).unwrap().is_none());
    }

    #[test]
    fn debit_stops_at_the_budget_and_resets_on_a_new_day() {
        let store = temp_store();
        store.debit("search", 1, 2, "2026-11-01").unwrap();
        store.debit("search", 1, 2, "2026-11-01").unwrap();
        assert!(store.debit("search", 1, 2, "2026-11-01").is_err());
        store.debit("search", 1, 2, "2026-11-02").unwrap();
    }

    #[test]
    fn search_debit_does_not_change_non_search() {
        let store = temp_store();
        store.debit("search", 1, 100, "2026-11-01").unwrap();
        assert!(store
            .can_spend("non_search", 1, 10_000, "2026-11-01")
            .unwrap());
    }

    #[test]
    fn remaining_resets_before_the_new_day_is_written() {
        let store = temp_store();
        store.debit("search", 3, 10, "2026-11-01").unwrap();
        assert_eq!(store.remaining("search", 10, "2026-11-01").unwrap(), 7);
        assert_eq!(store.remaining("search", 10, "2026-11-02").unwrap(), 10);
    }

    #[test]
    fn transcript_debit_names_the_transcript_counter() {
        let store = temp_store();
        let err = store.debit("transcript", 1, 0, "2026-11-01").unwrap_err();
        assert!(err.to_string().contains("transcript"));
        assert!(!err.to_string().contains("non_search"));
    }

    fn default_limits(transcript_enabled: bool, max_entries: i64) -> QuotaLimits {
        QuotaLimits {
            search_budget: 100,
            non_search_budget: 10_000,
            transcript_budget: 200,
            transcript_enabled,
            max_entries,
        }
    }

    #[test]
    fn quota_status_fresh_day_reports_zero_spent_and_is_read_only() {
        let store = temp_store();
        let status = store
            .quota_status("2026-11-01", default_limits(false, 10_000))
            .unwrap();
        assert_eq!(status.quota_day, "2026-11-01");
        assert_eq!(
            status.counters.search,
            CounterStatus {
                spent: 0,
                budget: 100,
                remaining: 100,
            }
        );
        assert_eq!(
            status.counters.non_search,
            CounterStatus {
                spent: 0,
                budget: 10_000,
                remaining: 10_000,
            }
        );
        assert_eq!(
            status.counters.transcript,
            TranscriptCounterStatus {
                enabled: false,
                spent: 0,
                budget: 200,
                remaining: 200,
            }
        );
        assert_eq!(
            status.cache,
            CacheStatus {
                entries: 0,
                max_entries: 10_000,
            }
        );

        // Calling quota_status on a fresh store must not write any rows.
        let quota_rows: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM quota", [], |row| row.get(0))
            .unwrap();
        assert_eq!(quota_rows, 0);
    }

    #[test]
    fn quota_status_reports_partial_exhausted_and_clamped_counters() {
        let store = temp_store();
        store.debit("search", 10, 10, "2026-11-01").unwrap();
        store.debit("non_search", 25, 100, "2026-11-01").unwrap();
        store.debit("transcript", 7, 200, "2026-11-01").unwrap();

        let limits = QuotaLimits {
            search_budget: 10,
            non_search_budget: 100,
            transcript_budget: 5, // lower than spent to verify clamping at 0
            transcript_enabled: true,
            max_entries: 500,
        };
        let status = store.quota_status("2026-11-01", limits).unwrap();
        assert_eq!(
            status.counters.search,
            CounterStatus {
                spent: 10,
                budget: 10,
                remaining: 0,
            }
        );
        assert_eq!(
            status.counters.non_search,
            CounterStatus {
                spent: 25,
                budget: 100,
                remaining: 75,
            }
        );
        assert_eq!(
            status.counters.transcript,
            TranscriptCounterStatus {
                enabled: true,
                spent: 7,
                budget: 5,
                remaining: 0,
            }
        );

        // Calling quota_status repeatedly never debits any counter.
        let second = store.quota_status("2026-11-01", limits).unwrap();
        assert_eq!(second, status);
    }

    #[test]
    fn quota_status_resets_counters_on_new_day() {
        let store = temp_store();
        store.debit("search", 12, 100, "2026-11-01").unwrap();
        store.debit("non_search", 40, 10_000, "2026-11-01").unwrap();
        store.debit("transcript", 5, 200, "2026-11-01").unwrap();

        let limits = default_limits(true, 10_000);
        let rolled = store.quota_status("2026-11-02", limits).unwrap();
        assert_eq!(rolled.quota_day, "2026-11-02");
        assert_eq!(rolled.counters.search.spent, 0);
        assert_eq!(rolled.counters.search.remaining, 100);
        assert_eq!(rolled.counters.non_search.spent, 0);
        assert_eq!(rolled.counters.non_search.remaining, 10_000);
        assert_eq!(rolled.counters.transcript.spent, 0);
        assert_eq!(rolled.counters.transcript.remaining, 200);
    }

    #[test]
    fn quota_status_tracks_cache_inserts_expiration_and_lru_eviction() {
        let store = temp_store();
        let limits = default_limits(false, 2);

        assert_eq!(
            store.quota_status("2026-11-01", limits).unwrap().cache,
            CacheStatus {
                entries: 0,
                max_entries: 2,
            }
        );

        // Insert two entries; overwriting an existing key keeps count at 2.
        store.put("a", "{}", 200, 100, 2).unwrap();
        store.put("b", "{}", 500, 101, 2).unwrap();
        store.put("b", "{\"v\":2}", 500, 102, 2).unwrap();
        assert_eq!(store.cache_count().unwrap(), 2);
        assert_eq!(
            store.quota_status("2026-11-01", limits).unwrap().cache,
            CacheStatus {
                entries: 2,
                max_entries: 2,
            }
        );

        // Expiring and reading "a" deletes it, reducing entries to 1.
        assert!(store.get_fresh("a", 200).unwrap().is_none());
        assert_eq!(
            store.quota_status("2026-11-01", limits).unwrap().cache,
            CacheStatus {
                entries: 1,
                max_entries: 2,
            }
        );

        // Adding two more entries triggers LRU eviction down to max_entries = 2.
        store.put("c", "{}", 600, 201, 2).unwrap();
        store.put("d", "{}", 700, 202, 2).unwrap();
        assert_eq!(
            store.quota_status("2026-11-01", limits).unwrap().cache,
            CacheStatus {
                entries: 2,
                max_entries: 2,
            }
        );
        // Oldest entry ("b", last_used=102) was evicted; "c" and "d" remain fresh.
        assert!(store.get_fresh("b", 205).unwrap().is_none());
        assert!(store.get_fresh("c", 205).unwrap().is_some());
        assert!(store.get_fresh("d", 205).unwrap().is_some());
    }
}
