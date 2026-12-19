use crate::error::ToolError;
use crate::store::Store;
use crate::transcript::model::{
    cache_key, parse_format, validate_video_id, Cue, Format, TranscriptOutput, TranscriptSlice,
};
use crate::transcript::parse::parse_timedtext;
use crate::transcript::render::{render, render_chunk};
use crate::transcript::select::{select_track, timedtext_url};
use serde_json::{json, Value};
use std::time::Instant;

/// Network seam so tests can run on fixtures. The live impl is `ReqwestTranscript`.
pub trait TranscriptHttp {
    fn player(&self, video_id: &str) -> Result<Value, ToolError>;
    fn timedtext(&self, url: &str) -> Result<String, ToolError>;
}

/// Cache-first transcript fetch. Cues are cached once per (video, lang);
/// the output format is applied on read, so text/srt/vtt share one live fetch.
#[allow(clippy::too_many_arguments)]
pub fn execute(
    store: &Store,
    http: &impl TranscriptHttp,
    video_id: &str,
    lang: Option<&str>,
    format: Option<&str>,
    bypass_cache: bool,
    slice: &TranscriptSlice,
    default_max_inline_chars: Option<usize>,
    ttl_seconds: i64,
    budget: i64,
    now: i64,
    today: &str,
    max_entries: i64,
    perf_sink: &mut Vec<crate::perf::PerfObservation>,
) -> Result<Value, ToolError> {
    validate_video_id(video_id)?;
    let format = parse_format(format)?;
    let start_cue_idx = validate_slice(slice)?;
    let key = cache_key(video_id, lang);
    let cached = if bypass_cache {
        None
    } else {
        let started = Instant::now();
        let body = store.get_fresh(&key, now)?;
        crate::perf::observe(
            perf_sink,
            "youtube_transcript",
            "cache_lookup",
            started,
            Some(body.is_some()),
            bypass_cache,
        );
        body
    };
    let (saved, cached_flag) = if let Some(body) = cached {
        tracing::debug!(
            video_id,
            lang,
            format = format.as_str(),
            bypass_cache,
            cache_hit = true,
            "transcript"
        );
        (
            serde_json::from_str(&body).map_err(|e| ToolError::Store(e.to_string()))?,
            true,
        )
    } else {
        // Only live fetches spend budget; cache hits are free. Debit before
        // the network call: a failed attempt still hits YouTube. `debit`
        // re-reads spent inside its transaction and returns
        // `QuotaExhausted` on exhaustion.
        store.debit("transcript", 1, budget, today)?;
        tracing::debug!(
            video_id,
            lang,
            format = format.as_str(),
            bypass_cache,
            cache_hit = false,
            counter = "transcript",
            "transcript"
        );
        let started = Instant::now();
        let player = match http.player(video_id) {
            Ok(v) => v,
            Err(e) => {
                crate::perf::observe(
                    perf_sink,
                    "youtube_transcript",
                    "transcript_player",
                    started,
                    Some(false),
                    bypass_cache,
                );
                return Err(e);
            }
        };
        crate::perf::observe(
            perf_sink,
            "youtube_transcript",
            "transcript_player",
            started,
            Some(false),
            bypass_cache,
        );
        let track = select_track(&player, lang)?;
        let url = timedtext_url(&track.base_url)?;
        let started = Instant::now();
        let body = match http.timedtext(&url) {
            Ok(v) => v,
            Err(e) => {
                crate::perf::observe(
                    perf_sink,
                    "youtube_transcript",
                    "transcript_timedtext",
                    started,
                    Some(false),
                    bypass_cache,
                );
                return Err(e);
            }
        };
        crate::perf::observe(
            perf_sink,
            "youtube_transcript",
            "transcript_timedtext",
            started,
            Some(false),
            bypass_cache,
        );
        let started = Instant::now();
        let cues = parse_timedtext(&body)?;
        crate::perf::observe(
            perf_sink,
            "youtube_transcript",
            "transcript_parse",
            started,
            Some(false),
            bypass_cache,
        );
        let saved = json!({
            "video_id": video_id,
            "language_code": track.language_code,
            "kind": track.kind,
            "cues": cues.iter().map(|cue| json!({
                "start_ms": cue.start_ms,
                "duration_ms": cue.duration_ms,
                "text": cue.text,
            })).collect::<Vec<_>>(),
        });
        // Errors above return early, so failures are never cached.
        let started = Instant::now();
        store.put(
            &key,
            &saved.to_string(),
            now + ttl_seconds,
            now,
            max_entries,
        )?;
        crate::perf::observe(
            perf_sink,
            "youtube_transcript",
            "cache_store",
            started,
            Some(false),
            bypass_cache,
        );
        (saved, false)
    };
    let started = Instant::now();
    let out = response(
        video_id,
        format,
        &saved,
        cached_flag,
        slice,
        start_cue_idx,
        default_max_inline_chars,
    )?;
    crate::perf::observe(
        perf_sink,
        "youtube_transcript",
        "transcript_render",
        started,
        Some(cached_flag),
        bypass_cache,
    );
    Ok(out)
}

