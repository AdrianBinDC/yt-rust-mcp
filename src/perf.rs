use std::time::Instant;

/// One timed phase, logged immediately by `observe` and persisted in
/// batch by `Store::record_perf_batch` once the tool call returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerfObservation {
    pub tool: &'static str,
    pub phase: &'static str,
    pub duration_ms: u64,
}

/// Histogram bucket upper bounds (ms), ascending. Durations above the last
/// bound fall in bucket `ABOVE_TOP_BUCKET_MS` (-1 sentinel).
pub const BUCKETS_MS: &[u64] = &[1, 5, 10, 25, 50, 100, 250, 500, 1000, 2500, 5000, 10000];
pub const ABOVE_TOP_BUCKET_MS: i64 = -1;

/// `warn!` (visible under default `warn` filter) when a phase exceeds this; all
/// perf lines are `debug!` otherwise. Local phases (SQLite/parse/render/lock)
/// are expected to be fast, so their bar is lower.
pub fn slow_threshold_ms(phase: &str) -> u64 {
    match phase {
        "total" => 1_000,
        "http" | "transcript_player" | "transcript_timedtext" => 2_000,
        _ => 50, // cache_lookup, cache_store, parse, store_lock, transcript_parse,
                 // transcript_render, channel_resolve, playlist_page, video_details
    }
}

/// First bucket whose upper bound is >= `duration_ms`, else the -1 sentinel.
pub fn bucket_for(duration_ms: u64) -> i64 {
    BUCKETS_MS
        .iter()
        .copied()
        .find(|b| duration_ms <= *b)
        .map(|b| i64::try_from(b).unwrap_or(i64::MAX))
        .unwrap_or(ABOVE_TOP_BUCKET_MS)
}

pub fn elapsed_ms(start: Instant) -> u64 {
    start.elapsed().as_millis().try_into().unwrap_or(u64::MAX)
}

/// Emit one perf observation: one `debug!`/`warn!` line (message `"perf"`,
/// fields `event="perf"`, `tool`, `phase`, `duration_ms`, plus `cached` and
/// `bypass_cache`) and push a `PerfObservation` onto `sink` for batched
/// persistence via `Store::record_perf_batch` (flush errors are swallowed
/// at the call site: telemetry never fails a tool call). `warn!` iff
/// `duration_ms > slow_threshold_ms(phase)`.
pub fn observe(
    sink: &mut Vec<PerfObservation>,
    tool: &'static str,
    phase: &'static str,
    started: Instant,
    cached: Option<bool>,
    bypass_cache: bool,
) {
    let duration_ms = elapsed_ms(started);
    if duration_ms > slow_threshold_ms(phase) {
        tracing::warn!(
            event = "perf",
            tool,
            phase,
            duration_ms,
            cached,
            bypass_cache,
            "perf"
        );
    } else {
        tracing::debug!(
            event = "perf",
            tool,
            phase,
            duration_ms,
            cached,
            bypass_cache,
            "perf"
        );
    }
    sink.push(PerfObservation {
        tool,
        phase,
        duration_ms,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_for_boundaries() {
        assert_eq!(bucket_for(0), 1);
        assert_eq!(bucket_for(1), 1);
        assert_eq!(bucket_for(2), 5);
        assert_eq!(bucket_for(50), 50);
        assert_eq!(bucket_for(51), 100);
        assert_eq!(bucket_for(10_000), 10_000);
        assert_eq!(bucket_for(10_001), -1);
    }

    #[test]
    fn slow_threshold_ms_by_phase() {
        assert_eq!(slow_threshold_ms("total"), 1_000);
        assert_eq!(slow_threshold_ms("http"), 2_000);
        assert_eq!(slow_threshold_ms("transcript_player"), 2_000);
        assert_eq!(slow_threshold_ms("transcript_timedtext"), 2_000);
        assert_eq!(slow_threshold_ms("cache_lookup"), 50);
        assert_eq!(slow_threshold_ms("unknown_phase"), 50);
    }

    #[test]
    fn elapsed_ms_is_non_negative() {
        assert!(elapsed_ms(Instant::now()) < 60_000);
    }

    #[test]
    fn observe_pushes_one_observation_to_sink() {
        let mut sink = Vec::new();
        observe(
            &mut sink,
            "youtube_search",
            "cache_lookup",
            Instant::now(),
            Some(true),
            false,
        );
        assert_eq!(sink.len(), 1);
        assert_eq!(sink[0].tool, "youtube_search");
        assert_eq!(sink[0].phase, "cache_lookup");
    }
}
