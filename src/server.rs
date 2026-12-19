use crate::call::execute;
use crate::channel_recent::{
    execute_channel_recent, prepare_channel_recent, ChannelRecentArgs, ChannelRecentResult,
};
use crate::config::Config;
use crate::diagnostics::DiagnosticsReport;
use crate::error::ToolError;
use crate::resources::{
    build_diagnostics_snapshot, local_resources, read_diagnostics_resource,
    read_quota_status_resource, read_server_config_resource, DIAGNOSTICS_URI, QUOTA_STATUS_URI,
    SERVER_CONFIG_URI, STATIC_RESOURCE_TTL_MS,
};
use crate::store::{QuotaLimits, QuotaStatus, Store};
use crate::transcript::execute::{execute as transcript_execute, ReqwestTranscript};
use crate::transcript::model::{TranscriptOutput, TranscriptSlice};
use crate::youtube::{check_auth_only, prepare, Method, ReqwestYoutube};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use rmcp::handler::server::common::schema_for_output;
use rmcp::handler::server::prompt::PromptContext;
use rmcp::handler::server::router::prompt::PromptRouter;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::skill_catalog::SkillCatalog;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CacheScope, CallToolResult, CompleteRequestParams, CompleteResult, CompletionInfo,
    ContentBlock, DiscoverResult, GetPromptRequestParams, GetPromptResponse, GetSkillRequestParams,
    GetSkillResult, Implementation, ListPromptsResult, ListResourcesResult, ListSkillsResult,
    ListToolsResult, PaginatedRequestParams, ReadResourceDirectoryRequestParams,
    ReadResourceDirectoryResult, ReadResourceRequestParams, ReadResourceResponse, Reference,
    ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::{tool, tool_handler, tool_router, RoleServer, ServerHandler};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Turn tool args into the JSON `prepare` reads. Unset typed fields are omitted
/// (not null) because `prepare` treats any present key as set.
fn to_args(args: &impl Serialize) -> Result<Value, rmcp::ErrorData> {
    serde_json::to_value(args).map_err(|e| rmcp::ErrorData::internal_error(e.to_string(), None))
}

fn tool_error_result(tool: &'static str, err: ToolError) -> CallToolResult {
    let message = err.to_string();
    tracing::debug!(tool, kind = err.kind(), error = %message, "tool error");
    CallToolResult::error(vec![ContentBlock::text(message)])
}

/// Convert a UTC timestamp to YouTube's Pacific Time quota day (`YYYY-MM-DD`).
fn quota_day_for_timestamp(ts: Timestamp) -> Result<String, ToolError> {
    let tz = TimeZone::get("America/Los_Angeles").map_err(|e| ToolError::Store(e.to_string()))?;
    Ok(ZonedDateTime::new(ts, tz).date().to_string())
}

#[derive(Clone)]
pub struct YoutubeServer {
    config: Config,
    store: std::sync::Arc<Mutex<Store>>,
    http: std::sync::Arc<ReqwestYoutube>,
    transcript_http: Option<std::sync::Arc<ReqwestTranscript>>,
    instructions: String,
    tool_router: ToolRouter<Self>,
    prompt_router: PromptRouter<Self>,
    skills: Option<Arc<SkillCatalog>>,
}

impl YoutubeServer {
    pub fn new(
        config: Config,
        store: Store,
        http: ReqwestYoutube,
        transcript_http: Option<ReqwestTranscript>,
        instructions: String,
    ) -> Self {
        let mut tool_router = Self::data_api_router() + Self::status_router();
        if config.enable_transcript {
            tool_router += Self::transcript_router();
        }
        Self {
            config,
            store: std::sync::Arc::new(Mutex::new(store)),
            http: std::sync::Arc::new(http),
            transcript_http: transcript_http.map(std::sync::Arc::new),
            instructions,
            tool_router,
            prompt_router: crate::mcp_prompts::build_prompt_router(),
            skills: None,
        }
    }

    pub(crate) fn config(&self) -> &Config {
        &self.config
    }

    pub(crate) fn store(&self) -> &Arc<Mutex<Store>> {
        &self.store
    }

    /// Attach a loaded `SkillCatalog` for SEP-2640 `skills/*` and `skill://*` resources.
    pub fn with_skills(mut self, skills: Arc<SkillCatalog>) -> Self {
        self.skills = Some(skills);
        self
    }

    /// Patch tool descriptions on `tool_router.map` from runtime `prompts/tools/*.md` files.
    pub fn with_tool_descriptions(mut self, descriptions: BTreeMap<String, String>) -> Self {
        for (name, desc) in descriptions {
            if let Some(route) = self.tool_router.map.get_mut(name.as_str()) {
                route.attr.description = Some(desc.into());
            }
        }
        self
    }

    /// Blocking: SQLite and reqwest::blocking. Call only from spawn_blocking.
    fn run(&self, method: Method, args: Value) -> Result<Value, ToolError> {
        let started = Instant::now();
        let request = prepare(method, &args, self.config.max_pages_hard_cap)?;
        let bypass_cache = request.bypass_cache;
        let compact = request.compact;
        let tz =
            TimeZone::get("America/Los_Angeles").map_err(|e| ToolError::Store(e.to_string()))?;
        let now_zoned = ZonedDateTime::now().with_time_zone(tz);
        let today = now_zoned.date().to_string();
        let now = now_zoned.timestamp().as_second();
        let lock_start = Instant::now();
        let store = self
            .store
            .lock()
            .map_err(|e| ToolError::Store(e.to_string()))?;
        let hold_start = Instant::now();
        let mut perf_sink = Vec::new();
        crate::perf::observe(
            &mut perf_sink,
            method.tool_name(),
            "store_lock",
            lock_start,
            None,
            false,
        );
        let result = execute(
            &store,
            self.http.as_ref(),
            request,
            &self.config.ttl_seconds,
            self.config.search_budget,
            self.config.non_search_budget,
            now,
            &today,
            self.config.max_entries,
            &mut perf_sink,
        );
        crate::perf::observe(
            &mut perf_sink,
            method.tool_name(),
            "total",
            started,
            result
                .as_ref()
                .ok()
                .and_then(|out| out.get("cached").and_then(Value::as_bool)),
            bypass_cache,
        );
        let _ = store.record_perf_batch(&perf_sink);
        perf_sink.clear();
        let out = result?;
        let cached = out.get("cached").and_then(Value::as_bool);
        let response_bytes = out.to_string().len();
        tracing::debug!(
            tool = method.tool_name(),
            cached = ?cached,
            bypass_cache,
            compact,
            response_bytes,
            "tool call"
        );
        let _ = store.record_tool_call(method.tool_name(), cached, bypass_cache, response_bytes);
        crate::perf::observe(
            &mut perf_sink,
            method.tool_name(),
            "store_hold",
            hold_start,
            None,
            false,
        );
        let _ = store.record_perf_batch(&perf_sink);
        Ok(out)
    }

