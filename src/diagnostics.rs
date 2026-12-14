//! Zero-quota local diagnostics and optimization recommendations.

use schemars::JsonSchema;
use serde::Serialize;

use crate::store::{QuotaStatus, StoredMetrics, LARGE_PAYLOAD_THRESHOLD_BYTES};

/// Aggregate call, cache, and payload-size telemetry for one MCP tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ToolMetric {
    pub tool: String,
    pub calls: i64,
    pub cache_hits: i64,
    pub cache_misses: i64,
    /// Percentage of cache-eligible calls that hit SQLite cache (`0`–`100`), when available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_hit_rate_pct: Option<u32>,
    pub bypass_cache_calls: i64,
    pub avg_response_bytes: i64,
    pub max_response_bytes: i64,
    pub large_response_calls: i64,
}

/// Aggregate error/refusal count for a `(tool, error_kind)` pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ErrorMetric {
    pub tool: String,
    pub error_kind: String,
    pub count: i64,
}

/// Actionable optimization recommendation derived from local SQLite metrics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Recommendation {
    /// `"warn"` or `"info"`.
    pub severity: String,
    /// `"quota"`, `"payload"`, `"cache"`, `"errors"`, or `"config"`.
    pub category: String,
    pub title: String,
    pub evidence: String,
    pub remediation: String,
}

/// Structured output returned by `youtube_diagnostics` and `youtube://diagnostics`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct DiagnosticsReport {
    pub quota_day: String,
    pub quota: QuotaStatus,
    pub cache_evictions: i64,
    pub large_payload_threshold_bytes: usize,
    pub tools: Vec<ToolMetric>,
    pub errors: Vec<ErrorMetric>,
    pub recommendations: Vec<Recommendation>,
}

/// Build a deterministic diagnostics report and actionable recommendations from
/// local SQLite quota status and aggregate metrics.
pub fn build_diagnostics_report(
    quota: QuotaStatus,
    metrics: StoredMetrics,
    transcript_max_inline_chars: Option<usize>,
) -> DiagnosticsReport {
    let tools: Vec<ToolMetric> = metrics
        .tools
        .into_iter()
        .map(|t| {
            let cache_total = t.cache_hits + t.cache_misses;
            let cache_hit_rate_pct = if cache_total > 0 {
                Some(((t.cache_hits * 100) / cache_total) as u32)
            } else {
                None
            };
            let avg_response_bytes = if t.calls > 0 {
                t.total_response_bytes / t.calls
            } else {
                0
            };
            ToolMetric {
                tool: t.tool,
                calls: t.calls,
                cache_hits: t.cache_hits,
                cache_misses: t.cache_misses,
                cache_hit_rate_pct,
                bypass_cache_calls: t.bypass_cache_calls,
                avg_response_bytes,
                max_response_bytes: t.max_response_bytes,
                large_response_calls: t.large_response_calls,
            }
        })
        .collect();

    let errors: Vec<ErrorMetric> = metrics
        .errors
        .into_iter()
        .map(|e| ErrorMetric {
            tool: e.tool,
            error_kind: e.error_kind,
            count: e.count,
        })
        .collect();

    let mut recommendations = Vec::new();
    collect_quota_recommendations(&quota, &mut recommendations);
    collect_cache_recommendations(&quota, metrics.cache_evictions, &mut recommendations);
    collect_payload_and_bypass_recommendations(
        &tools,
        transcript_max_inline_chars,
        &mut recommendations,
    );
    collect_error_recommendations(&errors, &mut recommendations);

    DiagnosticsReport {
        quota_day: quota.quota_day.clone(),
        quota,
        cache_evictions: metrics.cache_evictions,
        large_payload_threshold_bytes: LARGE_PAYLOAD_THRESHOLD_BYTES,
        tools,
        errors,
        recommendations,
    }
}

fn pct(part: i64, whole: i64) -> i64 {
    if whole <= 0 {
        0
    } else {
        (part * 100) / whole
    }
}

