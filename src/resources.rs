//! Strictly zero-quota local MCP resources (`youtube://quota/status` and `youtube://server/config`).

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use rmcp::model::{CacheScope, ReadResourceResult, Resource, ResourceContents};
use serde_json::{json, Value};

use crate::config::Config;
use crate::diagnostics::{build_diagnostics_report, DiagnosticsReport};
use crate::error::ToolError;
use crate::store::{QuotaLimits, Store};

pub const QUOTA_STATUS_URI: &str = "youtube://quota/status";
pub const SERVER_CONFIG_URI: &str = "youtube://server/config";
pub const DIAGNOSTICS_URI: &str = "youtube://diagnostics";
pub const STATIC_RESOURCE_TTL_MS: u64 = 300_000;

/// List local zero-quota `youtube://` resources.
pub fn local_resources() -> Vec<Resource> {
    let quota = Resource::new(QUOTA_STATUS_URI, "YouTube Quota & Cache Status")
        .with_description(
            "Live local SQLite quota balances (PT day) and cache occupancy (0 quota, 0 network).",
        )
        .with_mime_type("application/json");

    let cfg = Resource::new(SERVER_CONFIG_URI, "YouTube MCP Server Configuration")
        .with_description(
            "Sanitized runtime budgets, cache TTLs, and feature flags (never exposes API keys or host paths).",
        )
        .with_mime_type("application/json");

    let diag = Resource::new(DIAGNOSTICS_URI, "YouTube Diagnostics & Optimization Advisor")
        .with_description(
            "Live local SQLite tool/cache/error metrics and actionable optimization recommendations (0 quota, 0 network).",
        )
        .with_mime_type("application/json");

    vec![quota, cfg, diag]
}

/// Build a sanitized JSON snapshot of `Config` — never expose `YOUTUBE_API_KEY` or host paths.
pub fn sanitized_config_json(config: &Config) -> Value {
    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "search_budget": config.search_budget,
        "non_search_budget": config.non_search_budget,
        "transcript_budget": config.transcript_budget,
        "max_entries": config.max_entries,
        "max_pages_hard_cap": config.max_pages_hard_cap,
        "enable_transcript": config.enable_transcript,
        "transcript_default_lang": config.transcript_default_lang,
        "transcript_max_inline_chars": config.transcript_max_inline_chars,
        "user_config_loaded": config.user_config_loaded,
        "ttl_seconds": {
            "search": config.ttl_seconds.search,
            "videos": config.ttl_seconds.videos,
            "channels": config.ttl_seconds.channels,
            "playlists": config.ttl_seconds.playlists,
            "playlist_items": config.ttl_seconds.playlist_items,
            "transcript": config.ttl_seconds.transcript,
        }
    })
}

/// Read live `youtube://quota/status` JSON from SQLite without debiting any counter.
pub fn read_quota_status_resource(
    store: &Store,
    config: &Config,
) -> Result<ReadResourceResult, ToolError> {
    let tz = TimeZone::get("America/Los_Angeles").map_err(|e| ToolError::Store(e.to_string()))?;
    let today = ZonedDateTime::new(Timestamp::now(), tz).date().to_string();
    let status = store.quota_status(
        &today,
        QuotaLimits {
            search_budget: config.search_budget,
            non_search_budget: config.non_search_budget,
            transcript_budget: config.transcript_budget,
            transcript_enabled: config.enable_transcript,
            max_entries: config.max_entries,
        },
    )?;
    let text =
        serde_json::to_string_pretty(&status).map_err(|e| ToolError::Store(e.to_string()))?;
    Ok(ReadResourceResult::new(vec![
        ResourceContents::text(text, QUOTA_STATUS_URI).with_mime_type("application/json")
    ])
    .with_ttl_ms(0)
    .with_cache_scope(CacheScope::Private))
}