fn validate_slice(slice: &TranscriptSlice) -> Result<usize, ToolError> {
    if let (Some(start), Some(end)) = (slice.start_ms, slice.end_ms) {
        if start >= end {
            return Err(ToolError::InvalidParam {
                name: "end_ms",
                reason: "must be greater than start_ms".to_string(),
            });
        }
    }
    if slice.max_chars == Some(0) {
        return Err(ToolError::InvalidParam {
            name: "max_chars",
            reason: "must be > 0".to_string(),
        });
    }
    match slice.cursor.as_deref() {
        None => Ok(0),
        Some(raw) => raw
            .strip_prefix("cue:")
            .and_then(|n| n.parse::<usize>().ok())
            .ok_or_else(|| ToolError::InvalidParam {
                name: "cursor",
                reason: "expected cue:<index>".to_string(),
            }),
    }
}

fn response(
    video_id: &str,
    format: Format,
    saved: &Value,
    cached: bool,
    slice: &TranscriptSlice,
    start_cue_idx: usize,
    default_max_inline_chars: Option<usize>,
) -> Result<Value, ToolError> {
    let all_cues = read_cues(saved.get("cues"))?;
    let total_cue_count = all_cues.len();
    let duration_ms = all_cues
        .iter()
        .map(|c| c.start_ms.saturating_add(c.duration_ms))
        .max();

    let windowed: Vec<Cue> = all_cues
        .into_iter()
        .filter(|cue| {
            let after_start = slice
                .start_ms
                .is_none_or(|s| cue.start_ms.saturating_add(cue.duration_ms) > s);
            let before_end = slice.end_ms.is_none_or(|e| cue.start_ms < e);
            after_start && before_end
        })
        .collect();

    if start_cue_idx > windowed.len() {
        return Err(ToolError::InvalidParam {
            name: "cursor",
            reason: "cursor out of range".to_string(),
        });
    }

    let cap = slice.max_chars.or(default_max_inline_chars);
    // Uncapped first page: `render_chunk` renders the whole window once,
    // so reuse it for `total_char_count` instead of rendering twice.
    // Capped/cursor calls keep the two-step path: `total_char_count` must
    // reflect the whole window, not just the emitted chunk.
    let (rendered, cue_count, next_idx) = render_chunk(format, &windowed, start_cue_idx, cap);
    let total_char_count = if cap.is_none() && start_cue_idx == 0 {
        rendered.chars().count()
    } else {
        render(format, &windowed).chars().count()
    };
    let char_count = rendered.chars().count();
    let truncated = next_idx < windowed.len();
    let next_cursor = if truncated {
        Some(format!("cue:{next_idx}"))
    } else {
        None
    };

    let (text, body) = match format {
        Format::Text => (Some(rendered), None),
        Format::Srt | Format::Vtt => (None, Some(rendered)),
    };
    let out = TranscriptOutput {
        video_id: video_id.to_string(),
        language_code: saved["language_code"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        kind: saved["kind"].as_str().map(str::to_string),
        format: format.as_str().to_string(),
        cached,
        char_count,
        total_char_count,
        cue_count,
        total_cue_count,
        duration_ms,
        truncated,
        next_cursor,
        text,
        body,
    };
    serde_json::to_value(out).map_err(|e| ToolError::Store(e.to_string()))
}

fn read_cues(value: Option<&Value>) -> Result<Vec<Cue>, ToolError> {
    let rows = value
        .and_then(Value::as_array)
        .ok_or(ToolError::EmptyTranscript)?;
    let mut cues = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        // A malformed cached row means the cache is corrupt: surface it, don't drop it.
        let bad =
            |field: &str| ToolError::Store(format!("cached cue {i} missing or invalid {field}"));
        cues.push(Cue {
            start_ms: row
                .get("start_ms")
                .and_then(Value::as_u64)
                .ok_or_else(|| bad("start_ms"))?,
            duration_ms: row
                .get("duration_ms")
                .and_then(Value::as_u64)
                .ok_or_else(|| bad("duration_ms"))?,
            text: row
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| bad("text"))?
                .to_string(),
        });
    }
    if cues.is_empty() {
        return Err(ToolError::EmptyTranscript);
    }
    Ok(cues)
}

