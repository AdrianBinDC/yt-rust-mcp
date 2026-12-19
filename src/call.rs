use crate::config::TtlSeconds;
use crate::error::ToolError;
use crate::store::Store;
use crate::youtube::{cache_key, ttl_seconds, CallRequest, Method, YoutubeHttp};
use serde_json::{json, Value};
use std::time::Instant;

#[allow(clippy::too_many_arguments)]
pub fn execute(
    store: &Store,
    http: &impl YoutubeHttp,
    request: CallRequest,
    ttl: &TtlSeconds,
    search_budget: i64,
    non_search_budget: i64,
    now: i64,
    today: &str,
    max_entries: i64,
    perf_sink: &mut Vec<crate::perf::PerfObservation>,
) -> Result<Value, ToolError> {
    let mut page_query = request.query.clone();
    let mut merged_items = Vec::new();
    let mut merged_body = None;
    let mut carry_token = page_query.get("pageToken").cloned();
    let mut all_cached = true;
    let ttl_for_method = ttl_seconds(request.method, ttl);
    let budget = if request.method == Method::Search {
        search_budget
    } else {
        non_search_budget
    };

    for page in 0..request.max_pages {
        if page > 0 {
            let Some(token) = carry_token.clone() else {
                break;
            };
            page_query.insert("pageToken".to_string(), token);
        }

        let key = cache_key(request.method, &page_query);
        let cached_body = if request.bypass_cache {
            None
        } else {
            let started = Instant::now();
            let result = store.get_fresh(&key, now);
            let body = result?;
            crate::perf::observe(
                perf_sink,
                request.method.tool_name(),
                "cache_lookup",
                started,
                Some(body.is_some()),
                request.bypass_cache,
            );
            body
        };
        let body = if let Some(text) = cached_body {
            tracing::debug!(
                method = request.method.api_name(),
                page,
                bypass_cache = request.bypass_cache,
                cache_hit = true,
                "data api page"
            );
            let started = Instant::now();
            let parsed = serde_json::from_str(&text).map_err(|e| ToolError::Store(e.to_string()));
            crate::perf::observe(
                perf_sink,
                request.method.tool_name(),
                "parse",
                started,
                Some(true),
                request.bypass_cache,
            );
            parsed?
        } else {
            all_cached = false;
            // Debit before the network call: a failed attempt still costs.
            // `debit` re-reads spent inside its transaction and returns
            // `QuotaExhausted` on exhaustion.
            store.debit(request.method.counter(), 1, budget, today)?;
            tracing::debug!(
                method = request.method.api_name(),
                page,
                counter = request.method.counter(),
                bypass_cache = request.bypass_cache,
                cache_hit = false,
                "data api page"
            );
            let started = Instant::now();
            let live = match http.get(request.method, &page_query) {
                Ok(v) => v,
                Err(e) => {
                    crate::perf::observe(
                        perf_sink,
                        request.method.tool_name(),
                        "http",
                        started,
                        Some(false),
                        request.bypass_cache,
                    );
                    return Err(e);
                }
            };
            crate::perf::observe(
                perf_sink,
                request.method.tool_name(),
                "http",
                started,
                Some(false),
                request.bypass_cache,
            );
            if live.get("error").is_some() {
                let status = live
                    .pointer("/error/code")
                    .and_then(Value::as_u64)
                    .unwrap_or(400) as u16;
                tracing::debug!(
                    method = request.method.api_name(),
                    status,
                    "data api google error"
                );
                return Err(ToolError::from_google_body(status, &live.to_string()));
            }
            let started = Instant::now();
            store.put(
                &key,
                &live.to_string(),
                now + ttl_for_method,
                now,
                max_entries,
            )?;
            crate::perf::observe(
                perf_sink,
                request.method.tool_name(),
                "cache_store",
                started,
                Some(false),
                request.bypass_cache,
            );
            live
        };

        if merged_body.is_none() {
            merged_body = Some(body.clone());
        }
        if let Some(items) = body.get("items").and_then(Value::as_array) {
            merged_items.extend(items.clone());
        }
        carry_token = body
            .get("nextPageToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if carry_token.is_none() {
            break;
        }
    }

    let mut out = merged_body.unwrap_or_else(|| json!({}));
    let object = out
        .as_object_mut()
        .ok_or_else(|| ToolError::Http("YouTube response body was not an object".to_string()))?;
    object.insert("items".to_string(), json!(merged_items));
    object.insert("cached".to_string(), json!(all_cached));
    if let Some(token) = carry_token {
        object.insert("nextPageToken".to_string(), json!(token));
        object.insert(
            "quota_note".to_string(),
            json!("Another page costs another call. Pass page_token or raise max_pages."),
        );
    } else {
        object.remove("nextPageToken");
        object.remove("quota_note");
    }
    if request.compact {
        compact_response(&mut out);
    }
    Ok(out)
}

