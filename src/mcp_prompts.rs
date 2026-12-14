//! User-invocable MCP Prompts (slash-command workflows) and static argument completions.

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{GetPromptResult, PromptMessage, Role};
use rmcp::{prompt, prompt_router, ErrorData};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::resources::{read_quota_status_resource, QUOTA_STATUS_URI};
use crate::server::YoutubeServer;

/// Arguments for the `channel-digest` workflow prompt.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ChannelDigestArgs {
    /// YouTube channel handle (`@handle`) or channel id (`UC...`).
    pub channel: String,
    /// Optional RFC 3339 / ISO-8601 timestamp cutoff (e.g. `2026-03-01T00:00:00Z`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_after: Option<String>,
    /// Whether to fetch transcripts for selected videos (`"true"` or `"false"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_transcripts: Option<String>,
}

/// Arguments for the `video-brief` workflow prompt.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct VideoBriefArgs {
    /// Public 11-character YouTube video id.
    pub video_id: String,
    /// Whether to fetch the video transcript (`"true"` or `"false"`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_transcript: Option<String>,
    /// Optional BCP-47 caption language code (e.g. `en`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lang: Option<String>,
}

/// Arguments for the `playlist-audit` workflow prompt.
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct PlaylistAuditArgs {
    /// Public YouTube playlist id (`PL...` or `UU...`).
    pub playlist_id: String,
    /// Optional maximum items per page (`1`-`50`, e.g. `10`, `25`, `50`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_results: Option<String>,
}

/// Build the `PromptRouter` for `YoutubeServer`.
pub(crate) fn build_prompt_router(
) -> rmcp::handler::server::router::prompt::PromptRouter<YoutubeServer> {
    YoutubeServer::prompt_router()
}

#[prompt_router]
impl YoutubeServer {
    /// Poll a channel's recent uploads and summarize new videos without spending search quota.
    #[prompt(
        name = "channel-digest",
        description = "Summarize recent uploads for a YouTube channel without spending search quota."
    )]
    pub async fn channel_digest(
        &self,
        Parameters(args): Parameters<ChannelDigestArgs>,
    ) -> Result<GetPromptResult, ErrorData> {
        let selector_hint = if args.channel.trim().starts_with('@') {
            format!("for_handle: \"{}\"", args.channel.trim())
        } else {
            format!("channel_id: \"{}\"", args.channel.trim())
        };
        let cutoff = args
            .published_after
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|ts| format!(", published_after: \"{ts}\""))
            .unwrap_or_default();
        let transcripts = args
            .include_transcripts
            .as_deref()
            .unwrap_or("false")
            .trim()
            .eq_ignore_ascii_case("true");
        let transcript_step = if transcripts {
            "Then call `youtube_transcript` (if enabled) for the key new uploads to include concise takeaways."
        } else {
            "Do not fetch transcripts unless requested."
        };
        let body = format!(
            "Prepare a concise channel digest for `{channel}`:\n\
             1. Check `youtube_quota_status` (0 quota) to confirm remaining `non_search` budget.\n\
             2. Call `youtube_channel_recent` with `{selector_hint}{cutoff}` and `include_video_details: true`.\n\
             3. {transcript_step}\n\
             4. Summarize titles, publish dates, durations, view counts, and links.",
            channel = args.channel.trim()
        );
        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, body)])
                .with_description("Quota-efficient channel upload digest workflow"),
        )
    }

    /// Inspect a single video's metadata and optional transcript.
    #[prompt(
        name = "video-brief",
        description = "Inspect a public YouTube video's metadata and optional transcript."
    )]
    pub async fn video_brief(
        &self,
        Parameters(args): Parameters<VideoBriefArgs>,
    ) -> Result<GetPromptResult, ErrorData> {
        let include_transcript = args
            .include_transcript
            .as_deref()
            .unwrap_or("true")
            .trim()
            .eq_ignore_ascii_case("true");
        let lang_hint = args
            .lang
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|l| format!(", lang: \"{l}\""))
            .unwrap_or_default();
        let transcript_step = if include_transcript {
            format!(
                "2. Call `youtube_transcript` with `video_id: \"{id}\"{lang_hint}` (if enabled) and summarize the main points.",
                id = args.video_id.trim()
            )
        } else {
            "2. Skip `youtube_transcript` and summarize from video metadata only.".to_string()
        };
        let body = format!(
            "Produce a brief for YouTube video `{id}`:\n\
             1. Call `youtube_videos_list` with `id: \"{id}\"` (1 non_search call, 0 search).\n\
             {transcript_step}",
            id = args.video_id.trim()
        );
        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, body)])
                .with_description("Single-video metadata and transcript brief"),
        )
    }

    /// Audit a public playlist's metadata and items.
    #[prompt(
        name = "playlist-audit",
        description = "Inspect a public YouTube playlist's metadata and contained videos."
    )]
    pub async fn playlist_audit(
        &self,
        Parameters(args): Parameters<PlaylistAuditArgs>,
    ) -> Result<GetPromptResult, ErrorData> {
        let max_results = args
            .max_results
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("25");
        let body = format!(
            "Audit public playlist `{id}`:\n\
             1. Call `youtube_playlists_list` with `id: \"{id}\"` for playlist title and item count.\n\
             2. Call `youtube_playlist_items_list` with `playlist_id: \"{id}\", max_results: {max_results}`.\n\
             3. Report item order, missing/private entries, and watch URLs.",
            id = args.playlist_id.trim()
        );
        Ok(
            GetPromptResult::new(vec![PromptMessage::new_text(Role::User, body)])
                .with_description("Public playlist metadata and item audit"),
        )
    }

    /// Embed live local SQLite quota balances and advise on batch planning (0 quota).
    #[prompt(
        name = "quota-check",
        description = "Embed live local PT quota balances and cache usage for batch planning (0 quota)."
    )]
    pub async fn quota_check(&self) -> Result<GetPromptResult, ErrorData> {
        let this = self.clone();
        let res = tokio::task::spawn_blocking(move || {
            let store = this
                .store()
                .lock()
                .map_err(|e| crate::error::ToolError::Store(e.to_string()))?;
            read_quota_status_resource(&store, this.config())
        })
        .await
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;

        let quota_json = match res.contents.first() {
            Some(rmcp::model::ResourceContents::TextResourceContents { text, .. }) => text.clone(),
            _ => "{}".to_string(),
        };

        let messages = vec![
            PromptMessage::new_resource(
                Role::User,
                QUOTA_STATUS_URI.to_string(),
                Some("application/json".into()),
                Some(quota_json),
                None,
                None,
                None,
            ),
            PromptMessage::new_text(
                Role::User,
                "Review the attached live `youtube://quota/status` snapshot. \
                 Recommend a quota-safe batching plan: prefer `youtube_channel_recent` and ID-based lookups (`non_search`), \
                 avoid `youtube_search` when IDs or handles are known, and reuse cached results.",
            ),
        ];
        Ok(GetPromptResult::new(messages)
            .with_description("Live zero-quota status check and batching guidance"))
    }
}

