use crate::call::execute;
use crate::config::TtlSeconds;
use crate::error::ToolError;
use crate::store::Store;
use crate::youtube::{check_auth_only, prepare, Method, YoutubeHttp};
use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::time::Instant;

pub const DEFAULT_MAX_RESULTS: u32 = 10;
pub const MIN_MAX_RESULTS: u32 = 1;
pub const MAX_MAX_RESULTS: u32 = 50;

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ChannelRecentArgs {
    /// Every key not declared as a field here (auth-only, camelCase, typos).
    /// Hidden from the schema but kept, null included, so validation can refuse it.
    #[serde(flatten)]
    #[schemars(skip)]
    pub extra: Map<String, Value>,
    /// Public YouTube channel id (e.g. UC...). Provide exactly one of channel_id or for_handle.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    /// Public YouTube channel handle (e.g. @aiDotEngineer). Provide exactly one of channel_id or for_handle.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub for_handle: Option<String>,
    /// Maximum number of recent videos to return (1-50, default 10).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_results: Option<u32>,
    /// Optional RFC 3339 / ISO-8601 timestamp cutoff (e.g. 2026-03-01T00:00:00Z). Videos published before this time are excluded and stop pagination early.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_after: Option<String>,
    /// When true, batch one videos.list call to include duration and view/like/comment counts (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_video_details: Option<bool>,
    /// When true, include full video descriptions on each item (default false to keep responses compact).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_description: Option<bool>,
    /// When true, bypass SQLite cache reads and refresh cached entries on success (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bypass_cache: Option<bool>,
}

/// Resolved channel metadata returned by `youtube_channel_recent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ChannelRecentChannel {
    /// Canonical YouTube channel id (`UC...`).
    pub id: String,
    /// Channel title, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Channel handle (`@...`), when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// Uploads playlist id (`UU...`) used to list recent videos.
    pub uploads_playlist_id: String,
}

/// Single recent upload entry returned by `youtube_channel_recent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ChannelRecentItem {
    /// Public 11-character YouTube video id.
    pub video_id: String,
    /// Video title, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// RFC 3339 publish timestamp, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_at: Option<String>,
    /// Canonical watch URL (`https://www.youtube.com/watch?v=...`).
    pub url: String,
    /// Video description (present only when `include_description` is true).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Best available thumbnail URL, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail_url: Option<String>,
    /// ISO-8601 duration (present only when `include_video_details` is true).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    /// View count string (present only when `include_video_details` is true).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view_count: Option<String>,
    /// Like count string (present only when `include_video_details` is true).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub like_count: Option<String>,
    /// Comment count string (present only when `include_video_details` is true).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment_count: Option<String>,
}

/// Structured output returned by `youtube_channel_recent`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ChannelRecentResult {
    /// Resolved channel metadata.
    pub channel: ChannelRecentChannel,
    /// Recent uploads ordered newest-first up to `max_results`.
    pub items: Vec<ChannelRecentItem>,
    /// True if more uploads exist beyond the returned slice.
    pub has_more: bool,
    /// True if pagination stopped early at the `published_after` cutoff.
    pub stopped_at_published_after: bool,
    /// True only if every underlying Data API call hit SQLite cache.
    pub cached: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelSelector {
    Id(String),
    Handle(String),
}