fn collect_quota_recommendations(quota: &QuotaStatus, out: &mut Vec<Recommendation>) {
    let search = &quota.counters.search;
    if search.budget > 0 && pct(search.spent, search.budget) >= 70 {
        out.push(Recommendation {
            severity: "warn".into(),
            category: "quota".into(),
            title: "High daily search quota usage".into(),
            evidence: format!(
                "search spent {}/{} ({}%)",
                search.spent,
                search.budget,
                pct(search.spent, search.budget)
            ),
            remediation: "Prefer youtube_channel_recent (with for_handle/channel_id) or ID lookups instead of youtube_search.".into(),
        });
    }

    let tr = &quota.counters.transcript;
    if tr.enabled && tr.budget > 0 && pct(tr.spent, tr.budget) >= 70 {
        out.push(Recommendation {
            severity: "warn".into(),
            category: "config".into(),
            title: "High daily transcript budget usage".into(),
            evidence: format!(
                "transcript spent {}/{} ({}%)",
                tr.spent,
                tr.budget,
                pct(tr.spent, tr.budget)
            ),
            remediation: "Raise transcript_budget in <cache_dir>/config.toml (or YOUTUBE_TRANSCRIPT_BUDGET) and rely on the 30-day cache.".into(),
        });
    }
}

fn collect_cache_recommendations(
    quota: &QuotaStatus,
    cache_evictions: i64,
    out: &mut Vec<Recommendation>,
) {
    let occ_pct = pct(quota.cache.entries, quota.cache.max_entries);
    if cache_evictions > 0 || (quota.cache.max_entries > 0 && occ_pct >= 85) {
        out.push(Recommendation {
            severity: if cache_evictions > 0 { "warn" } else { "info" }.into(),
            category: "cache".into(),
            title: "SQLite cache approaching or exceeding capacity".into(),
            evidence: format!(
                "cache entries {}/{} ({}%), total LRU evictions={}",
                quota.cache.entries, quota.cache.max_entries, occ_pct, cache_evictions
            ),
            remediation: "Increase max_entries in <cache_dir>/config.toml (or ~/.config/yt-rust-mcp/config.toml) to retain more cached responses.".into(),
        });
    }
}

fn collect_payload_and_bypass_recommendations(
    tools: &[ToolMetric],
    transcript_max_inline_chars: Option<usize>,
    out: &mut Vec<Recommendation>,
) {
    for t in tools {
        if t.large_response_calls > 0
            || t.avg_response_bytes >= LARGE_PAYLOAD_THRESHOLD_BYTES as i64
        {
            let remediation = match t.tool.as_str() {
                "youtube_channel_recent" => {
                    "Keep include_description omitted/false and lower max_results (or pass published_after) when full descriptions or 50-item slices are not needed.".into()
                }
                "youtube_transcript" => {
                    if transcript_max_inline_chars.is_none() {
                        "Use max_chars/cursor or start_ms/end_ms to slice cached cues, or set transcript_max_inline_chars in config.toml for smaller-context clients.".into()
                    } else {
                        "Use start_ms/end_ms or smaller max_chars/cursor chunks when reading long videos.".into()
                    }
                }
                _ => {
                    "Pass compact: true (or a narrower part like contentDetails,statistics) to drop duplicate localized descriptions and extra thumbnails.".into()
                }
            };
            out.push(Recommendation {
                severity: "info".into(),
                category: "payload".into(),
                title: format!("Large payloads observed on {}", t.tool),
                evidence: format!(
                    "avg_response_bytes={}, max_response_bytes={}, large_response_calls={}",
                    t.avg_response_bytes, t.max_response_bytes, t.large_response_calls
                ),
                remediation,
            });
        }

        if t.bypass_cache_calls >= 3 && pct(t.bypass_cache_calls, t.calls) >= 30 {
            out.push(Recommendation {
                severity: "warn".into(),
                category: "cache".into(),
                title: format!("Frequent bypass_cache usage on {}", t.tool),
                evidence: format!(
                    "bypass_cache_calls={}/{} ({}%)",
                    t.bypass_cache_calls,
                    t.calls,
                    pct(t.bypass_cache_calls, t.calls)
                ),
                remediation: "Omit bypass_cache unless a live refresh is explicitly required so cached reads cost 0 quota.".into(),
            });
        }
    }
}