const BOOL_VALUES: &[&str] = &["false", "true"];
const LANG_VALUES: &[&str] = &[
    "en", "es", "fr", "de", "ja", "ko", "pt", "zh", "it", "ru", "hi", "ar",
];
const MAX_RESULTS_VALUES: &[&str] = &["5", "10", "25", "50"];

/// Prefix-filtered static completions for prompt arguments (zero network calls).
pub fn complete_prompt_arg(prompt_name: &str, arg_name: &str, prefix: &str) -> Vec<String> {
    let candidates: &[&str] = match (prompt_name, arg_name) {
        ("channel-digest", "include_transcripts") | ("video-brief", "include_transcript") => {
            BOOL_VALUES
        }
        ("video-brief", "lang") => LANG_VALUES,
        ("playlist-audit", "max_results") => MAX_RESULTS_VALUES,
        _ => &[],
    };
    let prefix_lower = prefix.trim().to_ascii_lowercase();
    candidates
        .iter()
        .filter(|v| v.to_ascii_lowercase().starts_with(&prefix_lower))
        .map(|v| (*v).to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_router_exposes_all_four_prompts() {
        let router = build_prompt_router();
        let list = router.list_all();
        let names: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
        for expected in [
            "channel-digest",
            "video-brief",
            "playlist-audit",
            "quota-check",
        ] {
            assert!(names.contains(&expected), "missing prompt {expected}");
        }
    }

    #[test]
    fn completions_are_prefix_filtered_and_zero_network() {
        assert_eq!(
            complete_prompt_arg("video-brief", "include_transcript", "t"),
            vec!["true"]
        );
        assert_eq!(
            complete_prompt_arg("channel-digest", "include_transcripts", ""),
            vec!["false", "true"]
        );
        assert_eq!(
            complete_prompt_arg("video-brief", "lang", "e"),
            vec!["en", "es"]
        );
        assert_eq!(
            complete_prompt_arg("playlist-audit", "max_results", "2"),
            vec!["25"]
        );
        assert!(complete_prompt_arg("unknown", "lang", "").is_empty());
    }
}