impl ChannelSelector {
    fn display_value(&self) -> &str {
        match self {
            Self::Id(v) | Self::Handle(v) => v,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ChannelRecentRequest {
    pub selector: ChannelSelector,
    pub max_results: u32,
    pub published_after: Option<Timestamp>,
    pub include_video_details: bool,
    pub include_description: bool,
    pub bypass_cache: bool,
}

/// Validate MCP tool arguments before touching cache, quota, or HTTP.
pub fn prepare_channel_recent(args: &ChannelRecentArgs) -> Result<ChannelRecentRequest, ToolError> {
    check_auth_only(&args.extra)?;
    if let Some(name) = args.extra.keys().next() {
        return Err(ToolError::UnknownParam(name.clone()));
    }

    let selector = match (&args.channel_id, &args.for_handle) {
        (Some(_), Some(_)) => return Err(ToolError::ConflictingChannelSelector),
        (None, None) => return Err(ToolError::MissingSelector("channel_id or for_handle")),
        (Some(raw), None) => {
            let id = raw.trim();
            if id.is_empty() {
                return Err(ToolError::InvalidParam {
                    name: "channel_id",
                    reason: "must not be empty".to_string(),
                });
            }
            if id.contains(',') {
                return Err(ToolError::InvalidParam {
                    name: "channel_id",
                    reason: "must be a single channel id".to_string(),
                });
            }
            if id.chars().any(char::is_whitespace) {
                return Err(ToolError::InvalidParam {
                    name: "channel_id",
                    reason: "must not contain whitespace".to_string(),
                });
            }
            ChannelSelector::Id(id.to_string())
        }
        (None, Some(raw)) => {
            let handle = raw.trim();
            if handle.is_empty() || handle == "@" {
                return Err(ToolError::InvalidParam {
                    name: "for_handle",
                    reason: "must not be empty".to_string(),
                });
            }
            if handle.chars().any(char::is_whitespace) {
                return Err(ToolError::InvalidParam {
                    name: "for_handle",
                    reason: "must not contain whitespace".to_string(),
                });
            }
            ChannelSelector::Handle(handle.to_string())
        }
    };

    let max_results = args.max_results.unwrap_or(DEFAULT_MAX_RESULTS);
    if !(MIN_MAX_RESULTS..=MAX_MAX_RESULTS).contains(&max_results) {
        return Err(ToolError::MaxResultsOutOfRange { got: max_results });
    }

    let published_after = match args.published_after.as_deref() {
        Some(raw) => {
            let ts = Timestamp::from_str(raw).map_err(|err| ToolError::InvalidParam {
                name: "published_after",
                reason: format!("expected RFC3339/ISO-8601 timestamp: {err}"),
            })?;
            Some(ts)
        }
        None => None,
    };

    Ok(ChannelRecentRequest {
        selector,
        max_results,
        published_after,
        include_video_details: args.include_video_details.unwrap_or(false),
        include_description: args.include_description.unwrap_or(false),
        bypass_cache: args.bypass_cache.unwrap_or(false),
    })
}

struct CollectedVideo {
    video_id: String,
    title: Option<String>,
    published_at: Option<String>,
    description: Option<String>,
    thumbnail_url: Option<String>,
}

/// Chain cache-first `channels.list` -> `playlistItems.list` (with early `published_after` cutoff)
/// -> optional single batched `videos.list`, reusing SQLite cache and `non_search` quota.
#[allow(clippy::too_many_arguments)]
pub fn execute_channel_recent(
    store: &Store,
    http: &impl YoutubeHttp,
    request: &ChannelRecentRequest,
    ttl: &TtlSeconds,
    search_budget: i64,
    non_search_budget: i64,
    max_pages_hard_cap: u32,
    now: i64,
    today: &str,
    max_entries: i64,
    perf_sink: &mut Vec<crate::perf::PerfObservation>,
) -> Result<Value, ToolError> {
    let mut all_cached = true;

    // 1. Resolve channel metadata and uploads playlist id.
    let channel_args = match &request.selector {
        ChannelSelector::Id(id) => json!({
            "id": id,
            "bypass_cache": request.bypass_cache,
        }),
        ChannelSelector::Handle(handle) => json!({
            "for_handle": handle,
            "bypass_cache": request.bypass_cache,
        }),
    };
    let channel_req = prepare(Method::Channels, &channel_args, max_pages_hard_cap)?;
    let started = Instant::now();
    let channel_resp = execute(
        store,
        http,
        channel_req,
        ttl,
        search_budget,
        non_search_budget,
        now,
        today,
        max_entries,
        perf_sink,
    )?;
    crate::perf::observe(
        perf_sink,
        "youtube_channel_recent",
        "channel_resolve",
        started,
        channel_resp["cached"].as_bool(),
        request.bypass_cache,
    );
    all_cached &= channel_resp["cached"].as_bool().unwrap_or(false);

    let channel_item = channel_resp
        .get("items")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .ok_or_else(|| ToolError::ChannelNotFound(request.selector.display_value().to_string()))?;

    let resolved_channel_id = channel_item
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| request.selector.display_value())
        .to_string();

    let uploads_playlist_id = channel_item
        .pointer("/contentDetails/relatedPlaylists/uploads")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::MissingUploadsPlaylist(resolved_channel_id.clone()))?
        .to_string();

    let channel_title = channel_item
        .pointer("/snippet/title")
        .and_then(Value::as_str)
        .map(str::to_string);
    let channel_handle = channel_item
        .pointer("/snippet/customUrl")
        .and_then(Value::as_str)
        .map(str::to_string);

    // 2. Walk uploads playlist page-by-page so we stop before fetching/debiting
    // subsequent pages once max_results is reached or items fall before published_after.
    let limit = request.max_results as usize;
    let page_cap = max_pages_hard_cap.max(1);
    let mut collected: Vec<CollectedVideo> = Vec::with_capacity(limit);
    let mut page_token: Option<String> = None;
    let mut stopped_at_cutoff = false;
    let mut has_more = false;

    for _page in 0..page_cap {
        let mut pl_args = json!({
            "playlist_id": uploads_playlist_id,
            "part": "contentDetails,snippet",
            "max_results": request.max_results,
            "max_pages": 1,
            "bypass_cache": request.bypass_cache,
        });
        if let Some(ref token) = page_token {
            pl_args["page_token"] = json!(token);
        }
        let pl_req = prepare(Method::PlaylistItems, &pl_args, max_pages_hard_cap)?;
        let started = Instant::now();
        let pl_resp = execute(
            store,
            http,
            pl_req,
            ttl,
            search_budget,
            non_search_budget,
            now,
            today,
            max_entries,
            perf_sink,
        )?;
        crate::perf::observe(
            perf_sink,
            "youtube_channel_recent",
            "playlist_page",
            started,
            pl_resp["cached"].as_bool(),
            request.bypass_cache,
        );
        all_cached &= pl_resp["cached"].as_bool().unwrap_or(false);

        let items = pl_resp
            .get("items")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let mut more_on_page = false;
        for item in items {
            let published_at = item_published_at(item);
            if let Some(cutoff) = request.published_after {
                let Some(ts) = published_at.and_then(|s| Timestamp::from_str(s).ok()) else {
                    continue;
                };
                if ts < cutoff {
                    stopped_at_cutoff = true;
                    continue;
                }
            }

            let Some(video_id) = item_video_id(item) else {
                continue;
            };

            if collected.len() >= limit {
                more_on_page = true;
                break;
            }

            collected.push(CollectedVideo {
                video_id: video_id.to_string(),
                title: item
                    .pointer("/snippet/title")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                published_at: published_at.map(str::to_string),
                description: item
                    .pointer("/snippet/description")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                thumbnail_url: best_thumbnail_url(item).map(str::to_string),
            });
        }

        let next_token = pl_resp
            .get("nextPageToken")
            .and_then(Value::as_str)
            .map(str::to_string);

        if collected.len() >= limit {
            has_more = more_on_page || (next_token.is_some() && !stopped_at_cutoff);
            break;
        }
        if stopped_at_cutoff {
            has_more = false;
            break;
        }
        if let Some(token) = next_token {
            page_token = Some(token);
            has_more = true;
        } else {
            has_more = false;
            break;
        }
    }

    // 3. Optional single batched videos.list enrichment (skipped when no videos matched).
    let video_details_resp = if request.include_video_details && !collected.is_empty() {
        let mut seen = HashSet::with_capacity(collected.len());
        let unique_ids: Vec<&str> = collected
            .iter()
            .filter_map(|v| {
                if seen.insert(v.video_id.as_str()) {
                    Some(v.video_id.as_str())
                } else {
                    None
                }
            })
            .collect();
        let vid_args = json!({
            "id": unique_ids.join(","),
            "part": "contentDetails,statistics",
            "bypass_cache": request.bypass_cache,
        });
        let vid_req = prepare(Method::Videos, &vid_args, max_pages_hard_cap)?;
        let started = Instant::now();
        let resp = execute(
            store,
            http,
            vid_req,
            ttl,
            search_budget,
            non_search_budget,
            now,
            today,
            max_entries,
            perf_sink,
        )?;
        crate::perf::observe(
            perf_sink,
            "youtube_channel_recent",
            "video_details",
            started,
            resp["cached"].as_bool(),
            request.bypass_cache,
        );
        all_cached &= resp["cached"].as_bool().unwrap_or(false);
        Some(resp)
    } else {
        None
    };

    let details_by_id: HashMap<&str, &Value> = video_details_resp
        .as_ref()
        .and_then(|resp| resp.get("items"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.get("id").and_then(Value::as_str).map(|id| (id, v)))
                .collect()
        })
        .unwrap_or_default();