pub const ANDROID_CLIENT_VERSION: &str = "21.03.36";
// Public InnerTube key embedded in the YouTube Android app, not a user secret.
const INNERTUBE_API_KEY: &str = "AIzaSyAO_FJ2SlqU8Q4STEHLGCilw_Y9_11qcW8";
const ANDROID_USER_AGENT: &str =
    "com.google.android.youtube/21.03.36 (Linux; U; Android 16; en_US) gzip";

/// Live client. Not exercised by `cargo test`.
pub struct ReqwestTranscript {
    client: reqwest::blocking::Client,
}

impl ReqwestTranscript {
    pub fn new() -> Self {
        let client = reqwest::blocking::Client::builder()
            .user_agent(ANDROID_USER_AGENT)
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("reqwest client");
        Self { client }
    }
}

/// `reqwest::blocking::Client` panics if built or dropped on an async worker
/// thread, so async callers (main) must build it here. Mirrors `youtube::build_http`.
pub async fn build_transcript_http() -> Result<ReqwestTranscript, ToolError> {
    tokio::task::spawn_blocking(ReqwestTranscript::new)
        .await
        .map_err(|e| ToolError::Http(format!("transcript client build task failed: {e}")))
}

impl Default for ReqwestTranscript {
    fn default() -> Self {
        Self::new()
    }
}

