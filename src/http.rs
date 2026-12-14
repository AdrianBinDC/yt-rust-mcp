//! Streamable HTTP transport: `GET /health` and MCP at `/mcp`.

use std::sync::Arc;

use axum::{http::StatusCode, response::IntoResponse, routing::get, Router};
use rmcp::transport::streamable_http_server::{
    session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
};
use tracing::info;

use crate::server::YoutubeServer;
use crate::transport_opts::{HttpOptions, DEFAULT_HTTP_BIND};

/// Build `StreamableHttpServerConfig` from resolved `HttpOptions`.
pub fn build_http_config(opts: &HttpOptions) -> StreamableHttpServerConfig {
    let mut config = StreamableHttpServerConfig::default()
        .with_json_response(true)
        .with_legacy_session_mode(!opts.stateless)
        .enforce_origin_validation();
    if let Some(hosts) = &opts.allowed_hosts {
        config = config.with_allowed_hosts(hosts.clone());
    }
    if !opts.allowed_origins.is_empty() {
        config = config.with_allowed_origins(opts.allowed_origins.clone());
    }
    config
}

/// Build `/health` plus Streamable HTTP `/mcp` using default `HttpOptions` (no bearer auth).
pub fn build_router(server: YoutubeServer) -> Router {
    build_router_with_config(
        server,
        build_http_config(&HttpOptions::with_bind(DEFAULT_HTTP_BIND)),
    )
}

/// Build `/health` plus Streamable HTTP `/mcp` with an explicit `StreamableHttpServerConfig`.
pub fn build_router_with_config(
    server: YoutubeServer,
    config: StreamableHttpServerConfig,
) -> Router {
    let server = Arc::new(server);
    let factory = move || Ok(server.as_ref().clone());
    let mcp_service =
        StreamableHttpService::new(factory, Arc::new(LocalSessionManager::default()), config);
    Router::new()
        .route("/health", get(health))
        .nest_service("/mcp", mcp_service)
}

/// Serve Streamable HTTP at `/mcp` plus `GET /health`.
pub async fn run_http(
    opts: &HttpOptions,
    server: YoutubeServer,
) -> Result<(), Box<dyn std::error::Error>> {
    let addr: std::net::SocketAddr = opts
        .bind
        .parse()
        .map_err(|e| format!("invalid bind address '{}': {e}", opts.bind))?;
    let config = build_http_config(opts);
    let cancel = config.cancellation_token.clone();
    let app = build_router_with_config(server, config);
    info!(%addr, stateless = opts.stateless, "http transport starting");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            info!("shutdown signal received, cancelling active sessions");
            cancel.cancel();
        })
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

async fn health() -> impl IntoResponse {
    (
        StatusCode::OK,
        [("content-type", "application/json")],
        r#"{"ok":true}"#,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::store::Store;
    use crate::youtube::ReqwestYoutube;
    use http::{header, Request};
    use std::path::PathBuf;
    use tower::ServiceExt;

    fn test_server() -> YoutubeServer {
        let db = std::env::temp_dir().join(format!(
            "yt-http-health-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("config/default.toml");
        let mut config = Config::load(&config_path).unwrap();
        config.db_path = db;
        config.enable_transcript = false;
        let store = Store::open(&config.db_path, config.sqlite_page_cache_kib).unwrap();
        let http = ReqwestYoutube::new("dummy".into()).unwrap();
        YoutubeServer::new(config, store, http, None, "test".into())
    }

    fn discover_request(host: &str, origin: Option<&str>) -> Request<axum::body::Body> {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::HOST, host)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2026-07-28")
            .header("Mcp-Method", "server/discover");
        if let Some(origin) = origin {
            builder = builder.header(header::ORIGIN, origin);
        }
        builder
            .body(axum::body::Body::from(
                r#"{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}"#,
            ))
            .unwrap()
    }

    #[tokio::test]
    async fn health_returns_200_json_with_content_type() {
        // blocking reqwest client must not be built on a tokio worker thread
        let server = tokio::task::spawn_blocking(test_server).await.unwrap();
        let app = build_router(server);
        let req = Request::builder()
            .uri("/health")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/json")
        );
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(&body[..], br#"{"ok":true}"#);
    }

    #[tokio::test]
    async fn origin_validation_rejects_disallowed_and_allows_missing_or_allowlisted() {
        let server = tokio::task::spawn_blocking(test_server).await.unwrap();
        let app = build_router(server.clone());

        // Non-browser client (no Origin header) succeeds and returns direct JSON.
        let ok_resp = app
            .clone()
            .oneshot(discover_request("127.0.0.1:8087", None))
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        assert_eq!(
            ok_resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/json")
        );
        assert!(ok_resp.headers().get("Mcp-Session-Id").is_none());

        // Browser Origin when allowlist is empty is rejected with 403.
        let bad_origin = app
            .oneshot(discover_request(
                "127.0.0.1:8087",
                Some("https://evil.example"),
            ))
            .await
            .unwrap();
        assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

        // Allowlisted Origin succeeds while non-allowlisted Origin still gets 403.
        let opts = HttpOptions {
            bind: DEFAULT_HTTP_BIND.to_string(),
            stateless: false,
            allowed_hosts: None,
            allowed_origins: vec!["https://app.example.com:443".to_string()],
        };
        let allow_app = build_router_with_config(server, build_http_config(&opts));
        let allowed_resp = allow_app
            .clone()
            .oneshot(discover_request(
                "127.0.0.1:8087",
                Some("https://app.example.com"),
            ))
            .await
            .unwrap();
        assert_eq!(allowed_resp.status(), StatusCode::OK);

        let rejected_resp = allow_app
            .oneshot(discover_request(
                "127.0.0.1:8087",
                Some("https://other.example.com"),
            ))
            .await
            .unwrap();
        assert_eq!(rejected_resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn host_allowlist_blocks_unlisted_host_and_accepts_configured_host() {
        let server = tokio::task::spawn_blocking(test_server).await.unwrap();
        let app = build_router(server.clone());

        let bad_host = app
            .oneshot(discover_request("evil.example:8087", None))
            .await
            .unwrap();
        assert!(bad_host.status().is_client_error());

        let opts = HttpOptions {
            bind: DEFAULT_HTTP_BIND.to_string(),
            stateless: false,
            allowed_hosts: Some(vec!["yt-rust-mcp:8087".to_string()]),
            allowed_origins: vec![],
        };
        let custom_app = build_router_with_config(server, build_http_config(&opts));
        let good_custom_host = custom_app
            .oneshot(discover_request("yt-rust-mcp:8087", None))
            .await
            .unwrap();
        assert_eq!(good_custom_host.status(), StatusCode::OK);
    }
}