    let out_items: Vec<Value> = collected
        .into_iter()
        .map(|video| {
            let detail = details_by_id.get(video.video_id.as_str()).copied();
            let mut obj = Map::new();
            obj.insert("video_id".to_string(), json!(video.video_id));
            let title = detail
                .and_then(|d| d.pointer("/snippet/title").and_then(Value::as_str))
                .map(str::to_string)
                .or(video.title);
            if let Some(title) = title {
                obj.insert("title".to_string(), json!(title));
            }
            let published_at = video.published_at.or_else(|| {
                detail
                    .and_then(|d| d.pointer("/snippet/publishedAt").and_then(Value::as_str))
                    .map(str::to_string)
            });
            if let Some(published_at) = published_at {
                obj.insert("published_at".to_string(), json!(published_at));
            }
            obj.insert(
                "url".to_string(),
                json!(format!(
                    "https://www.youtube.com/watch?v={}",
                    obj["video_id"].as_str().unwrap_or_default()
                )),
            );
            if request.include_description {
                let description = detail
                    .and_then(|d| d.pointer("/snippet/description").and_then(Value::as_str))
                    .map(str::to_string)
                    .or(video.description);
                if let Some(description) = description {
                    obj.insert("description".to_string(), json!(description));
                }
            }
            if let Some(thumb) = video.thumbnail_url {
                obj.insert("thumbnail_url".to_string(), json!(thumb));
            }
            if let Some(d) = detail {
                if let Some(duration) = d
                    .pointer("/contentDetails/duration")
                    .and_then(Value::as_str)
                {
                    obj.insert("duration".to_string(), json!(duration));
                }
                if let Some(views) = d.pointer("/statistics/viewCount").and_then(Value::as_str) {
                    obj.insert("view_count".to_string(), json!(views));
                }
                if let Some(likes) = d.pointer("/statistics/likeCount").and_then(Value::as_str) {
                    obj.insert("like_count".to_string(), json!(likes));
                }
                if let Some(comments) = d
                    .pointer("/statistics/commentCount")
                    .and_then(Value::as_str)
                {
                    obj.insert("comment_count".to_string(), json!(comments));
                }
            }
            Value::Object(obj)
        })
        .collect();