fn collect_error_recommendations(errors: &[ErrorMetric], out: &mut Vec<Recommendation>) {
    for e in errors {
        if e.count >= 2 {
            out.push(Recommendation {
                severity: "info".into(),
                category: "errors".into(),
                title: format!("Repeated {} errors on {}", e.error_kind, e.tool),
                evidence: format!("count={}", e.count),
                remediation: "Review tool input schemas and parameter descriptions (snake_case args, valid selectors, no auth-only or paging params on youtube_videos_list).".into(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{
        CacheStatus, CounterStatus, CountersStatus, ErrorMetricRaw, QuotaStatus, ToolMetricRaw,
        TranscriptCounterStatus,
    };

    fn sample_quota() -> QuotaStatus {
        QuotaStatus {
            quota_day: "2026-12-14".into(),
            counters: CountersStatus {
                search: CounterStatus {
                    spent: 1,
                    budget: 100,
                    remaining: 99,
                },
                non_search: CounterStatus {
                    spent: 5,
                    budget: 10_000,
                    remaining: 9_995,
                },
                transcript: TranscriptCounterStatus {
                    enabled: true,
                    spent: 1,
                    budget: 200,
                    remaining: 199,
                },
            },
            cache: CacheStatus {
                entries: 10,
                max_entries: 10_000,
            },
        }
    }

    #[test]
    fn healthy_baseline_produces_no_recommendations() {
        let report = build_diagnostics_report(sample_quota(), StoredMetrics::default(), None);
        assert!(report.recommendations.is_empty());
        assert_eq!(report.cache_evictions, 0);
        assert_eq!(
            report.large_payload_threshold_bytes,
            LARGE_PAYLOAD_THRESHOLD_BYTES
        );
    }

    #[test]
    fn emits_recommendations_for_quota_payloads_cache_bypass_and_errors() {
        let mut quota = sample_quota();
        quota.counters.search.spent = 80;
        quota.counters.transcript.spent = 150;
        quota.cache.entries = 9_000;

        let metrics = StoredMetrics {
            tools: vec![
                ToolMetricRaw {
                    tool: "youtube_videos_list".into(),
                    calls: 4,
                    cache_hits: 1,
                    cache_misses: 3,
                    bypass_cache_calls: 3,
                    total_response_bytes: 80_000,
                    max_response_bytes: 40_000,
                    large_response_calls: 1,
                },
                ToolMetricRaw {
                    tool: "youtube_transcript".into(),
                    calls: 1,
                    cache_hits: 0,
                    cache_misses: 1,
                    bypass_cache_calls: 0,
                    total_response_bytes: 50_000,
                    max_response_bytes: 50_000,
                    large_response_calls: 1,
                },
            ],
            errors: vec![ErrorMetricRaw {
                tool: "youtube_search".into(),
                error_kind: "auth_only_param".into(),
                count: 2,
            }],
            cache_evictions: 3,
        };

        let report = build_diagnostics_report(quota, metrics, None);
        let categories: Vec<&str> = report
            .recommendations
            .iter()
            .map(|r| r.category.as_str())
            .collect();
        assert!(categories.contains(&"quota"));
        assert!(categories.contains(&"config"));
        assert!(categories.contains(&"cache"));
        assert!(categories.contains(&"payload"));
        assert!(categories.contains(&"errors"));
        assert_eq!(report.tools[0].cache_hit_rate_pct, Some(25));
        assert!(report
            .recommendations
            .iter()
            .any(|r| r.remediation.contains("compact: true")));
        assert!(report
            .recommendations
            .iter()
            .any(|r| r.remediation.contains("transcript_max_inline_chars")));
    }

    #[test]
    fn compact_channel_recent_below_large_threshold_emits_no_payload_warning() {
        let metrics = StoredMetrics {
            tools: vec![ToolMetricRaw {
                tool: "youtube_channel_recent".into(),
                calls: 1,
                cache_hits: 0,
                cache_misses: 1,
                bypass_cache_calls: 0,
                total_response_bytes: 18_000,
                max_response_bytes: 18_000,
                large_response_calls: 0,
            }],
            errors: Vec::new(),
            cache_evictions: 0,
        };
        let report = build_diagnostics_report(sample_quota(), metrics, None);
        assert!(report.recommendations.is_empty());

        let large_metrics = StoredMetrics {
            tools: vec![ToolMetricRaw {
                tool: "youtube_channel_recent".into(),
                calls: 1,
                cache_hits: 0,
                cache_misses: 1,
                bypass_cache_calls: 0,
                total_response_bytes: LARGE_PAYLOAD_THRESHOLD_BYTES as i64,
                max_response_bytes: LARGE_PAYLOAD_THRESHOLD_BYTES as i64,
                large_response_calls: 1,
            }],
            errors: Vec::new(),
            cache_evictions: 0,
        };
        let large_report = build_diagnostics_report(sample_quota(), large_metrics, None);
        assert_eq!(large_report.recommendations.len(), 1);
        assert_eq!(large_report.recommendations[0].category, "payload");
        assert!(large_report.recommendations[0]
            .remediation
            .contains("lower max_results"));
    }
}
