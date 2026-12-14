use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("read config: {0}")]
    Read(#[from] std::io::Error),
    #[error("parse config: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("read server instructions {path}: {source}")]
    Instructions {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("parse server.yaml {path}: {source}")]
    PromptYaml {
        path: PathBuf,
        source: serde_yaml::Error,
    },
    #[error("read tool prompt {path}: {source}")]
    ToolPrompt {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid tool prompt {path}: missing required section '{missing}'")]
    InvalidToolPrompt {
        path: PathBuf,
        missing: &'static str,
    },
    #[error("bad integer in {name}: {value}")]
    BadInt { name: &'static str, value: String },
    #[error("invalid ttl_seconds.{field}: {value} (must be > 0)")]
    InvalidTtl { field: &'static str, value: i64 },
}

/// Cache freshness windows in seconds (configured in `config/default.toml`; all must be `> 0`).
#[derive(Debug, Clone, Deserialize)]
pub struct TtlSeconds {
    pub search: i64,
    pub videos: i64,
    pub channels: i64,
    pub playlists: i64,
    pub playlist_items: i64,
    /// Transcript cache TTL in seconds (default 2,592,000 = 30 days in `config/default.toml`).
    pub transcript: i64,
}

impl TtlSeconds {
    pub fn validate(&self) -> Result<(), ConfigError> {
        for (field, value) in [
            ("search", self.search),
            ("videos", self.videos),
            ("channels", self.channels),
            ("playlists", self.playlists),
            ("playlist_items", self.playlist_items),
            ("transcript", self.transcript),
        ] {
            if value <= 0 {
                return Err(ConfigError::InvalidTtl { field, value });
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub search_budget: i64,
    pub non_search_budget: i64,
    pub transcript_budget: i64,
    pub max_entries: i64,
    pub max_pages_hard_cap: u32,
    pub sqlite_page_cache_kib: i64,
    pub ttl_seconds: TtlSeconds,
    pub cache_dir: PathBuf,
    pub db_path: PathBuf,
    pub prompts_dir: PathBuf,
    pub skills_dir: PathBuf,
    /// Experimental transcript tool. Off unless `ENABLE_MCP_TRANSCRIPT` is `1`/`true`.
    pub enable_transcript: bool,
    /// When the tool omits `lang`, prefer this caption language (e.g. `en`).
    pub transcript_default_lang: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FileConfig {
    search_budget: i64,
    non_search_budget: i64,
    transcript_budget: i64,
    max_entries: i64,
    max_pages_hard_cap: u32,
    sqlite_page_cache_kib: i64,
    cache_dir: Option<PathBuf>,
    ttl_seconds: TtlSeconds,
}

impl Config {
    /// Build server instructions from `prompts/server.yaml` for the current flag.
    pub fn load_instructions(&self) -> Result<String, ConfigError> {
        let prompt = crate::prompts::load_server_prompt(&self.prompts_dir)?;
        Ok(crate::prompts::build_instructions(
            &prompt,
            self.enable_transcript,
        ))
    }

    /// Load and validate `prompts/tools/*.md` descriptions for all registered tools.
    pub fn load_tool_descriptions(&self) -> Result<BTreeMap<String, String>, ConfigError> {
        crate::prompts::load_tool_descriptions(&self.prompts_dir, self.enable_transcript)
    }

    pub fn load(config_path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(config_path)?;
        let file: FileConfig = toml::from_str(&text)?;
        file.ttl_seconds.validate()?;
        let search_budget = env_i64("YOUTUBE_SEARCH_BUDGET", file.search_budget)?;
        let non_search_budget = env_i64("YOUTUBE_NON_SEARCH_BUDGET", file.non_search_budget)?;
        let transcript_budget = env_i64("YOUTUBE_TRANSCRIPT_BUDGET", file.transcript_budget)?;
        let cache_dir = std::env::var_os("YT_RUST_MCP_CACHE_DIR")
            .map(PathBuf::from)
            .or(file.cache_dir)
            .or_else(|| dirs::cache_dir().map(|d| d.join("yt-rust-mcp")))
            .unwrap_or_else(|| PathBuf::from("yt-rust-mcp-cache"));
        let prompts_dir = std::env::var_os("YT_RUST_MCP_PROMPTS")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("prompts"));
        let skills_dir = std::env::var_os("YT_RUST_MCP_SKILLS")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("skills"));
        Ok(Self {
            search_budget,
            non_search_budget,
            transcript_budget,
            max_entries: file.max_entries,
            max_pages_hard_cap: file.max_pages_hard_cap,
            sqlite_page_cache_kib: file.sqlite_page_cache_kib,
            ttl_seconds: file.ttl_seconds,
            db_path: cache_dir.join("yt-rust-mcp.db"),
            cache_dir,
            prompts_dir,
            skills_dir,
            enable_transcript: env_flag("ENABLE_MCP_TRANSCRIPT"),
            transcript_default_lang: env_trimmed("DEFAULT_TRANSCRIPT_LANGUAGE"),
        })
    }
}

fn env_i64(name: &'static str, default: i64) -> Result<i64, ConfigError> {
    match std::env::var(name) {
        Ok(value) => value
            .parse()
            .map_err(|_| ConfigError::BadInt { name, value }),
        Err(_) => Ok(default),
    }
}

/// True only for `1` or `true` (ASCII case-insensitive). Unset/other → false.
fn env_flag(name: &str) -> bool {
    match std::env::var(name) {
        Ok(value) => matches!(value.to_ascii_lowercase().as_str(), "1" | "true"),
        Err(_) => false,
    }
}

/// Non-empty trimmed env value, lowercased. Blank/unset → None.
fn env_trimmed(name: &str) -> Option<String> {
    std::env::var(name).ok().and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_ascii_lowercase())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::Mutex;

    // Serialize tests that mutate process-wide env vars like YT_RUST_MCP_CACHE_DIR.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn env_budget_overrides_toml() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("yt-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("default.toml");
        let mut file = std::fs::File::create(&path).unwrap();
        write!(
            file,
            "search_budget = 100\nnon_search_budget = 10000\ntranscript_budget = 200\nmax_entries = 10000\nmax_pages_hard_cap = 5\nsqlite_page_cache_kib = 2048\ncache_dir = \"/tmp/yt-default\"\n"
        )
        .unwrap();
        write!(
            file,
            "[ttl_seconds]\nsearch = 3600\nvideos = 86400\nchannels = 604800\nplaylists = 604800\nplaylist_items = 86400\ntranscript = 86400\n"
        )
        .unwrap();
        std::env::set_var("YOUTUBE_SEARCH_BUDGET", "7");
        std::env::set_var("YT_RUST_MCP_CACHE_DIR", dir.join("cache").to_str().unwrap());
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.search_budget, 7);
        assert_eq!(cfg.non_search_budget, 10_000);
        assert_eq!(cfg.transcript_budget, 200);
        assert_eq!(cfg.ttl_seconds.transcript, 86400);
        assert_eq!(cfg.ttl_seconds.search, 3600);
        assert_eq!(cfg.db_path, dir.join("cache").join("yt-rust-mcp.db"));
        assert!(!cfg.enable_transcript);
        std::env::remove_var("YOUTUBE_SEARCH_BUDGET");
        std::env::remove_var("YT_RUST_MCP_CACHE_DIR");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enable_transcript_flag_is_off_unless_one_or_true() {
        assert!(!env_flag("ENABLE_MCP_TRANSCRIPT_TEST_UNSET"));
        std::env::set_var("ENABLE_MCP_TRANSCRIPT_TEST", "0");
        assert!(!env_flag("ENABLE_MCP_TRANSCRIPT_TEST"));
        std::env::set_var("ENABLE_MCP_TRANSCRIPT_TEST", "true");
        assert!(env_flag("ENABLE_MCP_TRANSCRIPT_TEST"));
        std::env::set_var("ENABLE_MCP_TRANSCRIPT_TEST", "1");
        assert!(env_flag("ENABLE_MCP_TRANSCRIPT_TEST"));
        std::env::remove_var("ENABLE_MCP_TRANSCRIPT_TEST");
    }

    #[test]
    fn default_transcript_language_comes_from_env() {
        let _guard = ENV_LOCK.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("yt-cfg-lang-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("default.toml");
        let mut file = std::fs::File::create(&path).unwrap();
        write!(
            file,
            "search_budget = 100\nnon_search_budget = 10000\ntranscript_budget = 200\nmax_entries = 10000\nmax_pages_hard_cap = 5\nsqlite_page_cache_kib = 2048\ncache_dir = \"/tmp/yt-default\"\n"
        )
        .unwrap();
        write!(
            file,
            "[ttl_seconds]\nsearch = 3600\nvideos = 86400\nchannels = 604800\nplaylists = 604800\nplaylist_items = 86400\ntranscript = 86400\n"
        )
        .unwrap();
        std::env::remove_var("DEFAULT_TRANSCRIPT_LANGUAGE");
        std::env::set_var("YT_RUST_MCP_CACHE_DIR", dir.join("cache").to_str().unwrap());
        let unset = Config::load(&path).unwrap();
        assert_eq!(unset.transcript_default_lang, None);

        std::env::set_var("DEFAULT_TRANSCRIPT_LANGUAGE", "en");
        let set = Config::load(&path).unwrap();
        assert_eq!(set.transcript_default_lang.as_deref(), Some("en"));

        std::env::set_var("DEFAULT_TRANSCRIPT_LANGUAGE", "  EN  ");
        let trimmed = Config::load(&path).unwrap();
        assert_eq!(trimmed.transcript_default_lang.as_deref(), Some("en"));

        std::env::set_var("DEFAULT_TRANSCRIPT_LANGUAGE", "   ");
        let blank = Config::load(&path).unwrap();
        assert_eq!(blank.transcript_default_lang, None);

        std::env::remove_var("DEFAULT_TRANSCRIPT_LANGUAGE");
        std::env::remove_var("YT_RUST_MCP_CACHE_DIR");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write_temp_config(tag: &str, body: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "yt-cfg-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, body).unwrap();
        (dir, path)
    }

    fn config_toml_with_ttls(search: &str, transcript: &str) -> String {
        format!(
            "search_budget = 100\n\
             non_search_budget = 10000\n\
             transcript_budget = 200\n\
             max_entries = 10000\n\
             max_pages_hard_cap = 5\n\
             sqlite_page_cache_kib = 2048\n\
             [ttl_seconds]\n\
             search = {search}\n\
             videos = 86400\n\
             channels = 604800\n\
             playlists = 604800\n\
             playlist_items = 86400\n\
             transcript = {transcript}\n"
        )
    }

    #[test]
    fn default_toml_sets_thirty_day_transcript_ttl() {
        let default_path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/config/default.toml"));
        let cfg = Config::load(default_path).unwrap();
        assert_eq!(cfg.ttl_seconds.search, 3_600);
        assert_eq!(cfg.ttl_seconds.videos, 86_400);
        assert_eq!(cfg.ttl_seconds.channels, 604_800);
        assert_eq!(cfg.ttl_seconds.playlists, 604_800);
        assert_eq!(cfg.ttl_seconds.playlist_items, 86_400);
        assert_eq!(cfg.ttl_seconds.transcript, 2_592_000);
    }

    #[test]
    fn custom_transcript_ttl_override_is_accepted() {
        for ttl in [1_i64, 7_200, 604_800] {
            let body = config_toml_with_ttls("3600", &ttl.to_string());
            let (dir, path) = write_temp_config("ttl-ok", &body);
            let cfg = Config::load(&path).unwrap();
            assert_eq!(cfg.ttl_seconds.transcript, ttl);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn non_positive_ttls_are_rejected_cleanly() {
        for (search, transcript, expected_field, expected_val) in [
            ("3600", "0", "transcript", 0),
            ("3600", "-60", "transcript", -60),
            ("0", "2592000", "search", 0),
            ("-1", "2592000", "search", -1),
        ] {
            let body = config_toml_with_ttls(search, transcript);
            let (dir, path) = write_temp_config("ttl-nonpos", &body);
            let err = Config::load(&path).unwrap_err();
            assert!(
                matches!(
                    err,
                    ConfigError::InvalidTtl { field, value }
                    if field == expected_field && value == expected_val
                ),
                "unexpected error for ({search}, {transcript}): {err}"
            );
            assert!(err
                .to_string()
                .contains(&format!("ttl_seconds.{expected_field}")));
            assert!(err.to_string().contains("> 0"));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn non_integer_transcript_ttl_is_rejected_cleanly() {
        for bad in ["\"30d\"", "1.5", "true"] {
            let body = config_toml_with_ttls("3600", bad);
            let (dir, path) = write_temp_config("ttl-badtype", &body);
            let err = Config::load(&path).unwrap_err();
            assert!(
                matches!(err, ConfigError::Parse(_)),
                "expected Parse error for {bad}, got: {err}"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
