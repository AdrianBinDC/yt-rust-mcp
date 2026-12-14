//! CLI / env selection for stdio vs Streamable HTTP.

/// Default bind for `--http` when neither flag nor env sets an address.
pub const DEFAULT_HTTP_BIND: &str = "127.0.0.1:8087";

/// Resolved Streamable HTTP options after CLI + env.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpOptions {
    pub bind: String,
    /// When true, disable legacy (`<= 2025-11-25`) session mode.
    pub stateless: bool,
    /// Optional `Host` header allowlist override (`None` keeps `rmcp` loopback default).
    pub allowed_hosts: Option<Vec<String>>,
    /// Browser `Origin` header allowlist (empty rejects all `Origin` headers when enforced).
    pub allowed_origins: Vec<String>,
}

impl HttpOptions {
    pub fn with_bind(bind: impl Into<String>) -> Self {
        Self {
            bind: bind.into(),
            stateless: false,
            allowed_hosts: None,
            allowed_origins: Vec::new(),
        }
    }
}

/// Resolved transport after CLI + env.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportMode {
    Stdio,
    Http(HttpOptions),
}

/// Decide transport from `--http` / `--stdio` / `--stateless` and env.
///
/// Env:
/// - `YT_RUST_MCP_HTTP=1|true` enables HTTP when `--http` was not passed.
/// - `YT_RUST_MCP_BIND` overrides the bind string when HTTP is selected.
/// - `YT_RUST_MCP_STATELESS=1|true` disables legacy session mode.
/// - `YT_RUST_MCP_ALLOWED_HOSTS` comma-separated Host allowlist override.
/// - `YT_RUST_MCP_ALLOWED_ORIGINS` comma-separated Origin allowlist.
///
/// `--http` wins over `--stdio`. Explicit `--stdio` with HTTP env still forces stdio
/// unless `--http` is set.
pub fn resolve_transport(
    http_flag: bool,
    stdio_flag: bool,
    bind_flag: Option<String>,
    stateless_flag: bool,
) -> TransportMode {
    let env_http = env_truthy("YT_RUST_MCP_HTTP");
    let use_http = http_flag || (env_http && !stdio_flag);
    if !use_http {
        return TransportMode::Stdio;
    }
    let bind = bind_flag
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::var("YT_RUST_MCP_BIND")
                .ok()
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| DEFAULT_HTTP_BIND.to_string());
    let stateless = stateless_flag || env_truthy("YT_RUST_MCP_STATELESS");
    let allowed_hosts = env_csv("YT_RUST_MCP_ALLOWED_HOSTS");
    let allowed_origins = env_csv("YT_RUST_MCP_ALLOWED_ORIGINS").unwrap_or_default();
    TransportMode::Http(HttpOptions {
        bind,
        stateless,
        allowed_hosts,
        allowed_origins,
    })
}

fn env_csv(name: &str) -> Option<Vec<String>> {
    let raw = std::env::var(name).ok()?;
    let items: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if items.is_empty() {
        None
    } else {
        Some(items)
    }
}

fn env_truthy(name: &str) -> bool {
    match std::env::var(name) {
        Ok(v) => {
            let v = v.trim();
            v == "1" || v.eq_ignore_ascii_case("true")
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // Env mutation must be serialized across tests in this process.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn clear_http_env() {
        std::env::remove_var("YT_RUST_MCP_HTTP");
        std::env::remove_var("YT_RUST_MCP_BIND");
        std::env::remove_var("YT_RUST_MCP_STATELESS");
        std::env::remove_var("YT_RUST_MCP_ALLOWED_HOSTS");
        std::env::remove_var("YT_RUST_MCP_ALLOWED_ORIGINS");
    }

    #[test]
    fn default_is_stdio() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_http_env();
        assert_eq!(
            resolve_transport(false, false, None, false),
            TransportMode::Stdio
        );
    }

    #[test]
    fn http_flag_uses_default_bind() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_http_env();
        assert_eq!(
            resolve_transport(true, false, None, false),
            TransportMode::Http(HttpOptions::with_bind(DEFAULT_HTTP_BIND))
        );
    }

    #[test]
    fn http_flag_uses_bind_flag() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_http_env();
        assert_eq!(
            resolve_transport(true, false, Some("0.0.0.0:8083".into()), false),
            TransportMode::Http(HttpOptions::with_bind("0.0.0.0:8083"))
        );
    }

    #[test]
    fn env_http_enables_http() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_http_env();
        std::env::set_var("YT_RUST_MCP_HTTP", "1");
        assert_eq!(
            resolve_transport(false, false, None, false),
            TransportMode::Http(HttpOptions::with_bind(DEFAULT_HTTP_BIND))
        );
        clear_http_env();
    }

    #[test]
    fn env_bind_overrides_default() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_http_env();
        std::env::set_var("YT_RUST_MCP_HTTP", "true");
        std::env::set_var("YT_RUST_MCP_BIND", "127.0.0.1:9999");
        assert_eq!(
            resolve_transport(false, false, None, false),
            TransportMode::Http(HttpOptions::with_bind("127.0.0.1:9999"))
        );
        clear_http_env();
    }

    #[test]
    fn explicit_stdio_beats_env_http() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_http_env();
        std::env::set_var("YT_RUST_MCP_HTTP", "1");
        assert_eq!(
            resolve_transport(false, true, None, false),
            TransportMode::Stdio
        );
        clear_http_env();
    }

    #[test]
    fn http_flag_beats_stdio_flag() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_http_env();
        assert_eq!(
            resolve_transport(true, true, None, false),
            TransportMode::Http(HttpOptions::with_bind(DEFAULT_HTTP_BIND))
        );
    }

    #[test]
    fn stateless_and_host_origin_allowlists_parse_from_flag_and_env() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_http_env();
        assert_eq!(
            resolve_transport(true, false, None, true),
            TransportMode::Http(HttpOptions {
                bind: DEFAULT_HTTP_BIND.to_string(),
                stateless: true,
                allowed_hosts: None,
                allowed_origins: vec![],
            })
        );

        std::env::set_var("YT_RUST_MCP_STATELESS", "true");
        std::env::set_var(
            "YT_RUST_MCP_ALLOWED_HOSTS",
            " localhost , yt-rust-mcp:8087 , ",
        );
        std::env::set_var(
            "YT_RUST_MCP_ALLOWED_ORIGINS",
            "https://app.example.com, http://localhost:*",
        );
        assert_eq!(
            resolve_transport(true, false, None, false),
            TransportMode::Http(HttpOptions {
                bind: DEFAULT_HTTP_BIND.to_string(),
                stateless: true,
                allowed_hosts: Some(vec![
                    "localhost".to_string(),
                    "yt-rust-mcp:8087".to_string(),
                ]),
                allowed_origins: vec![
                    "https://app.example.com".to_string(),
                    "http://localhost:*".to_string(),
                ],
            })
        );
        clear_http_env();
    }
}