/// Strip verbose YouTube fields (`etag`, `snippet.localized`, `snippet.description`,
/// `snippet.tags`, and extra `snippet.thumbnails`) on read so the full SQLite cache row
/// can be shared between raw and compact calls.
fn compact_response(out: &mut Value) {
    let Some(root) = out.as_object_mut() else {
        return;
    };
    root.remove("etag");
    let Some(items) = root.get_mut("items").and_then(Value::as_array_mut) else {
        return;
    };
    for item in items {
        let Some(item_obj) = item.as_object_mut() else {
            continue;
        };
        item_obj.remove("etag");
        let Some(snippet) = item_obj.get_mut("snippet").and_then(Value::as_object_mut) else {
            continue;
        };
        snippet.remove("localized");
        snippet.remove("description");
        snippet.remove("tags");
        if let Some(Value::Object(thumbs)) = snippet.remove("thumbnails") {
            let best_url = ["high", "medium", "default", "standard", "maxres"]
                .into_iter()
                .find_map(|size| {
                    thumbs
                        .get(size)
                        .and_then(|v| v.get("url"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                });
            if let Some(url) = best_url {
                snippet.insert("thumbnail_url".to_string(), json!(url));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TtlSeconds;
    use crate::store::Store;
    use crate::youtube::{prepare, Method, YoutubeHttp};
    use serde_json::json;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    struct Fake {
        hits: Mutex<Vec<String>>,
    }

    impl YoutubeHttp for Fake {
        fn get(
            &self,
            method: Method,
            query: &BTreeMap<String, String>,
        ) -> Result<serde_json::Value, crate::error::ToolError> {
            let token = query.get("pageToken").map(String::as_str).unwrap_or("");
            self.hits
                .lock()
                .unwrap()
                .push(format!("{}:{token}", method.api_name()));
            let body = if token == "PAGE2" {
                include_str!("../fixtures/youtube/search.list.page2.json")
            } else if method == Method::Videos {
                include_str!("../fixtures/youtube/videos.list.ok.json")
            } else {
                include_str!("../fixtures/youtube/search.list.ok.json")
            };
            Ok(serde_json::from_str(body).unwrap())
        }
    }

    fn ttl() -> TtlSeconds {
        TtlSeconds {
            search: 3600,
            videos: 86400,
            channels: 604800,
            playlists: 604800,
            playlist_items: 86400,
            transcript: 2_592_000,
        }
    }

    fn test_limits() -> crate::store::QuotaLimits {
        crate::store::QuotaLimits {
            search_budget: 100,
            non_search_budget: 10_000,
            transcript_budget: 200,
            transcript_enabled: false,
            max_entries: 10_000,
        }
    }

    #[test]
    fn second_identical_search_is_cached_and_does_not_debit_again() {
        let path = std::env::temp_dir().join(format!("yt-call-{}.db", std::process::id()));
        let store = Store::open(&path, 2048).unwrap();
        let http = Fake {
            hits: Mutex::new(vec![]),
        };
        let request = prepare(Method::Search, &json!({"q": "rust"}), 5).unwrap();
        let first = execute(
            &store,
            &http,
            request.clone(),
            &ttl(),
            100,
            10_000,
            1_000,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(first["cached"], false);
        assert_eq!(first["kind"], "youtube#searchListResponse");
        let second = execute(
            &store,
            &http,
            request,
            &ttl(),
            100,
            10_000,
            1_100,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(second["cached"], true);
        assert_eq!(second["kind"], "youtube#searchListResponse");
        assert_eq!(http.hits.lock().unwrap().len(), 1);
        assert_eq!(
            store
                .quota_status("2026-11-01", test_limits())
                .unwrap()
                .counters
                .search
                .spent,
            1
        );
    }

    #[test]
    fn two_pages_concatenate_items_and_debit_twice() {
        let path = std::env::temp_dir().join(format!("yt-pages-{}.db", std::process::id()));
        let store = Store::open(&path, 2048).unwrap();
        let http = Fake {
            hits: Mutex::new(vec![]),
        };
        let request = prepare(Method::Search, &json!({"q": "rust", "max_pages": 2}), 5).unwrap();
        let body = execute(
            &store,
            &http,
            request,
            &ttl(),
            100,
            10_000,
            1_000,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(body["items"].as_array().unwrap().len(), 2);
        assert!(body.get("nextPageToken").is_none());
        assert_eq!(body["cached"], false);
        assert_eq!(
            store
                .quota_status("2026-11-01", test_limits())
                .unwrap()
                .counters
                .search
                .spent,
            2
        );
        // Two debits leave exactly 98 of the 100 budget: 98 more succeeds,
        // one more then fails.
        store.debit("search", 98, 100, "2026-11-01").unwrap();
        assert!(store.debit("search", 1, 100, "2026-11-01").is_err());
    }

    #[test]
    fn quota_status_reflects_live_calls_with_zero_http_or_debit() {
        let path = std::env::temp_dir().join(format!(
            "yt-call-status-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let store = Store::open(&path, 2048).unwrap();
        let http = Fake {
            hits: Mutex::new(vec![]),
        };
        let limits = crate::store::QuotaLimits {
            search_budget: 100,
            non_search_budget: 10_000,
            transcript_budget: 200,
            transcript_enabled: false,
            max_entries: 10_000,
        };

        let before = store.quota_status("2026-11-01", limits).unwrap();
        assert_eq!(before.counters.search.spent, 0);
        assert_eq!(before.cache.entries, 0);
        assert_eq!(http.hits.lock().unwrap().len(), 0);

        let search_req = prepare(Method::Search, &json!({"q": "rust"}), 5).unwrap();
        execute(
            &store,
            &http,
            search_req,
            &ttl(),
            100,
            10_000,
            1_000,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        let videos_req = prepare(Method::Videos, &json!({"id": "abc"}), 5).unwrap();
        execute(
            &store,
            &http,
            videos_req,
            &ttl(),
            100,
            10_000,
            1_001,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();

        assert_eq!(http.hits.lock().unwrap().len(), 2);
        let after = store.quota_status("2026-11-01", limits).unwrap();
        assert_eq!(after.counters.search.spent, 1);
        assert_eq!(after.counters.search.remaining, 99);
        assert_eq!(after.counters.non_search.spent, 1);
        assert_eq!(after.counters.non_search.remaining, 9_999);
        assert_eq!(after.cache.entries, 2);

        // Inspecting status again makes zero HTTP calls and zero quota debits.
        let again = store.quota_status("2026-11-01", limits).unwrap();
        assert_eq!(again, after);
        assert_eq!(http.hits.lock().unwrap().len(), 2);
        let _ = std::fs::remove_file(&path);
    }

    struct VerboseVideosFake {
        hits: Mutex<usize>,
    }

    impl YoutubeHttp for VerboseVideosFake {
        fn get(
            &self,
            _method: Method,
            _query: &BTreeMap<String, String>,
        ) -> Result<Value, ToolError> {
            *self.hits.lock().unwrap() += 1;
            Ok(json!({
                "kind": "youtube#videoListResponse",
                "etag": "top-etag",
                "items": [{
                    "id": "vid1",
                    "etag": "item-etag",
                    "snippet": {
                        "title": "Compact Test Video",
                        "description": "Long verbose description",
                        "localized": {
                            "title": "Compact Test Video",
                            "description": "Long verbose description"
                        },
                        "tags": ["rust", "mcp"],
                        "thumbnails": {
                            "default": { "url": "https://i.ytimg.com/vi/vid1/default.jpg" },
                            "medium": { "url": "https://i.ytimg.com/vi/vid1/mqdefault.jpg" },
                            "high": { "url": "https://i.ytimg.com/vi/vid1/hqdefault.jpg" },
                            "standard": { "url": "https://i.ytimg.com/vi/vid1/sddefault.jpg" },
                            "maxres": { "url": "https://i.ytimg.com/vi/vid1/maxresdefault.jpg" }
                        }
                    },
                    "contentDetails": { "duration": "PT10M" },
                    "statistics": { "viewCount": "42" }
                }]
            }))
        }
    }

    #[test]
    fn compact_strips_verbose_fields_and_shares_cache_with_raw() {
        let path = std::env::temp_dir().join(format!(
            "yt-call-compact-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let store = Store::open(&path, 2048).unwrap();
        let http = VerboseVideosFake {
            hits: Mutex::new(0),
        };

        let raw_req = prepare(Method::Videos, &json!({"id": "vid1", "compact": false}), 5).unwrap();
        let raw = execute(
            &store,
            &http,
            raw_req,
            &ttl(),
            100,
            10_000,
            1_000,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(raw["cached"], false);
        assert_eq!(raw["etag"], "top-etag");
        assert_eq!(
            raw["items"][0]["snippet"]["description"],
            "Long verbose description"
        );
        assert!(raw["items"][0]["snippet"].get("localized").is_some());
        assert!(raw["items"][0]["snippet"].get("thumbnails").is_some());

        let compact_req =
            prepare(Method::Videos, &json!({"id": "vid1", "compact": true}), 5).unwrap();
        let compact = execute(
            &store,
            &http,
            compact_req,
            &ttl(),
            100,
            10_000,
            1_001,
            "2026-11-01",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(compact["cached"], true);
        assert_eq!(*http.hits.lock().unwrap(), 1);
        assert_eq!(
            store
                .quota_status("2026-11-01", test_limits())
                .unwrap()
                .counters
                .non_search
                .spent,
            1
        );

        assert!(compact.get("etag").is_none());
        let item = &compact["items"][0];
        assert!(item.get("etag").is_none());
        assert_eq!(item["id"], "vid1");
        assert_eq!(item["contentDetails"]["duration"], "PT10M");
        assert_eq!(item["statistics"]["viewCount"], "42");
        let snippet = &item["snippet"];
        assert_eq!(snippet["title"], "Compact Test Video");
        assert!(snippet.get("description").is_none());
        assert!(snippet.get("localized").is_none());
        assert!(snippet.get("tags").is_none());
        assert!(snippet.get("thumbnails").is_none());
        assert_eq!(
            snippet["thumbnail_url"],
            "https://i.ytimg.com/vi/vid1/hqdefault.jpg"
        );
        let _ = std::fs::remove_file(&path);
    }
}