    let mut channel_obj = Map::new();
    channel_obj.insert("id".to_string(), json!(resolved_channel_id));
    if let Some(title) = channel_title {
        channel_obj.insert("title".to_string(), json!(title));
    }
    if let Some(handle) = channel_handle {
        channel_obj.insert("handle".to_string(), json!(handle));
    }
    channel_obj.insert(
        "uploads_playlist_id".to_string(),
        json!(uploads_playlist_id),
    );

    Ok(json!({
        "channel": Value::Object(channel_obj),
        "items": out_items,
        "has_more": has_more,
        "stopped_at_published_after": stopped_at_cutoff,
        "cached": all_cached,
    }))
}

fn item_published_at(item: &Value) -> Option<&str> {
    item.pointer("/contentDetails/videoPublishedAt")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.pointer("/snippet/publishedAt")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
}

fn item_video_id(item: &Value) -> Option<&str> {
    item.pointer("/contentDetails/videoId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.pointer("/snippet/resourceId/videoId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
}

fn best_thumbnail_url(item: &Value) -> Option<&str> {
    for size in ["high", "medium", "default"] {
        if let Some(url) = item
            .pointer(&format!("/snippet/thumbnails/{size}/url"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            return Some(url);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::youtube::AUTH_ONLY;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Mutex;

    static NEXT_DB_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_store() -> Store {
        let seq = NEXT_DB_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yt-channel-recent-{}-{}.db",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_file(&path);
        Store::open(&path, 2048).unwrap()
    }

    fn test_limits() -> crate::store::QuotaLimits {
        crate::store::QuotaLimits {
            search_budget: 100,
            non_search_budget: 10_000,
            transcript_budget: 200,
            transcript_enabled: true,
            max_entries: 10_000,
        }
    }

    fn ttl() -> TtlSeconds {
        TtlSeconds {
            search: 3600,
            videos: 86400,
            channels: 604800,
            playlists: 604800,
            playlist_items: 86400,
            transcript: 86400,
        }
    }

    #[derive(Clone)]
    enum ChannelFixture {
        Ok,
        Empty,
        NoUploads,
        GoogleError(&'static str),
    }

    #[derive(Clone)]
    enum PlaylistFixture {
        Paged,
        Empty,
        GoogleError(&'static str),
    }

    struct FakeYoutube {
        channel: ChannelFixture,
        playlist: PlaylistFixture,
        hits: Mutex<Vec<(Method, BTreeMap<String, String>)>>,
    }

    impl FakeYoutube {
        fn ok() -> Self {
            Self {
                channel: ChannelFixture::Ok,
                playlist: PlaylistFixture::Paged,
                hits: Mutex::new(Vec::new()),
            }
        }

        fn hit_methods(&self) -> Vec<String> {
            self.hits
                .lock()
                .unwrap()
                .iter()
                .map(|(m, q)| {
                    let token = q.get("pageToken").map(String::as_str).unwrap_or("");
                    if token.is_empty() {
                        m.api_name().to_string()
                    } else {
                        format!("{}:{token}", m.api_name())
                    }
                })
                .collect()
        }
    }

    impl YoutubeHttp for FakeYoutube {
        fn get(
            &self,
            method: Method,
            query: &BTreeMap<String, String>,
        ) -> Result<Value, ToolError> {
            self.hits.lock().unwrap().push((method, query.clone()));
            let body = match method {
                Method::Channels => match self.channel {
                    ChannelFixture::Ok => {
                        include_str!("../fixtures/youtube/channels.list.ok.json")
                    }
                    ChannelFixture::Empty => {
                        include_str!("../fixtures/youtube/channels.list.empty.json")
                    }
                    ChannelFixture::NoUploads => {
                        include_str!("../fixtures/youtube/channels.list.no-uploads.json")
                    }
                    ChannelFixture::GoogleError(err_json) => err_json,
                },
                Method::PlaylistItems => match self.playlist {
                    PlaylistFixture::Paged => match query.get("pageToken").map(String::as_str) {
                        None => include_str!("../fixtures/youtube/playlistItems.list.ok.json"),
                        Some("PAGE2") => {
                            include_str!("../fixtures/youtube/playlistItems.list.page2.json")
                        }
                        Some(other) => {
                            panic!("unexpected playlistItems pageToken fetched: {other}")
                        }
                    },
                    PlaylistFixture::Empty => {
                        include_str!("../fixtures/youtube/playlistItems.list.empty.json")
                    }
                    PlaylistFixture::GoogleError(err_json) => err_json,
                },
                Method::Videos => include_str!("../fixtures/youtube/videos.list.recent.json"),
                other => panic!("unexpected method in channel_recent test: {other:?}"),
            };
            Ok(serde_json::from_str(body).unwrap())
        }
    }

    fn parse_args(v: Value) -> ChannelRecentArgs {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn resolves_for_handle_without_video_details() {
        let store = temp_store();
        let http = FakeYoutube::ok();
        let args = parse_args(json!({
            "for_handle": "@exampleEng",
            "max_results": 2
        }));
        let req = prepare_channel_recent(&args).unwrap();
        let out = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();

        assert_eq!(out["channel"]["id"], "UC_example_1");
        assert_eq!(out["channel"]["title"], "Example Engineering");
        assert_eq!(out["channel"]["handle"], "@exampleEng");
        assert_eq!(out["channel"]["uploads_playlist_id"], "UU_example_1");
        assert_eq!(out["cached"], false);
        assert_eq!(out["has_more"], true);
        assert_eq!(out["stopped_at_published_after"], false);

        let items = out["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["video_id"], "vid1");
        assert_eq!(items[0]["title"], "Recent Talk 1");
        assert_eq!(items[0]["url"], "https://www.youtube.com/watch?v=vid1");
        assert_eq!(
            items[0]["thumbnail_url"],
            "https://i.ytimg.com/vi/vid1/hqdefault.jpg"
        );
        assert!(items[0].get("duration").is_none());
        assert!(items[0].get("view_count").is_none());
        assert_eq!(items[1]["video_id"], "vid2");

        assert_eq!(
            http.hit_methods(),
            vec!["youtube.channels.list", "youtube.playlistItems.list"]
        );
        assert_eq!(
            store
                .quota_status("2026-03-16", test_limits())
                .unwrap()
                .counters
                .non_search
                .spent,
            2
        );
        assert_eq!(
            store
                .quota_status("2026-03-16", test_limits())
                .unwrap()
                .counters
                .search
                .spent,
            0
        );
    }

    #[test]
    fn resolves_channel_id_with_batched_video_details() {
        let store = temp_store();
        let http = FakeYoutube::ok();
        let args = parse_args(json!({
            "channel_id": "UC_example_1",
            "max_results": 3,
            "include_video_details": true
        }));
        let req = prepare_channel_recent(&args).unwrap();
        let out = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();

        let items = out["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["video_id"], "vid1");
        assert_eq!(items[0]["duration"], "PT15M30S");
        assert_eq!(items[0]["view_count"], "12345");
        assert_eq!(items[0]["like_count"], "678");
        assert_eq!(items[0]["comment_count"], "90");
        assert!(items[0].get("description").is_none());
        assert_eq!(items[1]["video_id"], "vid2");
        assert_eq!(items[1]["duration"], "PT42M10S");
        assert_eq!(items[2]["video_id"], "vid3");
        assert_eq!(items[2]["duration"], "PT8M05S");

        assert_eq!(
            http.hit_methods(),
            vec![
                "youtube.channels.list",
                "youtube.playlistItems.list",
                "youtube.videos.list",
            ]
        );
        // Confirm channel_id was passed as `id` and video details batched into one call.
        let hits = http.hits.lock().unwrap();
        assert_eq!(
            hits[0].1.get("id").map(String::as_str),
            Some("UC_example_1")
        );
        assert_eq!(
            hits[2].1.get("id").map(String::as_str),
            Some("vid1,vid2,vid3")
        );
        assert_eq!(
            store
                .quota_status("2026-03-16", test_limits())
                .unwrap()
                .counters
                .non_search
                .spent,
            3
        );
        assert_eq!(
            store
                .quota_status("2026-03-16", test_limits())
                .unwrap()
                .counters
                .search
                .spent,
            0
        );
    }

    #[test]
    fn include_description_opts_in_and_shares_cache_with_default() {
        let store = temp_store();
        let http = FakeYoutube::ok();

        let default_req = prepare_channel_recent(&parse_args(json!({
            "channel_id": "UC_example_1",
            "max_results": 3,
            "include_video_details": true
        })))
        .unwrap();
        let first = execute_channel_recent(
            &store,
            &http,
            &default_req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(first["cached"], false);
        assert!(first["items"][0].get("description").is_none());
        assert_eq!(http.hit_methods().len(), 3);

        let desc_req = prepare_channel_recent(&parse_args(json!({
            "channel_id": "UC_example_1",
            "max_results": 3,
            "include_video_details": true,
            "include_description": true
        })))
        .unwrap();
        let second = execute_channel_recent(
            &store,
            &http,
            &desc_req,
            &ttl(),
            100,
            10_000,
            5,
            1_001,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(second["cached"], true);
        assert_eq!(http.hit_methods().len(), 3);
        assert_eq!(
            second["items"][0]["description"],
            "First recent talk full description"
        );
    }

    #[test]
    fn validation_refuses_missing_conflicting_and_empty_selectors() {
        let missing = prepare_channel_recent(&parse_args(json!({}))).unwrap_err();
        assert!(matches!(
            missing,
            ToolError::MissingSelector("channel_id or for_handle")
        ));

        let both = prepare_channel_recent(&parse_args(json!({
            "channel_id": "UC_example_1",
            "for_handle": "@exampleEng"
        })))
        .unwrap_err();
        assert!(matches!(both, ToolError::ConflictingChannelSelector));

        for bad_id in ["", "   ", "UC1,UC2", "UC 1"] {
            let err =
                prepare_channel_recent(&parse_args(json!({ "channel_id": bad_id }))).unwrap_err();
            assert!(
                matches!(
                    err,
                    ToolError::InvalidParam {
                        name: "channel_id",
                        ..
                    }
                ),
                "expected InvalidParam for channel_id={bad_id:?}, got {err:?}"
            );
        }

        for bad_handle in ["", "   ", "@", " @ ", "@bad handle"] {
            let err = prepare_channel_recent(&parse_args(json!({ "for_handle": bad_handle })))
                .unwrap_err();
            assert!(
                matches!(
                    err,
                    ToolError::InvalidParam {
                        name: "for_handle",
                        ..
                    }
                ),
                "expected InvalidParam for for_handle={bad_handle:?}, got {err:?}"
            );
        }
    }

    #[test]
    fn validation_refuses_invalid_published_after_and_out_of_bounds_max_results() {
        for bad_ts in ["", "not-a-timestamp", "2026-03-10", "2026-13-40T00:00:00Z"] {
            let err = prepare_channel_recent(&parse_args(json!({
                "for_handle": "@exampleEng",
                "published_after": bad_ts
            })))
            .unwrap_err();
            assert!(
                matches!(
                    err,
                    ToolError::InvalidParam {
                        name: "published_after",
                        ..
                    }
                ),
                "expected InvalidParam for published_after={bad_ts:?}, got {err:?}"
            );
        }

        // Valid RFC 3339 with non-Z offset must parse cleanly.
        let req = prepare_channel_recent(&parse_args(json!({
            "for_handle": "@exampleEng",
            "published_after": "2026-03-10T05:00:00+05:00"
        })))
        .unwrap();
        assert_eq!(
            req.published_after.unwrap(),
            Timestamp::from_str("2026-03-10T00:00:00Z").unwrap()
        );

        for bad_max in [0, 51, 500] {
            let err = prepare_channel_recent(&parse_args(json!({
                "for_handle": "@exampleEng",
                "max_results": bad_max
            })))
            .unwrap_err();
            assert!(matches!(
                err,
                ToolError::MaxResultsOutOfRange { got } if got == bad_max
            ));
        }
    }

    #[test]
    fn validation_refuses_auth_only_and_unknown_args() {
        for auth in AUTH_ONLY {
            for val in [json!(true), Value::Null] {
                let err = prepare_channel_recent(&parse_args(json!({
                    "for_handle": "@exampleEng",
                    *auth: val
                })))
                .unwrap_err();
                assert!(
                    matches!(err, ToolError::AuthOnlyParam(ref n) if n == auth),
                    "expected AuthOnlyParam({auth}), got {err:?}"
                );
            }
        }

        for unknown in [
            "channelId",
            "forHandle",
            "publishedAfter",
            "maxResults",
            "foo",
        ] {
            let err = prepare_channel_recent(&parse_args(json!({
                "for_handle": "@exampleEng",
                unknown: "x"
            })))
            .unwrap_err();
            assert!(
                matches!(err, ToolError::UnknownParam(ref n) if n == unknown),
                "expected UnknownParam({unknown}), got {err:?}"
            );
        }
    }

    #[test]
    fn early_pagination_cutoff_does_not_fetch_or_debit_page_2() {
        let store = temp_store();
        let http = FakeYoutube::ok();
        let args = parse_args(json!({
            "for_handle": "@exampleEng",
            "max_results": 10,
            "published_after": "2026-03-10T00:00:00Z"
        }));
        let req = prepare_channel_recent(&args).unwrap();
        let out = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();

        let items = out["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["video_id"], "vid1");
        assert_eq!(items[1]["video_id"], "vid2");
        assert_eq!(out["stopped_at_published_after"], true);
        assert_eq!(out["has_more"], false);

        // Page 2 MUST NOT be fetched or debited because vid3 (2026-03-05) fell before cutoff.
        assert_eq!(
            http.hit_methods(),
            vec!["youtube.channels.list", "youtube.playlistItems.list"]
        );
        assert_eq!(
            store
                .quota_status("2026-03-16", test_limits())
                .unwrap()
                .counters
                .non_search
                .spent,
            2
        );
    }

    #[test]
    fn pagination_continues_to_page_2_until_cutoff_and_stops_before_page_3() {
        let store = temp_store();
        let http = FakeYoutube::ok();
        let args = parse_args(json!({
            "for_handle": "@exampleEng",
            "max_results": 10,
            "published_after": "2026-03-01T00:00:00Z"
        }));
        let req = prepare_channel_recent(&args).unwrap();
        let out = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();

        let items = out["items"].as_array().unwrap();
        let ids: Vec<&str> = items
            .iter()
            .map(|v| v["video_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["vid1", "vid2", "vid3", "vid4"]);
        assert_eq!(out["stopped_at_published_after"], true);
        assert_eq!(out["has_more"], false);

        // Page 3 must NOT be fetched (FakeYoutube would even panic on PAGE3).
        assert_eq!(
            http.hit_methods(),
            vec![
                "youtube.channels.list",
                "youtube.playlistItems.list",
                "youtube.playlistItems.list:PAGE2",
            ]
        );
        assert_eq!(
            store
                .quota_status("2026-03-16", test_limits())
                .unwrap()
                .counters
                .non_search
                .spent,
            3
        );
    }

    #[test]
    fn repeated_call_uses_cache_with_zero_debit_and_bypass_cache_refreshes() {
        let store = temp_store();
        let http = FakeYoutube::ok();
        let req = prepare_channel_recent(&parse_args(json!({
            "for_handle": "@exampleEng",
            "max_results": 3,
            "include_video_details": true
        })))
        .unwrap();

        let first = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(first["cached"], false);
        assert_eq!(http.hit_methods().len(), 3);
        assert_eq!(
            store
                .quota_status("2026-03-16", test_limits())
                .unwrap()
                .counters
                .non_search
                .spent,
            3
        );

        // Repeat call: all 3 steps hit SQLite cache -> 0 new HTTP hits, 0 new debits.
        let second = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_100,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(second["cached"], true);
        assert_eq!(second["items"], first["items"]);
        assert_eq!(http.hit_methods().len(), 3);
        assert_eq!(
            store
                .quota_status("2026-03-16", test_limits())
                .unwrap()
                .counters
                .non_search
                .spent,
            3
        );

        // bypass_cache: true refreshes all 3 underlying entries.
        let refresh_req = prepare_channel_recent(&parse_args(json!({
            "for_handle": "@exampleEng",
            "max_results": 3,
            "include_video_details": true,
            "bypass_cache": true
        })))
        .unwrap();
        let third = execute_channel_recent(
            &store,
            &http,
            &refresh_req,
            &ttl(),
            100,
            10_000,
            5,
            1_200,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(third["cached"], false);
        assert_eq!(http.hit_methods().len(), 6);
        assert_eq!(
            store
                .quota_status("2026-03-16", test_limits())
                .unwrap()
                .counters
                .non_search
                .spent,
            6
        );
    }

    #[test]
    fn mid_chain_quota_exhaustion_before_playlist_items_does_not_call_youtube() {
        let store = temp_store();
        let http = FakeYoutube::ok();
        let req = prepare_channel_recent(&parse_args(json!({
            "for_handle": "@exampleEng",
            "max_results": 2
        })))
        .unwrap();

        // Budget of 1 allows channels.list, then refuses playlistItems.list before HTTP.
        let err = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            1,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            ToolError::QuotaExhausted {
                counter: "non_search",
                remaining: 0,
                cost: 1,
            }
        ));
        assert_eq!(http.hit_methods(), vec!["youtube.channels.list"]);
    }

    #[test]
    fn mid_chain_quota_exhaustion_before_videos_list_does_not_call_youtube() {
        let store = temp_store();
        let http = FakeYoutube::ok();
        let req = prepare_channel_recent(&parse_args(json!({
            "for_handle": "@exampleEng",
            "max_results": 3,
            "include_video_details": true
        })))
        .unwrap();

        // Budget of 2 allows channels.list + playlistItems.list, then refuses videos.list.
        let err = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            2,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            ToolError::QuotaExhausted {
                counter: "non_search",
                remaining: 0,
                cost: 1,
            }
        ));
        assert_eq!(
            http.hit_methods(),
            vec!["youtube.channels.list", "youtube.playlistItems.list"]
        );
    }

    #[test]
    fn empty_uploads_playlist_returns_empty_items_without_videos_list() {
        let store = temp_store();
        let http = FakeYoutube {
            channel: ChannelFixture::Ok,
            playlist: PlaylistFixture::Empty,
            hits: Mutex::new(Vec::new()),
        };
        let req = prepare_channel_recent(&parse_args(json!({
            "for_handle": "@exampleEng",
            "include_video_details": true
        })))
        .unwrap();

        let out = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(out["items"].as_array().unwrap().len(), 0);
        assert_eq!(out["has_more"], false);
        assert_eq!(
            http.hit_methods(),
            vec!["youtube.channels.list", "youtube.playlistItems.list"]
        );
        assert_eq!(
            store
                .quota_status("2026-03-16", test_limits())
                .unwrap()
                .counters
                .non_search
                .spent,
            2
        );
    }

    #[test]
    fn unknown_channel_returns_clean_error() {
        let store = temp_store();
        let http = FakeYoutube {
            channel: ChannelFixture::Empty,
            playlist: PlaylistFixture::Paged,
            hits: Mutex::new(Vec::new()),
        };
        let req = prepare_channel_recent(&parse_args(json!({
            "for_handle": "@doesNotExist"
        })))
        .unwrap();

        let err = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(matches!(err, ToolError::ChannelNotFound(ref s) if s == "@doesNotExist"));
        assert_eq!(http.hit_methods(), vec!["youtube.channels.list"]);
    }

    #[test]
    fn missing_uploads_playlist_returns_clean_error() {
        let store = temp_store();
        let http = FakeYoutube {
            channel: ChannelFixture::NoUploads,
            playlist: PlaylistFixture::Paged,
            hits: Mutex::new(Vec::new()),
        };
        let req = prepare_channel_recent(&parse_args(json!({
            "channel_id": "UC_no_uploads"
        })))
        .unwrap();

        let err = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(matches!(err, ToolError::MissingUploadsPlaylist(ref id) if id == "UC_no_uploads"));
        assert_eq!(http.hit_methods(), vec!["youtube.channels.list"]);
    }

    #[test]
    fn upstream_google_error_maps_cleanly_without_api_key_leakage_or_caching() {
        let store = temp_store();
        let http = FakeYoutube {
            channel: ChannelFixture::Ok,
            playlist: PlaylistFixture::GoogleError(include_str!(
                "../fixtures/youtube/error.quotaExceeded.json"
            )),
            hits: Mutex::new(Vec::new()),
        };
        let req = prepare_channel_recent(&parse_args(json!({
            "for_handle": "@exampleEng"
        })))
        .unwrap();

        let err = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap_err();
        let text = err.to_string();
        assert!(matches!(
            err,
            ToolError::Google {
                status: 403,
                ref reason
            } if reason == "quotaExceeded"
        ));
        assert!(text.contains("403"));
        assert!(text.contains("quotaExceeded"));
        assert!(!text.contains("AIza"));

        // Retry: channels.list was cached, but the Google error on playlistItems.list was NOT cached.
        let _ = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_100,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap_err();
        assert_eq!(
            http.hit_methods(),
            vec![
                "youtube.channels.list",
                "youtube.playlistItems.list",
                "youtube.playlistItems.list",
            ]
        );

        // Also verify upstream Google error on channels.list stops immediately without calling playlistItems.
        let store2 = temp_store();
        let http2 = FakeYoutube {
            channel: ChannelFixture::GoogleError(include_str!(
                "../fixtures/youtube/error.forbidden.json"
            )),
            playlist: PlaylistFixture::Paged,
            hits: Mutex::new(Vec::new()),
        };
        let err2 = execute_channel_recent(
            &store2,
            &http2,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap_err();
        let text2 = err2.to_string();
        assert!(matches!(err2, ToolError::Google { status: 403, .. }));
        assert!(text2.contains("403"));
        assert!(!text2.contains("AIza"));
        assert_eq!(http2.hit_methods(), vec!["youtube.channels.list"]);
    }

    #[test]
    fn channel_recent_shares_channel_cache_with_channels_list() {
        // Case 1: youtube_channels_list (default part) warms cache for youtube_channel_recent.
        let store1 = temp_store();
        let http1 = FakeYoutube::ok();
        let ch_req = prepare(Method::Channels, &json!({"id": "UC_example_1"}), 5).unwrap();
        let ch_resp = execute(
            &store1,
            &http1,
            ch_req,
            &ttl(),
            100,
            10_000,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(ch_resp["cached"], false);
        assert_eq!(http1.hit_methods(), vec!["youtube.channels.list"]);

        let recent_req = prepare_channel_recent(&parse_args(json!({
            "channel_id": "UC_example_1",
            "max_results": 2
        })))
        .unwrap();
        let recent_resp = execute_channel_recent(
            &store1,
            &http1,
            &recent_req,
            &ttl(),
            100,
            10_000,
            5,
            1_001,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(recent_resp["cached"], false); // playlistItems.list still missed
        assert_eq!(
            http1.hit_methods(),
            vec!["youtube.channels.list", "youtube.playlistItems.list"]
        );

        // Case 2: youtube_channel_recent warms cache for youtube_channels_list (default part).
        let store2 = temp_store();
        let http2 = FakeYoutube::ok();
        let _ = execute_channel_recent(
            &store2,
            &http2,
            &recent_req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        let ch_req2 = prepare(Method::Channels, &json!({"id": "UC_example_1"}), 5).unwrap();
        let ch_resp2 = execute(
            &store2,
            &http2,
            ch_req2,
            &ttl(),
            100,
            10_000,
            1_001,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(ch_resp2["cached"], true);
        assert_eq!(
            http2.hit_methods(),
            vec!["youtube.channels.list", "youtube.playlistItems.list"]
        );
    }

    #[test]
    fn channel_recent_uses_aligned_parts_for_channels_and_videos() {
        let store = temp_store();
        let http = FakeYoutube::ok();
        let req = prepare_channel_recent(&parse_args(json!({
            "for_handle": "@exampleEng",
            "max_results": 2,
            "include_video_details": true
        })))
        .unwrap();
        let _ = execute_channel_recent(
            &store,
            &http,
            &req,
            &ttl(),
            100,
            10_000,
            5,
            1_000,
            "2026-03-16",
            10_000,
            &mut Vec::new(),
        )
        .unwrap();

        let hits = http.hits.lock().unwrap();
        let ch_query = hits
            .iter()
            .find(|(m, _)| *m == Method::Channels)
            .map(|(_, q)| q)
            .expect("channels.list call recorded");
        assert_eq!(
            ch_query.get("part").map(String::as_str),
            Some("contentDetails,snippet,statistics")
        );

        let vid_query = hits
            .iter()
            .find(|(m, _)| *m == Method::Videos)
            .map(|(_, q)| q)
            .expect("videos.list call recorded");
        assert_eq!(
            vid_query.get("part").map(String::as_str),
            Some("contentDetails,statistics")
        );
    }
}