impl TranscriptHttp for ReqwestTranscript {
    fn player(&self, video_id: &str) -> Result<Value, ToolError> {
        // Never log or echo `url`; error strings below omit it.
        let url = format!(
            "https://www.youtube.com/youtubei/v1/player?key={INNERTUBE_API_KEY}&prettyPrint=false"
        );
        let body = json!({
            "context": {
                "client": {
                    "clientName": "ANDROID",
                    "clientVersion": ANDROID_CLIENT_VERSION,
                    "androidSdkVersion": 36,
                    "hl": "en",
                    "gl": "US"
                }
            },
            "videoId": video_id
        });
        let response = self
            .client
            .post(url)
            .json(&body)
            .send()
            .map_err(|err| ToolError::Http(err.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(ToolError::Http(format!("player HTTP {}", status.as_u16())));
        }
        response
            .json()
            .map_err(|err| ToolError::Http(err.without_url().to_string()))
    }

    fn timedtext(&self, url: &str) -> Result<String, ToolError> {
        let response = self
            .client
            .get(url)
            .send()
            .map_err(|err| ToolError::Http(err.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(ToolError::Http(format!(
                "timedtext HTTP {}",
                status.as_u16()
            )));
        }
        response
            .text()
            .map_err(|err| ToolError::Http(err.without_url().to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ToolError;
    use crate::store::Store;
    use crate::transcript::model::cache_key;
    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const ONE_DAY: i64 = 86_400;
    const THIRTY_DAYS: i64 = 2_592_000;

    fn test_limits() -> crate::store::QuotaLimits {
        crate::store::QuotaLimits {
            search_budget: 100,
            non_search_budget: 10_000,
            transcript_budget: 200,
            transcript_enabled: true,
            max_entries: 10_000,
        }
    }

    struct FakeHttp {
        calls: AtomicUsize,
    }

    impl TranscriptHttp for FakeHttp {
        fn player(&self, video_id: &str) -> Result<Value, ToolError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(video_id, "abcdefghijk");
            Ok(serde_json::from_str(include_str!(
                "../../fixtures/youtube/transcript.player.ok.json"
            ))
            .unwrap())
        }

        fn timedtext(&self, url: &str) -> Result<String, ToolError> {
            assert!(url.contains("fmt=json3"));
            assert!(!url.contains("fmt=srv3"));
            Ok(include_str!("../../fixtures/youtube/transcript.timed.json").to_string())
        }
    }

    /// Returns distinct fixture-derived captions per call so tests can prove
    /// a `bypass_cache: true` refresh rewrites the cached SQLite row.
    struct RefreshingHttp {
        calls: AtomicUsize,
    }

    impl TranscriptHttp for RefreshingHttp {
        fn player(&self, video_id: &str) -> Result<Value, ToolError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(video_id, "abcdefghijk");
            Ok(serde_json::from_str(include_str!(
                "../../fixtures/youtube/transcript.player.ok.json"
            ))
            .unwrap())
        }

        fn timedtext(&self, _url: &str) -> Result<String, ToolError> {
            let base = include_str!("../../fixtures/youtube/transcript.timed.json");
            let call = self.calls.load(Ordering::SeqCst);
            if call == 1 {
                Ok(base.to_string())
            } else {
                Ok(base.replace("hello ", &format!("updated-{call} ")))
            }
        }
    }

    fn store() -> Store {
        let path = std::env::temp_dir().join(format!(
            "yt-transcript-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        Store::open(&path, 2048).unwrap()
    }

    #[test]
    fn uncapped_first_page_reports_total_as_full_render() {
        let store = store();
        let http = FakeHttp {
            calls: AtomicUsize::new(0),
        };
        let out = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            1_000,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        let text = out["text"].as_str().unwrap();
        assert_eq!(out["total_char_count"], text.chars().count());
        assert_eq!(out["char_count"], text.chars().count());
        assert_eq!(out["truncated"], false);
    }

    #[test]
    fn second_call_for_the_other_format_does_not_fetch_again() {
        let store = store();
        let http = FakeHttp {
            calls: AtomicUsize::new(0),
        };
        let first = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            1_000,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        let second = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("srt"),
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            1_100,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(first["format"], "text");
        assert_eq!(first["text"], "hello world\nsecond line\n");
        assert_eq!(first["cached"], false);
        assert_eq!(first["char_count"], 24);
        assert_eq!(first["total_char_count"], 24);
        assert_eq!(first["cue_count"], 2);
        assert_eq!(first["total_cue_count"], 2);
        assert_eq!(first["duration_ms"], 8000);
        assert_eq!(first["truncated"], false);
        assert!(first.get("next_cursor").is_none());
        assert_eq!(second["format"], "srt");
        assert!(second["body"].as_str().unwrap().contains("00:00:01,200"));
        assert_eq!(second["cached"], true);
        assert_eq!(http.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            store
                .quota_status("2026-11-01", test_limits())
                .unwrap()
                .counters
                .transcript
                .spent,
            1
        );
        // One debit leaves exactly 199 of the 200 budget.
        store.debit("transcript", 199, 200, "2026-11-01").unwrap();
        assert!(store.debit("transcript", 1, 200, "2026-11-01").is_err());
    }

    #[test]
    fn cached_transcript_stays_fresh_past_24h_and_expires_at_30_day_boundary() {
        let store = store();
        let http = FakeHttp {
            calls: AtomicUsize::new(0),
        };
        let t0 = 1_000;

        // Initial live fetch caches for 30 days and debits 1.
        let initial = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            t0,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(initial["cached"], false);
        assert_eq!(http.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            store
                .quota_status("2026-11-01", test_limits())
                .unwrap()
                .counters
                .transcript
                .spent,
            1
        );

        // Past 24 hours: still a cache hit, zero debit.
        let past_24h = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            t0 + ONE_DAY + 1,
            "2026-11-02",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(past_24h["cached"], true);
        assert_eq!(http.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            store
                .quota_status("2026-11-02", test_limits())
                .unwrap()
                .counters
                .transcript
                .spent,
            0
        );

        // At +29 days: still fresh, zero debit.
        let day_29 = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            t0 + 29 * ONE_DAY,
            "2026-11-30",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(day_29["cached"], true);
        assert_eq!(http.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            store
                .quota_status("2026-11-30", test_limits())
                .unwrap()
                .counters
                .transcript
                .spent,
            0
        );

        // One second before the 30-day boundary: still fresh.
        let just_before_expiry = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            t0 + THIRTY_DAYS - 1,
            "2026-12-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(just_before_expiry["cached"], true);
        assert_eq!(http.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            store
                .quota_status("2026-12-01", test_limits())
                .unwrap()
                .counters
                .transcript
                .spent,
            0
        );

        // At the exact 30-day boundary (expires_at <= now): expires and re-fetches.
        let at_expiry = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            t0 + THIRTY_DAYS,
            "2026-12-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(at_expiry["cached"], false);
        assert_eq!(http.calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            store
                .quota_status("2026-12-01", test_limits())
                .unwrap()
                .counters
                .transcript
                .spent,
            1
        );
    }

    #[test]
    fn bypass_cache_ignores_fresh_entry_debits_counter_and_rewrites_row() {
        let store = store();
        let http = RefreshingHttp {
            calls: AtomicUsize::new(0),
        };
        let t0 = 1_000;
        let t_refresh = t0 + 5 * ONE_DAY;

        let first = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            t0,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(first["cached"], false);
        assert_eq!(first["text"], "hello world\nsecond line\n");
        assert_eq!(http.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            store
                .quota_status("2026-11-01", test_limits())
                .unwrap()
                .counters
                .transcript
                .spent,
            1
        );

        // Fresh entry exists, but bypass_cache: true fetches live, debits the
        // local transcript counter, and rewrites the cached row + expiry.
        let refreshed = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            true,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            t_refresh,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(refreshed["cached"], false);
        assert_eq!(refreshed["text"], "updated-2 world\nsecond line\n");
        assert_eq!(http.calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            store
                .quota_status("2026-11-01", test_limits())
                .unwrap()
                .counters
                .transcript
                .spent,
            2
        );

        // Subsequent normal call past the original expiry still hits the rewritten row.
        let after_rewrite = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            t0 + THIRTY_DAYS,
            "2026-12-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(after_rewrite["cached"], true);
        assert_eq!(after_rewrite["text"], "updated-2 world\nsecond line\n");
        assert_eq!(http.calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            store
                .quota_status("2026-12-01", test_limits())
                .unwrap()
                .counters
                .transcript
                .spent,
            0
        );

        // And the rewritten row expires at its own 30-day boundary.
        let after_rewritten_expiry = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            t_refresh + THIRTY_DAYS,
            "2026-12-06",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(after_rewritten_expiry["cached"], false);
        assert_eq!(
            after_rewritten_expiry["text"],
            "updated-3 world\nsecond line\n"
        );
        assert_eq!(http.calls.load(Ordering::SeqCst), 3);
        assert_eq!(
            store
                .quota_status("2026-12-06", test_limits())
                .unwrap()
                .counters
                .transcript
                .spent,
            1
        );
    }

    #[test]
    fn browser_token_error_is_not_cached() {
        let store = store();
        let err = execute(
            &store,
            &TokenHttp,
            "abcdefghijk",
            None,
            None,
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            200,
            1_000,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(matches!(err, ToolError::BrowserTokenRequired));
        let key = cache_key("abcdefghijk", None);
        assert!(store.get_fresh(&key, 1_000).unwrap().is_none());
    }

    #[test]
    fn exhausted_budget_returns_quota_error_without_calling_youtube() {
        let store = store();
        let http = FakeHttp {
            calls: AtomicUsize::new(0),
        };
        let err = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            None,
            false,
            &TranscriptSlice::default(),
            None,
            THIRTY_DAYS,
            0,
            1_000,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(matches!(err, ToolError::QuotaExhausted { .. }));
        assert_eq!(http.calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn max_chars_paginates_via_cursor_with_zero_extra_quota() {
        let store = store();
        let http = FakeHttp {
            calls: AtomicUsize::new(0),
        };
        let page1 = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice {
                max_chars: Some(12),
                ..Default::default()
            },
            None,
            THIRTY_DAYS,
            200,
            1_000,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(page1["cached"], false);
        assert_eq!(page1["text"], "hello world\n");
        assert_eq!(page1["char_count"], 12);
        assert_eq!(page1["total_char_count"], 24);
        assert_eq!(page1["cue_count"], 1);
        assert_eq!(page1["total_cue_count"], 2);
        assert_eq!(page1["truncated"], true);
        assert_eq!(page1["next_cursor"], "cue:1");

        let page2 = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice {
                max_chars: Some(12),
                cursor: Some("cue:1".to_string()),
                ..Default::default()
            },
            None,
            THIRTY_DAYS,
            200,
            1_001,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(page2["cached"], true);
        assert_eq!(page2["text"], "second line\n");
        assert_eq!(page2["cue_count"], 1);
        assert_eq!(page2["total_cue_count"], 2);
        assert_eq!(page2["truncated"], false);
        assert!(page2.get("next_cursor").is_none());
        assert_eq!(http.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            store
                .quota_status("2026-11-01", test_limits())
                .unwrap()
                .counters
                .transcript
                .spent,
            1
        );
    }

    #[test]
    fn start_ms_end_ms_filters_cues_and_global_cap_can_be_overridden() {
        let store = store();
        let http = FakeHttp {
            calls: AtomicUsize::new(0),
        };
        let windowed = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice {
                start_ms: Some(5_000),
                end_ms: Some(8_000),
                ..Default::default()
            },
            Some(12),
            THIRTY_DAYS,
            200,
            1_000,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(windowed["text"], "second line\n");
        assert_eq!(windowed["cue_count"], 1);
        assert_eq!(windowed["total_cue_count"], 2);
        assert_eq!(windowed["truncated"], false);

        // Global cap applies when max_chars is omitted, and explicit max_chars overrides it.
        let capped = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice::default(),
            Some(12),
            THIRTY_DAYS,
            200,
            1_001,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(capped["truncated"], true);
        assert_eq!(capped["next_cursor"], "cue:1");

        let uncapped = execute(
            &store,
            &http,
            "abcdefghijk",
            None,
            Some("text"),
            false,
            &TranscriptSlice {
                max_chars: Some(100),
                ..Default::default()
            },
            Some(12),
            THIRTY_DAYS,
            200,
            1_002,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(uncapped["truncated"], false);
        assert_eq!(uncapped["cue_count"], 2);
        assert_eq!(http.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn invalid_slice_args_fail_before_quota_or_http() {
        let store = store();
        let http = FakeHttp {
            calls: AtomicUsize::new(0),
        };
        for bad in [
            TranscriptSlice {
                start_ms: Some(1000),
                end_ms: Some(1000),
                ..Default::default()
            },
            TranscriptSlice {
                max_chars: Some(0),
                ..Default::default()
            },
            TranscriptSlice {
                cursor: Some("bad".into()),
                ..Default::default()
            },
        ] {
            let err = execute(
                &store,
                &http,
                "abcdefghijk",
                None,
                None,
                false,
                &bad,
                None,
                THIRTY_DAYS,
                200,
                1_000,
                "2026-11-01",
                10_000,
                &mut Vec::new(),
            )
            .unwrap_err();
            assert!(matches!(err, ToolError::InvalidParam { .. }), "{err:?}");
        }
        assert_eq!(http.calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            store
                .quota_status("2026-11-01", test_limits())
                .unwrap()
                .counters
                .transcript
                .spent,
            0
        );
    }

    #[test]
    fn corrupt_cached_cue_is_a_store_error() {
        let rows = serde_json::json!([{"start_ms": 0, "duration_ms": 10}]);
        let err = read_cues(Some(&rows)).unwrap_err();
        assert!(matches!(err, ToolError::Store(_)));
    }

    struct TokenHttp;

    impl TranscriptHttp for TokenHttp {
        fn player(&self, _video_id: &str) -> Result<Value, ToolError> {
            Ok(serde_json::from_str(include_str!(
                "../../fixtures/youtube/transcript.player.token.json"
            ))
            .unwrap())
        }

        fn timedtext(&self, _url: &str) -> Result<String, ToolError> {
            panic!("timedtext must not be called when a browser token is required");
        }
    }
}