    /// Blocking, like `run`: call only from spawn_blocking.
    fn run_channel_recent(&self, args: ChannelRecentArgs) -> Result<Value, ToolError> {
        let started = Instant::now();
        let request = prepare_channel_recent(&args)?;
        let tz =
            TimeZone::get("America/Los_Angeles").map_err(|e| ToolError::Store(e.to_string()))?;
        let now_zoned = ZonedDateTime::now().with_time_zone(tz);
        let today = now_zoned.date().to_string();
        let now = now_zoned.timestamp().as_second();
        let lock_start = Instant::now();
        let store = self
            .store
            .lock()
            .map_err(|e| ToolError::Store(e.to_string()))?;
        let hold_start = Instant::now();
        let mut perf_sink = Vec::new();
        crate::perf::observe(
            &mut perf_sink,
            "youtube_channel_recent",
            "store_lock",
            lock_start,
            None,
            false,
        );
        let result = execute_channel_recent(
            &store,
            self.http.as_ref(),
            &request,
            &self.config.ttl_seconds,
            self.config.search_budget,
            self.config.non_search_budget,
            self.config.max_pages_hard_cap,
            now,
            &today,
            self.config.max_entries,
            &mut perf_sink,
        );
        crate::perf::observe(
            &mut perf_sink,
            "youtube_channel_recent",
            "total",
            started,
            result
                .as_ref()
                .ok()
                .and_then(|out| out.get("cached").and_then(Value::as_bool)),
            request.bypass_cache,
        );
        let _ = store.record_perf_batch(&perf_sink);
        perf_sink.clear();
        let out = result?;
        let cached = out.get("cached").and_then(Value::as_bool);
        let response_bytes = out.to_string().len();
        tracing::debug!(
            tool = "youtube_channel_recent",
            cached = ?cached,
            bypass_cache = request.bypass_cache,
            include_video_details = request.include_video_details,
            include_description = request.include_description,
            response_bytes,
            "tool call"
        );
        let _ = store.record_tool_call(
            "youtube_channel_recent",
            cached,
            request.bypass_cache,
            response_bytes,
        );
        crate::perf::observe(
            &mut perf_sink,
            "youtube_channel_recent",
            "store_hold",
            hold_start,
            None,
            false,
        );
        let _ = store.record_perf_batch(&perf_sink);
        Ok(out)
    }

    fn record_error(&self, tool: &'static str, kind: &'static str) {
        if let Ok(store) = self.store.lock() {
            let _ = store.record_tool_error(tool, kind);
        }
    }

    async fn finish_channel_recent(
        &self,
        args: ChannelRecentArgs,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let this = self.clone();
        let outcome = tokio::task::spawn_blocking(move || this.run_channel_recent(args))
            .await
            .map_err(|err| rmcp::ErrorData::internal_error(err.to_string(), None))?;
        match outcome {
            Ok(body) => Ok(CallToolResult::structured(body)),
            Err(err) => {
                self.record_error("youtube_channel_recent", err.kind());
                Ok(tool_error_result("youtube_channel_recent", err))
            }
        }
    }

    /// Blocking, like `run`: call only from spawn_blocking.
    fn run_transcript(&self, args: TranscriptArgs) -> Result<Value, ToolError> {
        let started = Instant::now();
        let prepared = prepare_transcript(&args)?;
        // Tool `lang` wins; otherwise DEFAULT_TRANSCRIPT_LANGUAGE when set.
        let lang = prepared
            .lang
            .or_else(|| self.config.transcript_default_lang.clone());
        let tz =
            TimeZone::get("America/Los_Angeles").map_err(|e| ToolError::Store(e.to_string()))?;
        let now_zoned = ZonedDateTime::now().with_time_zone(tz);
        let today = now_zoned.date().to_string();
        let now = now_zoned.timestamp().as_second();
        let lock_start = Instant::now();
        let store = self
            .store
            .lock()
            .map_err(|e| ToolError::Store(e.to_string()))?;
        let hold_start = Instant::now();
        let mut perf_sink = Vec::new();
        crate::perf::observe(
            &mut perf_sink,
            "youtube_transcript",
            "store_lock",
            lock_start,
            None,
            false,
        );
        let result = match self.transcript_http.as_ref() {
            None => Err(ToolError::Store(
                "transcript tool is disabled (ENABLE_MCP_TRANSCRIPT)".into(),
            )),
            Some(http) => transcript_execute(
                &store,
                http.as_ref(),
                &prepared.video_id,
                lang.as_deref(),
                prepared.format.as_deref(),
                prepared.bypass_cache,
                &prepared.slice,
                self.config.transcript_max_inline_chars,
                self.config.ttl_seconds.transcript,
                self.config.transcript_budget,
                now,
                &today,
                self.config.max_entries,
                &mut perf_sink,
            ),
        };
        crate::perf::observe(
            &mut perf_sink,
            "youtube_transcript",
            "total",
            started,
            result
                .as_ref()
                .ok()
                .and_then(|out| out.get("cached").and_then(Value::as_bool)),
            prepared.bypass_cache,
        );
        let _ = store.record_perf_batch(&perf_sink);
        perf_sink.clear();
        let out = result?;
        let cached = out.get("cached").and_then(Value::as_bool);
        let response_bytes = out.to_string().len();
        tracing::debug!(
            tool = "youtube_transcript",
            cached = ?cached,
            bypass_cache = prepared.bypass_cache,
            response_bytes,
            "tool call"
        );
        let _ = store.record_tool_call(
            "youtube_transcript",
            cached,
            prepared.bypass_cache,
            response_bytes,
        );
        crate::perf::observe(
            &mut perf_sink,
            "youtube_transcript",
            "store_hold",
            hold_start,
            None,
            false,
        );
        let _ = store.record_perf_batch(&perf_sink);
        Ok(out)
    }

    async fn finish_transcript(
        &self,
        args: TranscriptArgs,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let this = self.clone();
        let outcome = tokio::task::spawn_blocking(move || this.run_transcript(args))
            .await
            .map_err(|err| rmcp::ErrorData::internal_error(err.to_string(), None))?;
        match outcome {
            Ok(body) => Ok(CallToolResult::structured(body)),
            Err(err) => {
                self.record_error("youtube_transcript", err.kind());
                Ok(tool_error_result("youtube_transcript", err))
            }
        }
    }

    /// Blocking: read-only SQLite lookup, zero external HTTP calls. Call only from spawn_blocking.
    fn run_quota_status(&self, args: QuotaStatusArgs) -> Result<Value, ToolError> {
        self.run_quota_status_at(&args, Timestamp::now())
    }

    fn run_quota_status_at(
        &self,
        args: &QuotaStatusArgs,
        ts: Timestamp,
    ) -> Result<Value, ToolError> {
        let started = Instant::now();
        prepare_quota_status(args)?;
        let today = quota_day_for_timestamp(ts)?;
        let store = self
            .store
            .lock()
            .map_err(|e| ToolError::Store(e.to_string()))?;
        let status = store.quota_status(
            &today,
            QuotaLimits {
                search_budget: self.config.search_budget,
                non_search_budget: self.config.non_search_budget,
                transcript_budget: self.config.transcript_budget,
                transcript_enabled: self.config.enable_transcript,
                max_entries: self.config.max_entries,
            },
        )?;
        let mut perf_sink = Vec::new();
        crate::perf::observe(
            &mut perf_sink,
            "youtube_quota_status",
            "total",
            started,
            None,
            false,
        );
        let _ = store.record_perf_batch(&perf_sink);
        tracing::debug!(
            tool = "youtube_quota_status",
            quota_day = %status.quota_day,
            cache_entries = status.cache.entries,
            "quota status"
        );
        serde_json::to_value(status).map_err(|e| ToolError::Store(e.to_string()))
    }

    async fn finish_quota_status(
        &self,
        args: QuotaStatusArgs,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let this = self.clone();
        let outcome = tokio::task::spawn_blocking(move || this.run_quota_status(args))
            .await
            .map_err(|err| rmcp::ErrorData::internal_error(err.to_string(), None))?;
        match outcome {
            Ok(body) => Ok(CallToolResult::structured(body)),
            Err(err) => {
                self.record_error("youtube_quota_status", err.kind());
                Ok(tool_error_result("youtube_quota_status", err))
            }
        }
    }

    /// Blocking: read-only SQLite diagnostics & recommendations, zero network calls.
    fn run_diagnostics(&self, args: DiagnosticsArgs) -> Result<Value, ToolError> {
        let started = Instant::now();
        prepare_diagnostics(&args)?;
        let store = self
            .store
            .lock()
            .map_err(|e| ToolError::Store(e.to_string()))?;
        let report = build_diagnostics_snapshot(&store, &self.config)?;
        let mut perf_sink = Vec::new();
        crate::perf::observe(
            &mut perf_sink,
            "youtube_diagnostics",
            "total",
            started,
            None,
            false,
        );
        let _ = store.record_perf_batch(&perf_sink);
        serde_json::to_value(report).map_err(|e| ToolError::Store(e.to_string()))
    }