/// Build live `DiagnosticsReport` from local SQLite without debiting any counter.
pub fn build_diagnostics_snapshot(
    store: &Store,
    config: &Config,
) -> Result<DiagnosticsReport, ToolError> {
    let tz = TimeZone::get("America/Los_Angeles").map_err(|e| ToolError::Store(e.to_string()))?;
    let today = ZonedDateTime::new(Timestamp::now(), tz).date().to_string();
    let quota = store.quota_status(
        &today,
        QuotaLimits {
            search_budget: config.search_budget,
            non_search_budget: config.non_search_budget,
            transcript_budget: config.transcript_budget,
            transcript_enabled: config.enable_transcript,
            max_entries: config.max_entries,
        },
    )?;
    let metrics = store.read_metrics()?;
    Ok(build_diagnostics_report(
        quota,
        metrics,
        config.transcript_max_inline_chars,
    ))
}

/// Read live `youtube://diagnostics` JSON from SQLite without debiting any counter.
pub fn read_diagnostics_resource(
    store: &Store,
    config: &Config,
) -> Result<ReadResourceResult, ToolError> {
    let report = build_diagnostics_snapshot(store, config)?;
    let text =
        serde_json::to_string_pretty(&report).map_err(|e| ToolError::Store(e.to_string()))?;
    Ok(ReadResourceResult::new(vec![
        ResourceContents::text(text, DIAGNOSTICS_URI).with_mime_type("application/json")
    ])
    .with_ttl_ms(0)
    .with_cache_scope(CacheScope::Private))
}

/// Read sanitized `youtube://server/config` JSON.
pub fn read_server_config_resource(config: &Config) -> Result<ReadResourceResult, ToolError> {
    let text = serde_json::to_string_pretty(&sanitized_config_json(config))
        .map_err(|e| ToolError::Store(e.to_string()))?;
    Ok(ReadResourceResult::new(vec![
        ResourceContents::text(text, SERVER_CONFIG_URI).with_mime_type("application/json")
    ])
    .with_ttl_ms(STATIC_RESOURCE_TTL_MS)
    .with_cache_scope(CacheScope::Public))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TtlSeconds;
    use std::path::PathBuf;

    fn sample_config() -> Config {
        Config {
            search_budget: 100,
            non_search_budget: 10_000,
            transcript_budget: 200,
            max_entries: 10_000,
            max_pages_hard_cap: 5,
            sqlite_page_cache_kib: 2048,
            ttl_seconds: TtlSeconds {
                search: 3600,
                videos: 86400,
                channels: 604_800,
                playlists: 604_800,
                playlist_items: 86400,
                transcript: 2_592_000,
            },
            cache_dir: PathBuf::from("/secret/host/cache"),
            db_path: PathBuf::from("/secret/host/cache/yt-rust-mcp.db"),
            prompts_dir: PathBuf::from("/secret/host/prompts"),
            skills_dir: PathBuf::from("/secret/host/skills"),
            enable_transcript: false,
            transcript_default_lang: Some("en".into()),
            transcript_max_inline_chars: None,
            user_config_loaded: false,
        }
    }

    #[test]
    fn sanitized_config_never_exposes_secrets_or_host_paths() {
        let json = sanitized_config_json(&sample_config()).to_string();
        for forbidden in [
            "YOUTUBE_API_KEY",
            "api_key",
            "/secret/host",
            "db_path",
            "cache_dir",
            "prompts_dir",
            "skills_dir",
        ] {
            assert!(!json.contains(forbidden), "leaked {forbidden}: {json}");
        }
    }

    #[test]
    fn repo_skills_catalog_loads_and_validates() {
        let skills_dir = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/skills"));
        let catalog = rmcp::handler::server::skill_catalog::SkillCatalog::from_dir(skills_dir)
            .expect("load skills");
        let skills = catalog.skills();
        assert_eq!(skills.len(), 3);
        rmcp::model::validate_skills(&skills).expect("validate skills");

        // Verify references/ directory read and non-empty sha256 manifests.
        let dir = catalog
            .read_resource_directory("skill://youtube-quota-hygiene/references")
            .expect("references directory");
        assert_eq!(dir.resources.len(), 1);
        for skill in &skills {
            let rmcp::model::SkillResources::Files(files) = &skill.resources else {
                panic!("expected SkillResources::Files");
            };
            for res in files {
                assert!(res.digest.starts_with("sha256:"));
                let content = catalog
                    .read_resource(&res.uri)
                    .expect("read skill resource");
                assert!(!content.contents.is_empty());
            }
        }
    }
}
