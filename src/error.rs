use thiserror::Error;

#[derive(Debug, Error)]
pub enum ToolError {
    #[error("{counter} quota exhausted: {remaining} left, this page costs {cost}")]
    QuotaExhausted {
        counter: &'static str,
        remaining: i64,
        cost: i64,
    },
    #[error("refused auth-only parameter: {0}")]
    AuthOnlyParam(String),
    #[error("unknown parameter: {0}")]
    UnknownParam(String),
    #[error("youtube_videos_list does not accept {0}")]
    VideosListPaging(String),
    #[error("missing required selector: {0}")]
    MissingSelector(&'static str),
    #[error("provide either channel_id or for_handle, not both")]
    ConflictingChannelSelector,
    #[error("max_pages {got} exceeds hard cap {cap}")]
    MaxPages { got: u32, cap: u32 },
    #[error("max_results {got} exceeds 50")]
    MaxResults { got: u32 },
    #[error("max_results must be between 1 and 50 (got {got})")]
    MaxResultsOutOfRange { got: u32 },
    #[error("invalid {name}: {reason}")]
    InvalidParam { name: &'static str, reason: String },
    #[error("channel not found: {0}")]
    ChannelNotFound(String),
    #[error("channel {0} has no uploads playlist")]
    MissingUploadsPlaylist(String),
    #[error("YouTube API error {status}: {reason}")]
    Google { status: u16, reason: String },
    #[error("YouTube HTTP {status}: unreadable error body")]
    GoogleUnreadable { status: u16 },
    #[error("cache: {0}")]
    Store(String),
    #[error("http: {0}")]
    Http(String),
    #[error("invalid video id")]
    InvalidVideoId,
    #[error("invalid format: {0}")]
    InvalidFormat(String),
    #[error("no caption track")]
    NoCaptionTrack,
    #[error("no caption track for language {0}")]
    NoCaptionLanguage(String),
    #[error("caption track requires a browser token")]
    BrowserTokenRequired,
    #[error("transcript empty")]
    EmptyTranscript,
    #[error("video unplayable: {status}: {reason}")]
    Unplayable { status: String, reason: String },
}

impl ToolError {
    /// Machine-readable error category for structured logging and diagnostics.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::QuotaExhausted { .. } => "quota_exhausted",
            Self::AuthOnlyParam(_) => "auth_only_param",
            Self::UnknownParam(_) => "unknown_param",
            Self::VideosListPaging(_) => "videos_list_paging",
            Self::MissingSelector(_) => "missing_selector",
            Self::ConflictingChannelSelector => "conflicting_channel_selector",
            Self::MaxPages { .. } => "max_pages",
            Self::MaxResults { .. } => "max_results",
            Self::MaxResultsOutOfRange { .. } => "max_results_out_of_range",
            Self::InvalidParam { .. } => "invalid_param",
            Self::ChannelNotFound(_) => "channel_not_found",
            Self::MissingUploadsPlaylist(_) => "missing_uploads_playlist",
            Self::Google { .. } => "google",
            Self::GoogleUnreadable { .. } => "google_unreadable",
            Self::Store(_) => "store",
            Self::Http(_) => "http",
            Self::InvalidVideoId => "invalid_video_id",
            Self::InvalidFormat(_) => "invalid_format",
            Self::NoCaptionTrack => "no_caption_track",
            Self::NoCaptionLanguage(_) => "no_caption_language",
            Self::BrowserTokenRequired => "browser_token_required",
            Self::EmptyTranscript => "empty_transcript",
            Self::Unplayable { .. } => "unplayable",
        }
    }

    /// Pull status and the first Google `reason`. The API key is not part of this body.
    pub fn from_google_body(status: u16, body: &str) -> Self {
        let parsed: serde_json::Value = match serde_json::from_str(body) {
            Ok(v) => v,
            Err(_) => return Self::GoogleUnreadable { status },
        };
        let reason = parsed
            .pointer("/error/errors/0/reason")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        Self::Google { status, reason }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_quota_exceeded_reason() {
        let body = include_str!("../fixtures/youtube/error.quotaExceeded.json");
        let err = ToolError::from_google_body(403, body);
        let text = err.to_string();
        assert!(text.contains("403"));
        assert!(text.contains("quotaExceeded"));
        assert!(!text.contains("AIza"));
    }

    #[test]
    fn kind_maps_representative_variants() {
        assert_eq!(
            ToolError::AuthOnlyParam("mine".into()).kind(),
            "auth_only_param"
        );
        assert_eq!(
            ToolError::UnknownParam("bogus".into()).kind(),
            "unknown_param"
        );
        assert_eq!(
            ToolError::VideosListPaging("max_results".into()).kind(),
            "videos_list_paging"
        );
        assert_eq!(
            ToolError::MissingSelector("video_id").kind(),
            "missing_selector"
        );
        assert_eq!(
            ToolError::Google {
                status: 403,
                reason: "quotaExceeded".into(),
            }
            .kind(),
            "google"
        );
    }
}