    async fn finish_diagnostics(
        &self,
        args: DiagnosticsArgs,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        let this = self.clone();
        let outcome = tokio::task::spawn_blocking(move || this.run_diagnostics(args))
            .await
            .map_err(|err| rmcp::ErrorData::internal_error(err.to_string(), None))?;
        match outcome {
            Ok(body) => Ok(CallToolResult::structured(body)),
            Err(err) => {
                self.record_error("youtube_diagnostics", err.kind());
                Ok(tool_error_result("youtube_diagnostics", err))
            }
        }
    }

    /// Tool failures return Ok(error result) so the agent sees the message;
    /// only a panicked worker becomes a protocol error.
    async fn finish(&self, method: Method, args: Value) -> Result<CallToolResult, rmcp::ErrorData> {
        let this = self.clone();
        let outcome = tokio::task::spawn_blocking(move || this.run(method, args))
            .await
            .map_err(|err| rmcp::ErrorData::internal_error(err.to_string(), None))?;
        match outcome {
            Ok(body) => Ok(CallToolResult::structured(body)),
            Err(err) => {
                let tool = method.tool_name();
                self.record_error(tool, err.kind());
                Ok(tool_error_result(tool, err))
            }
        }
    }
}

/// Shared output envelope for the 5 YouTube Data API v3 passthrough tools.
/// Additional top-level YouTube response fields (`etag`, `regionCode`, etc.) are preserved.
#[derive(Debug, Serialize, JsonSchema)]
#[schemars(extend("additionalProperties" = true))]
struct DataApiListOutput {
    /// YouTube Data API list response kind (e.g. `youtube#searchListResponse`).
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    /// Merged result items across fetched pages.
    items: Vec<Value>,
    /// True only if every fetched page hit the local SQLite cache.
    cached: bool,
    /// Token for fetching the next page when more results remain.
    #[serde(rename = "nextPageToken", skip_serializing_if = "Option::is_none")]
    next_page_token: Option<String>,
    /// Advisory note emitted when `nextPageToken` is present.
    #[serde(skip_serializing_if = "Option::is_none")]
    quota_note: Option<String>,
    /// Pagination summary (`totalResults`, `resultsPerPage`), when provided by YouTube.
    #[serde(rename = "pageInfo", skip_serializing_if = "Option::is_none")]
    page_info: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct SearchArgs {
    /// Every key not declared as a field here (auth-only, camelCase, typos, videos paging).
    /// Hidden from the schema but kept, null included, so `prepare` can refuse it.
    #[serde(flatten)]
    #[schemars(skip)]
    extra: Map<String, Value>,
    /// Search query string (required unless filtering by another selector).
    #[serde(skip_serializing_if = "Option::is_none")]
    q: Option<String>,
    /// Comma-separated resource parts (default `snippet`; valid: `snippet`).
    #[serde(skip_serializing_if = "Option::is_none")]
    part: Option<String>,
    /// Comma-separated resource types to search: `video`, `channel`, or `playlist`.
    #[serde(rename = "type")]
    #[serde(skip_serializing_if = "Option::is_none")]
    type_: Option<String>,
    /// Result sort order: `relevance` (default), `date`, `rating`, `title`, `videoCount`, or `viewCount`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("enum" = ["relevance", "date", "rating", "title", "videoCount", "viewCount"]))]
    order: Option<String>,
    /// Restrict results to a single public channel id (`UC...`).
    #[serde(skip_serializing_if = "Option::is_none")]
    channel_id: Option<String>,
    /// RFC 3339 timestamp lower bound (e.g. `2026-01-01T00:00:00Z`).
    #[serde(skip_serializing_if = "Option::is_none")]
    published_after: Option<String>,
    /// RFC 3339 timestamp upper bound (e.g. `2026-12-31T23:59:59Z`).
    #[serde(skip_serializing_if = "Option::is_none")]
    published_before: Option<String>,
    /// Filter by video length (requires `type=video`): `any`, `short`, `medium`, or `long`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("enum" = ["any", "short", "medium", "long"]))]
    video_duration: Option<String>,
    /// ISO 3166-1 alpha-2 country code (e.g. `US`).
    #[serde(skip_serializing_if = "Option::is_none")]
    region_code: Option<String>,
    /// ISO 639-1 language code for relevance ranking (e.g. `en`).
    #[serde(skip_serializing_if = "Option::is_none")]
    relevance_language: Option<String>,
    /// Content filtering level: `moderate` (default), `none`, or `strict`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("enum" = ["moderate", "none", "strict"]))]
    safe_search: Option<String>,
    /// Page token from a previous response's `nextPageToken`.
    #[serde(skip_serializing_if = "Option::is_none")]
    page_token: Option<String>,
    /// Results per page (1-50, default 25).
    #[serde(skip_serializing_if = "Option::is_none")]
    max_results: Option<u32>,
    /// Maximum pages to fetch and merge in one call (1-5, default 1).
    #[serde(skip_serializing_if = "Option::is_none")]
    max_pages: Option<u32>,
    /// When true, skip SQLite cache reads and refresh cached entries (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    bypass_cache: Option<bool>,
    /// When true, strip verbose fields (etag, snippet.localized, multiple thumbnail sizes, tags, description) on read while sharing the same cache row (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    compact: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct VideosArgs {
    /// Every key not declared as a field here (auth-only, camelCase, typos, videos paging).
    /// Hidden from the schema but kept, null included, so `prepare` can refuse it.
    #[serde(flatten)]
    #[schemars(skip)]
    extra: Map<String, Value>,
    /// Comma-separated public video ids (1-50 ids, required).
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    /// Comma-separated resource parts (default `snippet,contentDetails,statistics`; valid public parts: `id`, `snippet`, `contentDetails`, `statistics`, `status`, `player`, `topicDetails`, `recordingDetails`, `liveStreamingDetails`, `localizations`). Omit `snippet` (e.g. `contentDetails,statistics`) when descriptions are not needed.
    #[serde(skip_serializing_if = "Option::is_none")]
    part: Option<String>,
    /// BCP-47 language code for localized metadata (e.g. `en`).
    #[serde(skip_serializing_if = "Option::is_none")]
    hl: Option<String>,
    /// When true, skip SQLite cache reads and refresh cached entries (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    bypass_cache: Option<bool>,
    /// When true, strip verbose fields (etag, snippet.localized, multiple thumbnail sizes, tags, description) on read while sharing the same cache row (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    compact: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct ChannelsArgs {
    /// Every key not declared as a field here (auth-only, camelCase, typos, videos paging).
    /// Hidden from the schema but kept, null included, so `prepare` can refuse it.
    #[serde(flatten)]
    #[schemars(skip)]
    extra: Map<String, Value>,
    /// Comma-separated public channel ids (`UC...`). Provide one of `id`, `for_handle`, or `for_username`.
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    /// Public YouTube handle (e.g. `@aiDotEngineer`). Provide one of `id`, `for_handle`, or `for_username`.
    #[serde(skip_serializing_if = "Option::is_none")]
    for_handle: Option<String>,
    /// Legacy YouTube username. Provide one of `id`, `for_handle`, or `for_username`.
    #[serde(skip_serializing_if = "Option::is_none")]
    for_username: Option<String>,
    /// Comma-separated resource parts (default `snippet,contentDetails,statistics`; valid public parts: `id`, `snippet`, `contentDetails`, `statistics`, `status`, `brandingSettings`, `topicDetails`, `localizations`).
    #[serde(skip_serializing_if = "Option::is_none")]
    part: Option<String>,
    /// BCP-47 language code for localized metadata (e.g. `en`).
    #[serde(skip_serializing_if = "Option::is_none")]
    hl: Option<String>,
    /// Results per page (1-50, default 25).
    #[serde(skip_serializing_if = "Option::is_none")]
    max_results: Option<u32>,
    /// Maximum pages to fetch and merge in one call (1-5, default 1).
    #[serde(skip_serializing_if = "Option::is_none")]
    max_pages: Option<u32>,
    /// Page token from a previous response's `nextPageToken`.
    #[serde(skip_serializing_if = "Option::is_none")]
    page_token: Option<String>,
    /// When true, skip SQLite cache reads and refresh cached entries (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    bypass_cache: Option<bool>,
    /// When true, strip verbose fields (etag, snippet.localized, multiple thumbnail sizes, tags, description) on read while sharing the same cache row (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    compact: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct PlaylistsArgs {
    /// Every key not declared as a field here (auth-only, camelCase, typos, videos paging).
    /// Hidden from the schema but kept, null included, so `prepare` can refuse it.
    #[serde(flatten)]
    #[schemars(skip)]
    extra: Map<String, Value>,
    /// Comma-separated public playlist ids (`PL...`). Provide one of `id` or `channel_id`.
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    /// Public channel id (`UC...`) whose public playlists to list. Provide one of `id` or `channel_id`.
    #[serde(skip_serializing_if = "Option::is_none")]
    channel_id: Option<String>,
    /// Comma-separated resource parts (default `snippet,contentDetails`; valid public parts: `id`, `snippet`, `contentDetails`, `status`, `player`, `localizations`).
    #[serde(skip_serializing_if = "Option::is_none")]
    part: Option<String>,
    /// BCP-47 language code for localized metadata (e.g. `en`).
    #[serde(skip_serializing_if = "Option::is_none")]
    hl: Option<String>,
    /// Results per page (1-50, default 25).
    #[serde(skip_serializing_if = "Option::is_none")]
    max_results: Option<u32>,
    /// Maximum pages to fetch and merge in one call (1-5, default 1).
    #[serde(skip_serializing_if = "Option::is_none")]
    max_pages: Option<u32>,
    /// Page token from a previous response's `nextPageToken`.
    #[serde(skip_serializing_if = "Option::is_none")]
    page_token: Option<String>,
    /// When true, skip SQLite cache reads and refresh cached entries (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    bypass_cache: Option<bool>,
    /// When true, strip verbose fields (etag, snippet.localized, multiple thumbnail sizes, tags, description) on read while sharing the same cache row (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    compact: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct PlaylistItemsArgs {
    /// Every key not declared as a field here (auth-only, camelCase, typos, videos paging).
    /// Hidden from the schema but kept, null included, so `prepare` can refuse it.
    #[serde(flatten)]
    #[schemars(skip)]
    extra: Map<String, Value>,
    /// Public playlist id (`PL...` or `UU...`, required).
    #[serde(skip_serializing_if = "Option::is_none")]
    playlist_id: Option<String>,
    /// Optional video id filter within the playlist.
    #[serde(skip_serializing_if = "Option::is_none")]
    video_id: Option<String>,
    /// Comma-separated resource parts (default `snippet,contentDetails`; valid public parts: `id`, `snippet`, `contentDetails`, `status`).
    #[serde(skip_serializing_if = "Option::is_none")]
    part: Option<String>,
    /// Results per page (1-50, default 25).
    #[serde(skip_serializing_if = "Option::is_none")]
    max_results: Option<u32>,
    /// Maximum pages to fetch and merge in one call (1-5, default 1).
    #[serde(skip_serializing_if = "Option::is_none")]
    max_pages: Option<u32>,
    /// Page token from a previous response's `nextPageToken`.
    #[serde(skip_serializing_if = "Option::is_none")]
    page_token: Option<String>,
    /// When true, skip SQLite cache reads and refresh cached entries (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    bypass_cache: Option<bool>,
    /// When true, strip verbose fields (etag, snippet.localized, multiple thumbnail sizes, tags, description) on read while sharing the same cache row (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    compact: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
struct TranscriptArgs {
    /// Any key not declared here. Hidden from the schema, kept so it can be refused.
    #[serde(flatten)]
    #[schemars(skip)]
    extra: Map<String, Value>,
    /// Public YouTube video id (11 characters, required).
    #[serde(skip_serializing_if = "Option::is_none")]
    video_id: Option<String>,
    /// Preferred BCP-47 caption language code (e.g. `en`); defaults to `DEFAULT_TRANSCRIPT_LANGUAGE` or YouTube's track order.
    #[serde(skip_serializing_if = "Option::is_none")]
    lang: Option<String>,
    /// Output format: `text` (default), `srt`, or `vtt`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schemars(extend("enum" = ["text", "srt", "vtt"]))]
    format: Option<String>,
    /// Optional start timestamp filter in milliseconds (inclusive of overlapping cues).
    #[serde(skip_serializing_if = "Option::is_none")]
    start_ms: Option<u64>,
    /// Optional end timestamp filter in milliseconds (exclusive of cues starting at or after `end_ms`).
    #[serde(skip_serializing_if = "Option::is_none")]
    end_ms: Option<u64>,
    /// Optional maximum output characters per chunk (must be > 0); overrides `transcript_max_inline_chars`.
    #[serde(skip_serializing_if = "Option::is_none")]
    max_chars: Option<usize>,
    /// Pagination cursor (`next_cursor` from a previous chunked response, e.g. `cue:42`).
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<String>,
    /// When true, bypass the 30-day SQLite transcript cache and re-fetch (default false).
    #[serde(skip_serializing_if = "Option::is_none")]
    bypass_cache: Option<bool>,
}

#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
struct QuotaStatusArgs {
    /// Any key not declared here. Hidden from the schema, kept so it can be refused.
    #[serde(flatten)]
    #[schemars(skip)]
    extra: Map<String, Value>,
}

fn prepare_quota_status(args: &QuotaStatusArgs) -> Result<(), ToolError> {
    check_auth_only(&args.extra)?;
    if let Some(name) = args.extra.keys().next() {
        return Err(ToolError::UnknownParam(name.clone()));
    }
    Ok(())
}

#[derive(Debug, Default, Serialize, Deserialize, JsonSchema)]
struct DiagnosticsArgs {
    /// Any key not declared here. Hidden from the schema, kept so it can be refused.
    #[serde(flatten)]
    #[schemars(skip)]
    extra: Map<String, Value>,
}

fn prepare_diagnostics(args: &DiagnosticsArgs) -> Result<(), ToolError> {
    check_auth_only(&args.extra)?;
    if let Some(name) = args.extra.keys().next() {
        return Err(ToolError::UnknownParam(name.clone()));
    }
    Ok(())
}

#[derive(Debug)]
struct PreparedTranscript {
    video_id: String,
    lang: Option<String>,
    format: Option<String>,
    bypass_cache: bool,
    slice: TranscriptSlice,
}

/// Format and id shape are validated later by `execute`.
fn prepare_transcript(args: &TranscriptArgs) -> Result<PreparedTranscript, ToolError> {
    check_auth_only(&args.extra)?;
    if let Some(name) = args.extra.keys().next() {
        return Err(ToolError::UnknownParam(name.clone()));
    }
    let video_id = args
        .video_id
        .clone()
        .filter(|id| !id.is_empty())
        .ok_or(ToolError::MissingSelector("video_id"))?;
    Ok(PreparedTranscript {
        video_id,
        lang: args.lang.clone(),
        format: args.format.clone(),
        bypass_cache: args.bypass_cache.unwrap_or(false),
        slice: TranscriptSlice {
            start_ms: args.start_ms,
            end_ms: args.end_ms,
            max_chars: args.max_chars,
            cursor: args.cursor.clone(),
        },
    })
}

#[tool_router(router = data_api_router)]
impl YoutubeServer {
    #[tool(
        name = "youtube_search",
        title = "YouTube Search",
        description = "Use to find public videos, channels, or playlists by words. Do not use when you already have an id. Quota: 1 search per live page.",
        output_schema = schema_for_output::<DataApiListOutput>(),
        annotations(
            title = "YouTube Search",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn youtube_search(
        &self,
        Parameters(args): Parameters<SearchArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        self.finish(Method::Search, to_args(&args)?).await
    }

    #[tool(
        name = "youtube_videos_list",
        title = "YouTube Video Details",
        description = "Use for details about known video ids. Do not use for discovery or pass paging args. Quota: 1 non_search per live call.",
        output_schema = schema_for_output::<DataApiListOutput>(),
        annotations(
            title = "YouTube Video Details",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn youtube_videos_list(
        &self,
        Parameters(args): Parameters<VideosArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        self.finish(Method::Videos, to_args(&args)?).await
    }

    #[tool(
        name = "youtube_channels_list",
        title = "YouTube Channel Details",
        description = "Use for channel metadata and uploads playlist ids via id, handle, or username. Do not use to search by topic. Quota: 1 non_search per live page.",
        output_schema = schema_for_output::<DataApiListOutput>(),
        annotations(
            title = "YouTube Channel Details",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn youtube_channels_list(
        &self,
        Parameters(args): Parameters<ChannelsArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        self.finish(Method::Channels, to_args(&args)?).await
    }

    #[tool(
        name = "youtube_playlists_list",
        title = "YouTube Playlists",
        description = "Use for playlist metadata by playlist or channel id. Do not use to list a playlist's videos. Quota: 1 non_search per live page.",
        output_schema = schema_for_output::<DataApiListOutput>(),
        annotations(
            title = "YouTube Playlists",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn youtube_playlists_list(
        &self,
        Parameters(args): Parameters<PlaylistsArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        self.finish(Method::Playlists, to_args(&args)?).await
    }

    #[tool(
        name = "youtube_playlist_items_list",
        title = "YouTube Playlist Items",
        description = "Use to list videos inside a known playlist. Do not use for playlist metadata or discovery. Quota: 1 non_search per live page.",
        output_schema = schema_for_output::<DataApiListOutput>(),
        annotations(
            title = "YouTube Playlist Items",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn youtube_playlist_items_list(
        &self,
        Parameters(args): Parameters<PlaylistItemsArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        self.finish(Method::PlaylistItems, to_args(&args)?).await
    }

    #[tool(
        name = "youtube_channel_recent",
        title = "YouTube Recent Channel Uploads",
        description = "Use to list recent uploads for a channel by channel_id or for_handle, with optional published_after cutoff and video details enrichment. Do not use for keyword search across YouTube or arbitrary playlists. Quota: 1-3 non_search calls uncached (0 on cache hit); never spends search.",
        output_schema = schema_for_output::<ChannelRecentResult>(),
        annotations(
            title = "YouTube Recent Channel Uploads",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn youtube_channel_recent(
        &self,
        Parameters(args): Parameters<ChannelRecentArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        self.finish_channel_recent(args).await
    }
}

#[tool_router(router = status_router)]
impl YoutubeServer {
    #[tool(
        name = "youtube_quota_status",
        title = "YouTube Quota & Cache Status",
        description = "Use to inspect today's PT quota day, remaining local daily budgets (search, non_search, transcript), and SQLite cache entry count before running calls. Do not use to query Google Cloud Monitoring or fetch YouTube data. Quota: 0 (read-only local SQLite check, zero network calls).",
        output_schema = schema_for_output::<QuotaStatus>(),
        annotations(
            title = "YouTube Quota & Cache Status",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn youtube_quota_status(
        &self,
        Parameters(args): Parameters<QuotaStatusArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        self.finish_quota_status(args).await
    }

    #[tool(
        name = "youtube_diagnostics",
        title = "YouTube Diagnostics & Optimization Advisor",
        description = "Use to inspect local SQLite cache hit/miss rates, payload sizes, error counts, and actionable optimization recommendations. Do not use to fetch YouTube data. Quota: 0 (read-only local SQLite check, zero network calls).",
        output_schema = schema_for_output::<DiagnosticsReport>(),
        annotations(
            title = "YouTube Diagnostics & Optimization Advisor",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn youtube_diagnostics(
        &self,
        Parameters(args): Parameters<DiagnosticsArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        self.finish_diagnostics(args).await
    }
}

#[tool_router(router = transcript_router)]
impl YoutubeServer {
    #[tool(
        name = "youtube_transcript",
        title = "YouTube Transcript (Experimental)",
        description = "Experimental: public Show transcript text or an SRT/VTT caption file. Unofficial and undocumented — not a Data API method; can break. Do not use for discovery or captions.download. Quota: 1 local transcript fetch; cached for 30 days by default (repeat costs 0; bypass_cache: true refreshes).",
        output_schema = schema_for_output::<TranscriptOutput>(),
        annotations(
            title = "YouTube Transcript (Experimental)",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn youtube_transcript(
        &self,
        Parameters(args): Parameters<TranscriptArgs>,
    ) -> Result<CallToolResult, rmcp::ErrorData> {
        self.finish_transcript(args).await
    }
}

/// Default SEP-2549 cache TTL (5 minutes) for static server discovery and catalogs.
pub const STATIC_CATALOG_TTL_MS: u64 = STATIC_RESOURCE_TTL_MS;

#[tool_handler(router = self.tool_router)]
impl ServerHandler for YoutubeServer {
    fn get_info(&self) -> ServerConfig {
        let server_info = Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
            .with_title("YouTube Read-Only MCP")
            .with_description(env!("CARGO_PKG_DESCRIPTION"))
            .with_website_url("https://github.com/AdrianBinDC/yt-rust-mcp");
        ServerConfig::new(
            ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_skills_with_directory_read()
                .enable_prompts()
                .enable_completions()
                .build(),
        )
        .with_server_info(server_info)
        .with_instructions(self.instructions.clone())
    }

    fn discover(
        &self,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<DiscoverResult, rmcp::ErrorData>> + Send + '_
    {
        std::future::ready(Ok(DiscoverResult::from_server_info(
            self.supported_protocol_versions().into_owned(),
            self.get_info(),
        )
        .with_ttl_ms(STATIC_CATALOG_TTL_MS)
        .with_cache_scope(CacheScope::Public)))
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, rmcp::ErrorData> {
        Ok(ListToolsResult::with_all_items(self.tool_router.list_all())
            .with_ttl_ms(STATIC_CATALOG_TTL_MS)
            .with_cache_scope(CacheScope::Public))
    }

    async fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListPromptsResult, rmcp::ErrorData> {
        Ok(
            ListPromptsResult::with_all_items(self.prompt_router.list_all())
                .with_ttl_ms(STATIC_CATALOG_TTL_MS)
                .with_cache_scope(CacheScope::Public),
        )
    }

    async fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<GetPromptResponse, rmcp::ErrorData> {
        let prompt_context = PromptContext::new(self, request.name, request.arguments, context);
        self.prompt_router.get_prompt(prompt_context).await
    }

    async fn complete(
        &self,
        request: CompleteRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CompleteResult, rmcp::ErrorData> {
        let values = match &request.r#ref {
            Reference::Prompt(prompt_ref) => crate::mcp_prompts::complete_prompt_arg(
                &prompt_ref.name,
                &request.argument.name,
                &request.argument.value,
            ),
            _ => Vec::new(),
        };
        let info = CompletionInfo::with_all_values(values)
            .map_err(|e| rmcp::ErrorData::internal_error(e, None))?;
        Ok(CompleteResult::new(info))
    }

    async fn list_skills(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListSkillsResult, rmcp::ErrorData> {
        let result = match &self.skills {
            Some(catalog) => catalog.list_skills(),
            None => ListSkillsResult::default(),
        };
        Ok(result
            .with_ttl_ms(STATIC_RESOURCE_TTL_MS)
            .with_cache_scope(CacheScope::Public))
    }

    async fn get_skill(
        &self,
        request: GetSkillRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<GetSkillResult, rmcp::ErrorData> {
        match &self.skills {
            Some(catalog) => catalog.get_skill(&request.uri),
            None => Err(rmcp::ErrorData::invalid_params(
                format!("unknown skill {}", request.uri),
                None,
            )),
        }
    }

    async fn read_resource_directory(
        &self,
        request: ReadResourceDirectoryRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceDirectoryResult, rmcp::ErrorData> {
        match &self.skills {
            Some(catalog) => catalog.read_resource_directory(&request.uri),
            None => Err(rmcp::ErrorData::invalid_params(
                format!("not a directory: {}", request.uri),
                None,
            )),
        }
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListResourcesResult, rmcp::ErrorData> {
        let mut all = self
            .skills
            .as_ref()
            .map(|c| c.resources())
            .unwrap_or_default();
        all.extend(local_resources());
        Ok(ListResourcesResult::with_all_items(all)
            .with_ttl_ms(STATIC_RESOURCE_TTL_MS)
            .with_cache_scope(CacheScope::Public))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<ReadResourceResponse, rmcp::ErrorData> {
        if let Some(catalog) = &self.skills {
            if let Some(res) = catalog.read_resource(&request.uri) {
                return Ok(res
                    .with_ttl_ms(STATIC_RESOURCE_TTL_MS)
                    .with_cache_scope(CacheScope::Public)
                    .into());
            }
        }
        if request.uri == QUOTA_STATUS_URI {
            let this = self.clone();
            let res = tokio::task::spawn_blocking(move || {
                let store = this
                    .store
                    .lock()
                    .map_err(|e| ToolError::Store(e.to_string()))?;
                read_quota_status_resource(&store, &this.config)
            })
            .await
            .map_err(|e| rmcp::ErrorData::internal_error(e.to_string(), None))?
            .map_err(|e| rmcp::ErrorData::internal_error(e.to_string(), None))?;
            return Ok(res.into());
        }
        if request.uri == SERVER_CONFIG_URI {
            let res = read_server_config_resource(&self.config)
                .map_err(|e| rmcp::ErrorData::internal_error(e.to_string(), None))?;
            return Ok(res.into());
        }
        if request.uri == DIAGNOSTICS_URI {
            let this = self.clone();
            let res = tokio::task::spawn_blocking(move || {
                let store = this
                    .store
                    .lock()
                    .map_err(|e| ToolError::Store(e.to_string()))?;
                read_diagnostics_resource(&store, &this.config)
            })
            .await
            .map_err(|e| rmcp::ErrorData::internal_error(e.to_string(), None))?
            .map_err(|e| rmcp::ErrorData::internal_error(e.to_string(), None))?;
            return Ok(res.into());
        }
        Err(rmcp::ErrorData::resource_not_found(request.uri, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_only_search_arg_survives_tool_json_path_and_is_refused() {
        let args: SearchArgs = serde_json::from_value(serde_json::json!({
            "q": "rust",
            "forMine": true
        }))
        .unwrap();
        let value = to_args(&args).unwrap();
        assert_eq!(value["forMine"], true);
        assert!(matches!(
            prepare(Method::Search, &value, 5),
            Err(ToolError::AuthOnlyParam(name)) if name == "forMine"
        ));
    }

    #[test]
    fn null_auth_only_search_arg_survives_tool_json_path_and_is_refused() {
        let args: SearchArgs = serde_json::from_value(serde_json::json!({
            "q": "rust",
            "forMine": Value::Null
        }))
        .unwrap();
        let value = to_args(&args).unwrap();
        assert!(value.get("forMine").is_some());
        assert_eq!(value["forMine"], Value::Null);
        assert!(matches!(
            prepare(Method::Search, &value, 5),
            Err(ToolError::AuthOnlyParam(name)) if name == "forMine"
        ));
    }

    #[test]
    fn unset_args_are_omitted_so_videos_paging_check_passes() {
        let args: VideosArgs = serde_json::from_value(serde_json::json!({"id": "abc"})).unwrap();
        let value = to_args(&args).unwrap();
        assert!(prepare(Method::Videos, &value, 5).is_ok());
    }

    #[test]
    fn videos_paging_args_survive_tool_json_path_and_are_refused() {
        for name in [
            "max_results",
            "maxResults",
            "max_pages",
            "page_token",
            "pageToken",
        ] {
            for v in [serde_json::json!(5), Value::Null] {
                let args: VideosArgs =
                    serde_json::from_value(serde_json::json!({"id": "abc", name: v})).unwrap();
                let value = to_args(&args).unwrap();
                assert!(matches!(
                    prepare(Method::Videos, &value, 5),
                    Err(ToolError::VideosListPaging(ref n)) if n == name
                ));
            }
        }
    }

    #[test]
    fn unknown_arg_survives_tool_json_path_and_is_refused() {
        let args: ChannelsArgs = serde_json::from_value(serde_json::json!({
            "id": "UC1",
            "forHandle": "@x"
        }))
        .unwrap();
        let value = to_args(&args).unwrap();
        assert!(matches!(
            prepare(Method::Channels, &value, 5),
            Err(ToolError::UnknownParam(ref n)) if n == "forHandle"
        ));
    }

    #[test]
    fn hidden_args_are_not_in_json_schema() {
        let schema = |s: schemars::Schema| serde_json::to_string(&s).unwrap();
        let videos = schema(schemars::schema_for!(VideosArgs));
        let search = schema(schemars::schema_for!(SearchArgs));
        let quota = schema(schemars::schema_for!(QuotaStatusArgs));
        for hidden in ["forMine", "mine", "maxResults", "extra"] {
            assert!(!videos.contains(hidden), "videos schema leaks {hidden}");
            assert!(!search.contains(hidden), "search schema leaks {hidden}");
            assert!(!quota.contains(hidden), "quota schema leaks {hidden}");
        }
        for paging in ["max_results", "max_pages", "page_token"] {
            assert!(!videos.contains(paging), "videos schema leaks {paging}");
            assert!(search.contains(paging));
        }
    }

    #[test]
    fn transcript_prompt_names_the_unofficial_rules() {
        let prompt = include_str!("../prompts/tools/youtube_transcript.md");
        assert!(prompt.contains("When to use"));
        assert!(prompt.contains("When not to use"));
        assert!(prompt.contains("Quota"));
        assert!(prompt.contains("unofficial"));
        assert!(prompt.contains("experimental"));
        let yaml = include_str!("../prompts/server.yaml");
        assert!(yaml.contains("youtube_transcript"));
        assert!(yaml.contains("experimental"));
        assert!(yaml.contains("not affiliated"));
        assert!(yaml.contains("ENABLE_MCP_TRANSCRIPT"));
    }

    #[test]
    fn transcript_tool_refuses_auth_only_and_unknown_arguments() {
        for (key, val) in [
            ("mine", serde_json::json!(true)),
            ("mine", Value::Null),
            ("forMine", serde_json::json!(true)),
        ] {
            let args: TranscriptArgs = serde_json::from_value(serde_json::json!({
                "video_id": "abcdefghijk",
                key: val
            }))
            .unwrap();
            let err = prepare_transcript(&args).unwrap_err();
            assert!(
                matches!(err, ToolError::AuthOnlyParam(ref name) if name == key),
                "expected AuthOnlyParam({key}), got {err:?}"
            );
        }
        let args: TranscriptArgs = serde_json::from_value(serde_json::json!({
            "video_id": "abcdefghijk",
            "bogus": 1
        }))
        .unwrap();
        let err = prepare_transcript(&args).unwrap_err();
        assert!(matches!(err, ToolError::UnknownParam(name) if name == "bogus"));
    }

    #[test]
    fn prompts_name_the_rules() {
        let yaml = include_str!("../prompts/server.yaml");
        assert!(yaml.contains("Read-only"));
        assert!(yaml.contains("API key"));
        assert!(yaml.contains("youtube_search"));
        let search = include_str!("../prompts/tools/youtube_search.md");
        assert!(search.contains("When to use"));
        assert!(search.contains("When not to use"));
        assert!(search.contains("Quota"));
    }

    #[test]
    fn quota_status_prompt_names_the_rules() {
        let prompt = include_str!("../prompts/tools/youtube_quota_status.md");
        assert!(prompt.contains("When to use"));
        assert!(prompt.contains("When not to use"));
        assert!(prompt.contains("Quota"));
        assert!(prompt.contains("0"));
        let yaml = include_str!("../prompts/server.yaml");
        assert!(yaml.contains("youtube_quota_status"));
    }

    #[test]
    fn quota_status_refuses_auth_only_and_unknown_arguments() {
        for (key, val) in [
            ("mine", serde_json::json!(true)),
            ("mine", Value::Null),
            ("forMine", serde_json::json!(true)),
        ] {
            let args: QuotaStatusArgs =
                serde_json::from_value(serde_json::json!({key: val})).unwrap();
            let err = prepare_quota_status(&args).unwrap_err();
            assert!(
                matches!(err, ToolError::AuthOnlyParam(ref name) if name == key),
                "expected AuthOnlyParam({key}), got {err:?}"
            );
        }
        let args: QuotaStatusArgs =
            serde_json::from_value(serde_json::json!({"bogus": 1})).unwrap();
        let err = prepare_quota_status(&args).unwrap_err();
        assert!(matches!(err, ToolError::UnknownParam(name) if name == "bogus"));
    }

    #[test]
    fn diagnostics_refuses_auth_only_and_unknown_arguments() {
        let args: DiagnosticsArgs =
            serde_json::from_value(serde_json::json!({"mine": true})).unwrap();
        let err = prepare_diagnostics(&args).unwrap_err();
        assert!(matches!(err, ToolError::AuthOnlyParam(name) if name == "mine"));

        let args: DiagnosticsArgs =
            serde_json::from_value(serde_json::json!({"bogus": 1})).unwrap();
        let err = prepare_diagnostics(&args).unwrap_err();
        assert!(matches!(err, ToolError::UnknownParam(name) if name == "bogus"));
    }

    #[test]
    fn tool_error_result_sets_is_error_and_message() {
        let res = tool_error_result(
            "youtube_quota_status",
            ToolError::AuthOnlyParam("mine".into()),
        );
        assert_eq!(res.is_error, Some(true));
        assert_eq!(res.content.len(), 1);
        let text = res.content[0]
            .as_text()
            .expect("expected text content block");
        assert_eq!(text.text, "refused auth-only parameter: mine");
    }

    #[test]
    fn all_tools_have_output_schema_and_documented_inputs() {
        let mut router = YoutubeServer::data_api_router()
            + YoutubeServer::status_router()
            + YoutubeServer::transcript_router();
        let prompts_dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/prompts"));
        let descriptions = crate::prompts::load_tool_descriptions(prompts_dir, true).unwrap();
        for (name, desc) in descriptions {
            if let Some(route) = router.map.get_mut(name.as_str()) {
                route.attr.description = Some(desc.into());
            }
        }
        let tools = router.list_all();
        assert_eq!(tools.len(), 9);
        for tool in tools {
            assert!(
                tool.output_schema.is_some(),
                "tool {} missing output_schema",
                tool.name
            );
            let desc = tool.description.as_deref().unwrap_or("");
            assert!(desc.contains("When to use"), "{}", tool.name);
            assert!(desc.contains("When not to use"), "{}", tool.name);
            assert!(desc.contains("Quota"), "{}", tool.name);
            if let Some(props) = tool
                .input_schema
                .get("properties")
                .and_then(Value::as_object)
            {
                for (prop_name, prop_schema) in props {
                    let prop_desc = prop_schema
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    assert!(
                        !prop_desc.trim().is_empty(),
                        "tool {} property {} missing description",
                        tool.name,
                        prop_name
                    );
                }
            }
        }
        let data_api_schema = schema_for_output::<DataApiListOutput>();
        assert_eq!(
            data_api_schema.get("additionalProperties"),
            Some(&Value::Bool(true))
        );
    }

    #[test]
    fn fixed_choice_args_emit_enums_and_data_api_part_docs_list_valid_values() {
        let router = YoutubeServer::data_api_router()
            + YoutubeServer::status_router()
            + YoutubeServer::transcript_router();
        let tools = router.list_all();
        let by_name: BTreeMap<_, _> = tools.iter().map(|t| (t.name.as_ref(), t)).collect();

        for name in [
            "youtube_search",
            "youtube_videos_list",
            "youtube_channels_list",
            "youtube_playlists_list",
            "youtube_playlist_items_list",
        ] {
            let desc = by_name[name].input_schema["properties"]["part"]["description"]
                .as_str()
                .unwrap();
            assert!(
                desc.contains("valid"),
                "{name} part description should list valid values: {desc}"
            );
        }

        assert_eq!(
            by_name["youtube_search"].input_schema["properties"]["order"]["enum"],
            serde_json::json!([
                "relevance",
                "date",
                "rating",
                "title",
                "videoCount",
                "viewCount"
            ])
        );
        assert_eq!(
            by_name["youtube_search"].input_schema["properties"]["video_duration"]["enum"],
            serde_json::json!(["any", "short", "medium", "long"])
        );
        assert_eq!(
            by_name["youtube_search"].input_schema["properties"]["safe_search"]["enum"],
            serde_json::json!(["moderate", "none", "strict"])
        );
        assert_eq!(
            by_name["youtube_transcript"].input_schema["properties"]["format"]["enum"],
            serde_json::json!(["text", "srt", "vtt"])
        );
    }

    #[test]
    fn quota_day_rolls_over_at_pacific_midnight() {
        // PST (UTC-8): 2026-11-02T07:59:59Z is still 2026-11-01 23:59:59 PT.
        let before_pst: Timestamp = "2026-11-02T07:59:59Z".parse().unwrap();
        let at_pst: Timestamp = "2026-11-02T08:00:00Z".parse().unwrap();
        assert_eq!(quota_day_for_timestamp(before_pst).unwrap(), "2026-11-01");
        assert_eq!(quota_day_for_timestamp(at_pst).unwrap(), "2026-11-02");

        // PDT (UTC-7): 2026-07-02T06:59:59Z is still 2026-07-01 23:59:59 PT.
        let before_pdt: Timestamp = "2026-07-02T06:59:59Z".parse().unwrap();
        let at_pdt: Timestamp = "2026-07-02T07:00:00Z".parse().unwrap();
        assert_eq!(quota_day_for_timestamp(before_pdt).unwrap(), "2026-07-01");
        assert_eq!(quota_day_for_timestamp(at_pdt).unwrap(), "2026-07-02");
    }

    #[test]
    fn run_quota_status_at_reports_pt_rollover_without_debit() {
        let path = std::env::temp_dir().join(format!(
            "yt-server-quota-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let store = Store::open(&path, 2048).unwrap();
        store.debit("search", 3, 100, "2026-11-01").unwrap();
        store.debit("non_search", 12, 10_000, "2026-11-01").unwrap();
        store.debit("transcript", 4, 200, "2026-11-01").unwrap();
        store.put("k1", "{}", 9_999, 1_000, 50).unwrap();

        let config = Config {
            search_budget: 100,
            non_search_budget: 10_000,
            transcript_budget: 200,
            max_entries: 50,
            max_pages_hard_cap: 5,
            sqlite_page_cache_kib: 2048,
            ttl_seconds: crate::config::TtlSeconds {
                search: 3600,
                videos: 86400,
                channels: 604800,
                playlists: 604800,
                playlist_items: 86400,
                transcript: 86400,
            },
            cache_dir: std::env::temp_dir(),
            db_path: path.clone(),
            prompts_dir: std::path::PathBuf::from("prompts"),
            skills_dir: std::path::PathBuf::from("skills"),
            enable_transcript: false,
            transcript_default_lang: None,
            transcript_max_inline_chars: None,
            user_config_loaded: false,
        };
        let http = ReqwestYoutube::new("dummy-key".to_string()).unwrap();
        let server = YoutubeServer::new(config, store, http, None, "instructions".to_string());

        let before_midnight: Timestamp = "2026-11-02T07:59:59Z".parse().unwrap();
        let first = server
            .run_quota_status_at(&QuotaStatusArgs::default(), before_midnight)
            .unwrap();
        assert_eq!(first["quota_day"], "2026-11-01");
        assert_eq!(first["counters"]["search"]["spent"], 3);
        assert_eq!(first["counters"]["search"]["budget"], 100);
        assert_eq!(first["counters"]["search"]["remaining"], 97);
        assert_eq!(first["counters"]["non_search"]["spent"], 12);
        assert_eq!(first["counters"]["non_search"]["remaining"], 9988);
        assert_eq!(first["counters"]["transcript"]["enabled"], false);
        assert_eq!(first["counters"]["transcript"]["spent"], 4);
        assert_eq!(first["counters"]["transcript"]["remaining"], 196);
        assert_eq!(first["cache"]["entries"], 1);
        assert_eq!(first["cache"]["max_entries"], 50);

        // Calling again at the same timestamp does not debit any counter.
        let second = server
            .run_quota_status_at(&QuotaStatusArgs::default(), before_midnight)
            .unwrap();
        assert_eq!(second, first);

        // Crossing PT midnight resets reported spent to 0 and remaining to full budget.
        let after_midnight: Timestamp = "2026-11-02T08:00:00Z".parse().unwrap();
        let rolled = server
            .run_quota_status_at(&QuotaStatusArgs::default(), after_midnight)
            .unwrap();
        assert_eq!(rolled["quota_day"], "2026-11-02");
        assert_eq!(rolled["counters"]["search"]["spent"], 0);
        assert_eq!(rolled["counters"]["search"]["remaining"], 100);
        assert_eq!(rolled["counters"]["non_search"]["spent"], 0);
        assert_eq!(rolled["counters"]["non_search"]["remaining"], 10_000);
        assert_eq!(rolled["counters"]["transcript"]["spent"], 0);
        assert_eq!(rolled["counters"]["transcript"]["remaining"], 200);
        assert_eq!(rolled["cache"]["entries"], 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn channel_recent_prompt_schema_and_tool_description_follow_rules() {
        let prompt = include_str!("../prompts/tools/youtube_channel_recent.md");
        assert!(prompt.contains("When to use"));
        assert!(prompt.contains("When not to use"));
        assert!(prompt.contains("Quota"));
        assert!(prompt.contains("non_search"));

        let schema = serde_json::to_string(&schemars::schema_for!(ChannelRecentArgs)).unwrap();
        for hidden in ["forMine", "mine", "maxResults", "extra"] {
            assert!(
                !schema.contains(hidden),
                "channel_recent schema leaks {hidden}"
            );
        }
        for exposed in [
            "channel_id",
            "for_handle",
            "max_results",
            "published_after",
            "include_video_details",
            "include_description",
            "bypass_cache",
        ] {
            assert!(
                schema.contains(exposed),
                "channel_recent schema missing {exposed}"
            );
        }

        let router = YoutubeServer::data_api_router();
        let tool = router
            .list_all()
            .into_iter()
            .find(|t| t.name == "youtube_channel_recent")
            .expect("youtube_channel_recent must be registered");
        let desc = tool.description.as_deref().unwrap_or("");
        assert!(desc.contains("Use to"), "missing when to use: {desc}");
        assert!(
            desc.contains("Do not use"),
            "missing when not to use: {desc}"
        );
        assert!(desc.contains("Quota:"), "missing quota hint: {desc}");
        assert!(
            desc.contains("non_search"),
            "missing non_search hint: {desc}"
        );
    }

    #[test]
    fn data_api_router_omits_transcript_until_composed() {
        let default_tools = YoutubeServer::data_api_router() + YoutubeServer::status_router();
        let names: Vec<_> = default_tools
            .list_all()
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        assert_eq!(names.len(), 8, "{names:?}");
        assert!(
            names.iter().any(|n| n == "youtube_channel_recent"),
            "{names:?}"
        );
        assert!(
            names.iter().any(|n| n == "youtube_quota_status"),
            "{names:?}"
        );
        assert!(
            names.iter().any(|n| n == "youtube_diagnostics"),
            "{names:?}"
        );
        assert!(!names.iter().any(|n| n == "youtube_transcript"));
        let all = default_tools + YoutubeServer::transcript_router();
        let names: Vec<_> = all
            .list_all()
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        assert_eq!(names.len(), 9, "{names:?}");
        assert!(names.iter().any(|n| n == "youtube_transcript"), "{names:?}");
        assert!(
            names.iter().any(|n| n == "youtube_channel_recent"),
            "{names:?}"
        );
        assert!(
            names.iter().any(|n| n == "youtube_quota_status"),
            "{names:?}"
        );
    }

    #[test]
    fn get_info_advertises_yt_rust_mcp_implementation_metadata() {
        let path = std::env::temp_dir().join(format!(
            "yt-server-info-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let store = Store::open(&path, 2048).unwrap();
        let config = Config {
            search_budget: 100,
            non_search_budget: 10_000,
            transcript_budget: 200,
            max_entries: 50,
            max_pages_hard_cap: 5,
            sqlite_page_cache_kib: 2048,
            ttl_seconds: crate::config::TtlSeconds {
                search: 3600,
                videos: 86400,
                channels: 604800,
                playlists: 604800,
                playlist_items: 86400,
                transcript: 86400,
            },
            cache_dir: std::env::temp_dir(),
            db_path: path.clone(),
            prompts_dir: std::path::PathBuf::from("prompts"),
            skills_dir: std::path::PathBuf::from("skills"),
            enable_transcript: false,
            transcript_default_lang: None,
            transcript_max_inline_chars: None,
            user_config_loaded: false,
        };
        let http = ReqwestYoutube::new("dummy-key".to_string()).unwrap();
        let server = YoutubeServer::new(config, store, http, None, "instructions".to_string());
        let info = server.get_info();
        assert_eq!(info.server_info.name, "yt-rust-mcp");
        assert_eq!(info.server_info.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(
            info.server_info.title.as_deref(),
            Some("YouTube Read-Only MCP")
        );
        assert_eq!(
            info.server_info.description.as_deref(),
            Some(env!("CARGO_PKG_DESCRIPTION"))
        );
        assert_eq!(
            info.server_info.website_url.as_deref(),
            Some("https://github.com/AdrianBinDC/yt-rust-mcp")
        );
        assert_eq!(info.instructions.as_deref(), Some("instructions"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn all_tools_expose_titles_and_read_only_annotations() {
        let router = YoutubeServer::data_api_router()
            + YoutubeServer::status_router()
            + YoutubeServer::transcript_router();
        let tools = router.list_all();
        assert_eq!(tools.len(), 9);
        for tool in tools {
            let title = tool
                .title
                .as_deref()
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| panic!("tool {} missing title", tool.name));
            let ann = tool
                .annotations
                .as_ref()
                .unwrap_or_else(|| panic!("tool {} missing annotations", tool.name));
            assert_eq!(
                ann.title.as_deref(),
                Some(title),
                "tool {} annotation title mismatch",
                tool.name
            );
            assert_eq!(
                ann.read_only_hint,
                Some(true),
                "tool {} read_only_hint",
                tool.name
            );
            assert_eq!(
                ann.destructive_hint,
                Some(false),
                "tool {} destructive_hint",
                tool.name
            );
            assert_eq!(
                ann.idempotent_hint,
                Some(true),
                "tool {} idempotent_hint",
                tool.name
            );
            let expected_open_world = !matches!(
                tool.name.as_ref(),
                "youtube_quota_status" | "youtube_diagnostics"
            );
            assert_eq!(
                ann.open_world_hint,
                Some(expected_open_world),
                "tool {} open_world_hint",
                tool.name
            );
        }
    }
}
