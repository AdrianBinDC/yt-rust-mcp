use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

use crate::config::ConfigError;

const CORE_TOOLS: &[&str] = &[
    "youtube_search",
    "youtube_videos_list",
    "youtube_channels_list",
    "youtube_playlists_list",
    "youtube_playlist_items_list",
    "youtube_channel_recent",
    "youtube_quota_status",
    "youtube_diagnostics",
];

const REQUIRED_TOOL_SECTIONS: &[&str] = &["When to use", "When not to use", "Quota"];

#[derive(Debug, Deserialize)]
pub struct ServerPrompt {
    pub intro: String,
    pub rules: String,
    pub transcript: String,
}

/// Build server instructions from `prompts/server.yaml`.
/// When `enable_transcript` is false, the Tools line and body omit youtube_transcript.
pub fn build_instructions(prompt: &ServerPrompt, enable_transcript: bool) -> String {
    let mut tools: Vec<&str> = CORE_TOOLS.to_vec();
    if enable_transcript {
        tools.push("youtube_transcript");
    }
    let mut out = String::new();
    out.push_str(prompt.intro.trim_end());
    out.push_str("\n\n");
    out.push_str("Tools: ");
    out.push_str(&tools.join(", "));
    out.push_str(".\n\n");
    out.push_str(prompt.rules.trim_end());
    out.push('\n');
    if enable_transcript {
        out.push('\n');
        out.push_str(prompt.transcript.trim_end());
        out.push('\n');
    }
    out
}

pub fn load_server_prompt(prompts_dir: &Path) -> Result<ServerPrompt, ConfigError> {
    let path = prompts_dir.join("server.yaml");
    let text = std::fs::read_to_string(&path)
        .map_err(|source| ConfigError::Instructions { path, source })?;
    serde_yaml::from_str(&text).map_err(|source| ConfigError::PromptYaml {
        path: prompts_dir.join("server.yaml"),
        source,
    })
}

/// Load and validate `prompts/tools/<name>.md` for all registered tools.
pub fn load_tool_descriptions(
    prompts_dir: &Path,
    enable_transcript: bool,
) -> Result<BTreeMap<String, String>, ConfigError> {
    let tools_dir = prompts_dir.join("tools");
    let mut names: Vec<&str> = CORE_TOOLS.to_vec();
    if enable_transcript {
        names.push("youtube_transcript");
    }
    let mut descriptions = BTreeMap::new();
    for name in names {
        let path = tools_dir.join(format!("{name}.md"));
        let raw = std::fs::read_to_string(&path).map_err(|source| ConfigError::ToolPrompt {
            path: path.clone(),
            source,
        })?;
        let text = raw.trim().to_string();
        for section in REQUIRED_TOOL_SECTIONS {
            if !text.contains(section) {
                return Err(ConfigError::InvalidToolPrompt {
                    path,
                    missing: section,
                });
            }
        }
        descriptions.insert(name.to_string(), text);
    }
    Ok(descriptions)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ServerPrompt {
        ServerPrompt {
            intro: "Unofficial.\nRead-only.\n".into(),
            rules: "No uploads.\nQuota rules.\n".into(),
            transcript: "youtube_transcript is experimental.\n".into(),
        }
    }

    #[test]
    fn without_transcript_omits_tool_and_paragraph() {
        let text = build_instructions(&sample(), false);
        assert!(text.contains("Tools: youtube_search, youtube_videos_list, youtube_channels_list, youtube_playlists_list, youtube_playlist_items_list, youtube_channel_recent, youtube_quota_status, youtube_diagnostics."));
        assert!(!text.contains("youtube_transcript"));
        assert!(!text.contains("experimental"));
    }

    #[test]
    fn with_transcript_lists_tool_and_paragraph() {
        let text = build_instructions(&sample(), true);
        assert!(text.contains("youtube_channel_recent, youtube_quota_status, youtube_diagnostics, youtube_transcript."));
        assert!(text.contains("youtube_transcript is experimental."));
    }

    #[test]
    fn load_tool_descriptions_loads_eight_or_nine_and_validates_sections() {
        let prompts_dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/prompts"));
        let core = load_tool_descriptions(prompts_dir, false).unwrap();
        assert_eq!(core.len(), 8);
        assert!(!core.contains_key("youtube_transcript"));

        let all = load_tool_descriptions(prompts_dir, true).unwrap();
        assert_eq!(all.len(), 9);
        assert!(all.contains_key("youtube_transcript"));

        let missing = load_tool_descriptions(Path::new("/nonexistent-prompts-dir"), false);
        assert!(matches!(missing, Err(ConfigError::ToolPrompt { .. })));

        let tmp = std::env::temp_dir().join(format!("yt-tool-prompt-{}", std::process::id()));
        let tools = tmp.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        for name in CORE_TOOLS {
            std::fs::write(
                tools.join(format!("{name}.md")),
                "When to use: a\nWhen not to use: b\nQuota: 0\n",
            )
            .unwrap();
        }
        std::fs::write(
            tools.join("youtube_search.md"),
            "When to use: a\nQuota: 1\n",
        )
        .unwrap();
        let invalid = load_tool_descriptions(&tmp, false).unwrap_err();
        assert!(matches!(
            invalid,
            ConfigError::InvalidToolPrompt {
                missing: "When not to use",
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
