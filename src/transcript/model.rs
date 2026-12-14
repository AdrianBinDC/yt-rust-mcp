use crate::error::ToolError;
use schemars::JsonSchema;
use serde::Serialize;

/// Optional read-time slicing/pagination parameters applied over cached cues.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TranscriptSlice {
    pub start_ms: Option<u64>,
    pub end_ms: Option<u64>,
    pub max_chars: Option<usize>,
    pub cursor: Option<String>,
}

/// Structured output returned by `youtube_transcript`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct TranscriptOutput {
    /// Public 11-character YouTube video id.
    pub video_id: String,
    /// BCP-47 language code of the selected caption track.
    pub language_code: String,
    /// Caption track kind (e.g. `asr` for auto-generated), or null.
    pub kind: Option<String>,
    /// Rendered output format (`text`, `srt`, or `vtt`).
    pub format: String,
    /// True if served from local SQLite cache.
    pub cached: bool,
    /// Character count of the returned transcript text/body chunk.
    pub char_count: usize,
    /// Total character count of the full (or time-windowed) transcript.
    pub total_char_count: usize,
    /// Number of cues included in this response.
    pub cue_count: usize,
    /// Total number of cues in the cached transcript.
    pub total_cue_count: usize,
    /// Total duration of the cached transcript in milliseconds, when non-empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// True when output was chunked and more cues follow via `next_cursor`.
    pub truncated: bool,
    /// Opaque pagination cursor to pass as `cursor` for the next chunk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// Plain transcript text (present when `format` is `text`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Subtitle file body (present when `format` is `srt` or `vtt`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cue {
    pub start_ms: u64,
    pub duration_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Srt,
    Vtt,
}

impl Format {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
        }
    }
}

pub fn parse_format(value: Option<&str>) -> Result<Format, ToolError> {
    match value.unwrap_or("text") {
        "text" => Ok(Format::Text),
        "srt" => Ok(Format::Srt),
        "vtt" => Ok(Format::Vtt),
        other => Err(ToolError::InvalidFormat(other.to_string())),
    }
}

/// Language is lowercased so `EN` and `en` share one cached row.
pub fn cache_key(video_id: &str, lang: Option<&str>) -> String {
    let lang = lang
        .map(|l| l.to_ascii_lowercase())
        .unwrap_or_else(|| "default".to_string());
    format!("youtube.transcript\n{video_id}\n{lang}")
}

pub fn validate_video_id(id: &str) -> Result<(), ToolError> {
    let ok = id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(ToolError::InvalidVideoId)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ToolError;

    #[test]
    fn default_format_is_text_and_unknown_format_is_an_error() {
        assert!(matches!(parse_format(None).unwrap(), Format::Text));
        assert!(matches!(parse_format(Some("srt")).unwrap(), Format::Srt));
        assert!(matches!(parse_format(Some("vtt")).unwrap(), Format::Vtt));
        assert!(matches!(
            parse_format(Some("sbv")),
            Err(ToolError::InvalidFormat(value)) if value == "sbv"
        ));
    }

    #[test]
    fn cache_key_ignores_format_and_uses_default_lang_sentinel() {
        assert_eq!(
            cache_key("abcdefghijk", None),
            "youtube.transcript\nabcdefghijk\ndefault"
        );
        assert_eq!(
            cache_key("abcdefghijk", Some("en")),
            "youtube.transcript\nabcdefghijk\nen"
        );
        assert_eq!(
            cache_key("abcdefghijk", Some("EN")),
            cache_key("abcdefghijk", Some("en"))
        );
    }

    #[test]
    fn video_id_must_be_eleven_url_safe_characters() {
        assert!(validate_video_id("abcdefghijk").is_ok());
        assert!(matches!(
            validate_video_id("short"),
            Err(ToolError::InvalidVideoId)
        ));
        assert!(matches!(
            validate_video_id("has space!!"),
            Err(ToolError::InvalidVideoId)
        ));
    }
}
