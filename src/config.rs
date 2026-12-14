use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use thiserror::Error;

const DEFAULT_CONFIG_TOML: &str = include_str!("../config/default.toml");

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
    #[error("invalid {field}: {value} (must be >= 0)")]
    InvalidBudget { field: &'static str, value: i64 },
    #[error("invalid {field}: {value} (must be > 0)")]
    InvalidLimit { field: &'static str, value: i64 },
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
    /// Optional global inline character cap for `youtube_transcript` responses.
    pub transcript_max_inline_chars: Option<usize>,
    /// True when a layered user override TOML file was applied on top of base config.
    pub user_config_loaded: bool,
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
    #[serde(default)]
    transcript_max_inline_chars: Option<usize>,
    ttl_seconds: TtlSeconds,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartialTtlSeconds {
    search: Option<i64>,
    videos: Option<i64>,
    channels: Option<i64>,
    playlists: Option<i64>,
    playlist_items: Option<i64>,
    transcript: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PartialConfig {
    search_budget: Option<i64>,
    non_search_budget: Option<i64>,
    transcript_budget: Option<i64>,
    max_entries: Option<i64>,
    max_pages_hard_cap: Option<u32>,
    sqlite_page_cache_kib: Option<i64>,
    cache_dir: Option<PathBuf>,
    transcript_max_inline_chars: Option<usize>,
    ttl_seconds: Option<PartialTtlSeconds>,
}

impl FileConfig {
    fn apply(&mut self, patch: PartialConfig) {
        if let Some(v) = patch.search_budget {
            self.search_budget = v;
        }
        if let Some(v) = patch.non_search_budget {
            self.non_search_budget = v;
        }
        if let Some(v) = patch.transcript_budget {
            self.transcript_budget = v;
        }
        if let Some(v) = patch.max_entries {
            self.max_entries = v;
        }
        if let Some(v) = patch.max_pages_hard_cap {
            self.max_pages_hard_cap = v;
        }
        if let Some(v) = patch.sqlite_page_cache_kib {
            self.sqlite_page_cache_kib = v;
        }
        if let Some(v) = patch.cache_dir {
            self.cache_dir = Some(v);
        }
        if let Some(v) = patch.transcript_max_inline_chars {
            self.transcript_max_inline_chars = Some(v);
        }
        if let Some(ttl) = patch.ttl_seconds {
            if let Some(v) = ttl.search {
                self.ttl_seconds.search = v;
            }
            if let Some(v) = ttl.videos {
                self.ttl_seconds.videos = v;
            }
            if let Some(v) = ttl.channels {
                self.ttl_seconds.channels = v;
            }
            if let Some(v) = ttl.playlists {
                self.ttl_seconds.playlists = v;
            }
            if let Some(v) = ttl.playlist_items {
                self.ttl_seconds.playlist_items = v;
            }
            if let Some(v) = ttl.transcript {
                self.ttl_seconds.transcript = v;
            }
        }
    }
}

fn resolve_cache_dir(file_cache_dir: Option<PathBuf>) -> PathBuf {
    std::env::var_os("YT_RUST_MCP_CACHE_DIR")
        .map(PathBuf::from)
        .or(file_cache_dir)
        .or_else(|| dirs::cache_dir().map(|d| d.join("yt-rust-mcp")))
        .unwrap_or_else(|| PathBuf::from("yt-rust-mcp-cache"))
}

fn load_base_merged(base_path: &Path) -> Result<FileConfig, ConfigError> {
    let mut base: FileConfig = toml::from_str(DEFAULT_CONFIG_TOML)?;
    let text = std::fs::read_to_string(base_path)?;
    let patch: PartialConfig = toml::from_str(&text)?;
    base.apply(patch);
    Ok(base)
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
        Self::load_with_override(config_path, None)
    }

    /// Load `config_path` overlaid onto compiled-in defaults, optionally applying a
    /// partial `user_override` TOML file, then env overrides.
    pub fn load_with_override(
        config_path: &Path,
        user_override: Option<&Path>,
    ) -> Result<Self, ConfigError> {
        let mut file = load_base_merged(config_path)?;
        let user_config_loaded = match user_override {
            Some(path) => {
                let text = std::fs::read_to_string(path)?;
                let patch: PartialConfig = toml::from_str(&text)?;
                file.apply(patch);
                true
            }
            None => false,
        };
        file.ttl_seconds.validate()?;
        let search_budget = env_i64("YOUTUBE_SEARCH_BUDGET", file.search_budget)?;
        let non_search_budget = env_i64("YOUTUBE_NON_SEARCH_BUDGET", file.non_search_budget)?;
        let transcript_budget = env_i64("YOUTUBE_TRANSCRIPT_BUDGET", file.transcript_budget)?;
        for (field, value) in [
            ("search_budget", search_budget),
            ("non_search_budget", non_search_budget),
            ("transcript_budget", transcript_budget),
        ] {
            if value < 0 {
                return Err(ConfigError::InvalidBudget { field, value });
            }
        }
        if let Some(0) = file.transcript_max_inline_chars {
            return Err(ConfigError::InvalidLimit {
                field: "transcript_max_inline_chars",
                value: 0,
            });
        }
        let transcript_max_inline_chars = match env_trimmed("YOUTUBE_TRANSCRIPT_MAX_INLINE_CHARS") {
            Some(raw) => {
                let parsed: i64 = raw.parse().map_err(|_| ConfigError::BadInt {
                    name: "YOUTUBE_TRANSCRIPT_MAX_INLINE_CHARS",
                    value: raw,
                })?;
                if parsed <= 0 {
                    return Err(ConfigError::InvalidLimit {
                        field: "transcript_max_inline_chars",
                        value: parsed,
                    });
                }
                Some(parsed as usize)
            }
            None => file.transcript_max_inline_chars,
        };
        let cache_dir = resolve_cache_dir(file.cache_dir);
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
            transcript_max_inline_chars,
            user_config_loaded,
        })
    }

    /// Load base config plus an explicit (`YT_RUST_MCP_USER_CONFIG`) or auto-discovered
    /// partial user override (`<cache_dir>/config.toml`, XDG config, or `<base_dir>/local.toml`).
    pub fn load_layered(base_path: &Path) -> Result<Self, ConfigError> {
        let base = load_base_merged(base_path)?;
        let provisional_cache_dir = resolve_cache_dir(base.cache_dir);

        let explicit = std::env::var_os("YT_RUST_MCP_USER_CONFIG")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty());

        let override_path = if let Some(path) = explicit {
            Some(path)
        } else {
            let base_canon = std::fs::canonicalize(base_path).ok();
            let mut candidates = vec![provisional_cache_dir.join("config.toml")];
            if let Some(dir) = dirs::config_dir() {
                candidates.push(dir.join("yt-rust-mcp").join("config.toml"));
            }
            if let Some(parent) = base_path.parent().filter(|p| !p.as_os_str().is_empty()) {
                candidates.push(parent.join("local.toml"));
            }
            candidates.into_iter().find(|candidate| {
                if !candidate.is_file() {
                    return false;
                }
                match (&base_canon, std::fs::canonicalize(candidate).ok()) {
                    (Some(b), Some(c)) => b != &c,
                    _ => true,
                }
            })
        };

        let cfg = Self::load_with_override(base_path, override_path.as_deref())?;
        tracing::debug!(
            user_config_loaded = cfg.user_config_loaded,
            transcript_budget = cfg.transcript_budget,
            "config loaded"
        );
        Ok(cfg)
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

    #[test]
    fn partial_override_merges_single_budget_and_single_ttl_over_defaults() {
        let _guard = ENV_LOCK.lock().unwrap();
        let default_path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/config/default.toml"));
        let (dir, override_path) = write_temp_config(
            "partial-override",
            "transcript_budget = 1000\n[ttl_seconds]\nsearch = 7200\n",
        );
        std::env::remove_var("YOUTUBE_TRANSCRIPT_BUDGET");
        let cfg = Config::load_with_override(default_path, Some(&override_path)).unwrap();
        assert!(cfg.user_config_loaded);
        assert_eq!(cfg.transcript_budget, 1000);
        assert_eq!(cfg.search_budget, 100);
        assert_eq!(cfg.non_search_budget, 10_000);
        assert_eq!(cfg.ttl_seconds.search, 7200);
        assert_eq!(cfg.ttl_seconds.transcript, 2_592_000);
        assert_eq!(cfg.ttl_seconds.videos, 86_400);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_field_in_override_is_rejected() {
        let default_path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/config/default.toml"));
        let (dir, override_path) = write_temp_config("unknown-field", "bogus_key = 42\n");
        let err = Config::load_with_override(default_path, Some(&override_path)).unwrap_err();
        assert!(
            matches!(err, ConfigError::Parse(_)),
            "expected Parse error for unknown field, got: {err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn negative_budget_is_rejected() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::remove_var("YOUTUBE_TRANSCRIPT_BUDGET");
        let default_path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/config/default.toml"));
        let (dir, override_path) = write_temp_config("neg-budget", "transcript_budget = -1\n");
        let err = Config::load_with_override(default_path, Some(&override_path)).unwrap_err();
        assert!(
            matches!(
                err,
                ConfigError::InvalidBudget {
                    field: "transcript_budget",
                    value: -1
                }
            ),
            "unexpected error: {err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn layered_precedence_defaults_then_user_override_then_env() {
        let _guard = ENV_LOCK.lock().unwrap();
        let default_path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/config/default.toml"));
        let (dir, override_path) = write_temp_config(
            "layered-prec",
            "transcript_budget = 1000\nsearch_budget = 50\n",
        );
        std::env::set_var("YT_RUST_MCP_USER_CONFIG", &override_path);
        std::env::set_var("YOUTUBE_TRANSCRIPT_BUDGET", "1500");
        std::env::remove_var("YOUTUBE_SEARCH_BUDGET");

        let cfg = Config::load_layered(default_path).unwrap();
        assert!(cfg.user_config_loaded);
        assert_eq!(cfg.transcript_budget, 1500);
        assert_eq!(cfg.search_budget, 50);

        std::env::remove_var("YT_RUST_MCP_USER_CONFIG");
        std::env::remove_var("YOUTUBE_TRANSCRIPT_BUDGET");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn layered_auto_discovers_cache_dir_config_toml_over_local_toml() {
        let _guard = ENV_LOCK.lock().unwrap();
        let (dir, base_path) = write_temp_config("layered-auto", "search_budget = 100\n");
        let cache_dir = dir.join("cache");
        let xdg_dir = dir.join("xdg");
        std::fs::create_dir_all(&cache_dir).unwrap();
        std::fs::create_dir_all(&xdg_dir).unwrap();
        std::fs::write(dir.join("local.toml"), "transcript_budget = 333\n").unwrap();
        std::fs::write(cache_dir.join("config.toml"), "transcript_budget = 999\n").unwrap();

        std::env::remove_var("YT_RUST_MCP_USER_CONFIG");
        std::env::remove_var("YOUTUBE_TRANSCRIPT_BUDGET");
        std::env::set_var("YT_RUST_MCP_CACHE_DIR", &cache_dir);
        std::env::set_var("XDG_CONFIG_HOME", &xdg_dir);

        let cfg = Config::load_layered(&base_path).unwrap();
        assert!(cfg.user_config_loaded);
        assert_eq!(cfg.transcript_budget, 999);

        std::env::remove_var("YT_RUST_MCP_CACHE_DIR");
        std::env::remove_var("XDG_CONFIG_HOME");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explicit_user_config_env_fails_loudly_when_missing() {
        let _guard = ENV_LOCK.lock().unwrap();
        let default_path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/config/default.toml"));
        std::env::set_var(
            "YT_RUST_MCP_USER_CONFIG",
            "/nonexistent-yt-user-config.toml",
        );
        let err = Config::load_layered(default_path).unwrap_err();
        assert!(
            matches!(err, ConfigError::Read(_)),
            "expected Read error, got: {err}"
        );
        std::env::remove_var("YT_RUST_MCP_USER_CONFIG");
    }
}
