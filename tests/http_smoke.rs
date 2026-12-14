//! Starts the real binary with `--http`, checks `/health` and MCP initialize.
//! No network to YouTube: initialize never calls Google.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn spawn_http(port: u16) -> (Child, std::path::PathBuf) {
    let cache = std::env::temp_dir().join(format!("yt-http-smoke-{}-{}", std::process::id(), port));
    let child = Command::new(env!("CARGO_BIN_EXE_yt-rust-mcp"))
        .arg("--http")
        .arg("--bind")
        .arg(format!("127.0.0.1:{port}"))
        .env("YOUTUBE_API_KEY", "dummy-key")
        .env(
            "YT_RUST_MCP_CONFIG",
            concat!(env!("CARGO_MANIFEST_DIR"), "/config/default.toml"),
        )
        .env(
            "YT_RUST_MCP_PROMPTS",
            concat!(env!("CARGO_MANIFEST_DIR"), "/prompts"),
        )
        .env(
            "YT_RUST_MCP_SKILLS",
            concat!(env!("CARGO_MANIFEST_DIR"), "/skills"),
        )
        .env("YT_RUST_MCP_CACHE_DIR", &cache)
        .env_remove("ENABLE_MCP_TRANSCRIPT")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    (child, cache)
}

fn wait_health(port: u16, timeout: Duration) {
    let url = format!("http://127.0.0.1:{port}/health");
    let start = Instant::now();
    loop {
        if let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port)) {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let req = format!(
                "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            );
            if stream.write_all(req.as_bytes()).is_ok() {
                let mut buf = String::new();
                let _ = stream.read_to_string(&mut buf);
                if buf.contains("200")
                    && buf
                        .to_ascii_lowercase()
                        .contains("content-type: application/json")
                    && buf.contains(r#"{"ok":true}"#)
                {
                    return;
                }
            }
        }
        if start.elapsed() > timeout {
            panic!("server did not become healthy on {url}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn http_post_json(port: u16, path: &str, headers: &[(&str, &str)], body: &str) -> String {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut extra = String::new();
    for (k, v) in headers {
        extra.push_str(&format!("{k}: {v}\r\n"));
    }
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).unwrap();
    let mut buf = String::new();
    stream.read_to_string(&mut buf).unwrap();
    buf
}

fn parse_http_jsonrpc(raw: &str) -> serde_json::Value {
    let (head, body) = raw
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("missing HTTP header separator in response:\n{raw}"));
    assert!(
        head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200"),
        "expected HTTP 200, got:\n{raw}"
    );
    // Streamable HTTP may return either direct JSON or SSE `data: {...}` lines.
    if let Some(data_line) = body
        .lines()
        .filter_map(|line| line.strip_prefix("data:").map(str::trim))
        .find(|line| !line.is_empty())
    {
        return serde_json::from_str(data_line)
            .unwrap_or_else(|e| panic!("invalid SSE JSON `{data_line}`: {e}\nraw:\n{raw}"));
    }
    serde_json::from_str(body.trim())
        .unwrap_or_else(|e| panic!("invalid JSON body `{body}`: {e}\nraw:\n{raw}"))
}

fn assert_expected_server_info(info: &serde_json::Value, context: &str) {
    assert_eq!(info["name"], "yt-rust-mcp", "{context}: {info}");
    assert_eq!(
        info["version"],
        env!("CARGO_PKG_VERSION"),
        "{context}: {info}"
    );
    assert_eq!(info["title"], "YouTube Read-Only MCP", "{context}: {info}");
    assert_eq!(
        info["description"],
        env!("CARGO_PKG_DESCRIPTION"),
        "{context}: {info}"
    );
    assert_eq!(
        info["websiteUrl"], "https://github.com/AdrianBinDC/yt-rust-mcp",
        "{context}: {info}"
    );
}

#[test]
fn http_health_and_initialize() {
    let port = free_port();
    let (mut child, _cache) = spawn_http(port);
    let stderr = child.stderr.take();

    let result = std::panic::catch_unwind(|| {
        wait_health(port, Duration::from_secs(15));

        let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"http-smoke","version":"0"}}}"#;
        let resp = http_post_json(port, "/mcp", &[], init);
        let init_json = parse_http_jsonrpc(&resp);
        assert_expected_server_info(&init_json["result"]["serverInfo"], "legacy initialize");

        let discover = r#"{"jsonrpc":"2.0","id":2,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}"#;
        let discover_resp = http_post_json(
            port,
            "/mcp",
            &[
                ("MCP-Protocol-Version", "2026-07-28"),
                ("Mcp-Method", "server/discover"),
            ],
            discover,
        );
        let (discover_head, _) = discover_resp
            .split_once("\r\n\r\n")
            .expect("missing HTTP header separator");
        let discover_head_lower = discover_head.to_ascii_lowercase();
        assert!(
            discover_head_lower.contains("content-type: application/json"),
            "expected direct application/json response, got:\n{discover_head}"
        );
        assert!(
            !discover_head_lower.contains("mcp-session-id:"),
            "2026-07-28 stateless discover must not set Mcp-Session-Id:\n{discover_head}"
        );
        let discover_json = parse_http_jsonrpc(&discover_resp);
        assert_expected_server_info(
            &discover_json["result"]["_meta"]["io.modelcontextprotocol/serverInfo"],
            "2026-07-28 server/discover",
        );
        assert_eq!(discover_json["result"]["ttlMs"], 300_000);
        assert_eq!(discover_json["result"]["cacheScope"], "public");
        let caps = &discover_json["result"]["capabilities"];
        assert!(caps.get("resources").is_some(), "missing resources: {caps}");
        assert_eq!(
            caps["extensions"]["io.modelcontextprotocol/skills"]["directoryRead"], true,
            "missing skills extension: {caps}"
        );

        // Stateless 2026-07-28 tools/list with SEP-2243 headers.
        let tools_list_req = r#"{"jsonrpc":"2.0","id":3,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}"#;
        let tools_list_resp = http_post_json(
            port,
            "/mcp",
            &[
                ("MCP-Protocol-Version", "2026-07-28"),
                ("Mcp-Method", "tools/list"),
            ],
            tools_list_req,
        );
        let (tl_head, _) = tools_list_resp.split_once("\r\n\r\n").unwrap();
        assert!(
            !tl_head.to_ascii_lowercase().contains("mcp-session-id:"),
            "stateless tools/list must not set Mcp-Session-Id:\n{tl_head}"
        );
        let tools_list_json = parse_http_jsonrpc(&tools_list_resp);
        assert_eq!(tools_list_json["result"]["ttlMs"], 300_000);
        assert_eq!(tools_list_json["result"]["cacheScope"], "public");
        assert_eq!(
            tools_list_json["result"]["tools"].as_array().unwrap().len(),
            7
        );

        // Stateless 2026-07-28 tools/call (youtube_quota_status) with Mcp-Method + Mcp-Name.
        let quota_call_req = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"youtube_quota_status","arguments":{},"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}"#;
        let quota_call_resp = http_post_json(
            port,
            "/mcp",
            &[
                ("MCP-Protocol-Version", "2026-07-28"),
                ("Mcp-Method", "tools/call"),
                ("Mcp-Name", "youtube_quota_status"),
            ],
            quota_call_req,
        );
        let (qc_head, _) = quota_call_resp.split_once("\r\n\r\n").unwrap();
        assert!(
            !qc_head.to_ascii_lowercase().contains("mcp-session-id:"),
            "stateless tools/call must not set Mcp-Session-Id:\n{qc_head}"
        );
        let quota_call_json = parse_http_jsonrpc(&quota_call_resp);
        assert!(quota_call_json["result"]["structuredContent"]["quota_day"].is_string());
        assert!(quota_call_json["result"]["content"][0]["text"].is_string());

        // Mismatched Mcp-Method / Mcp-Name header returns HTTP 400 and JSON-RPC -32020.
        let mismatch_resp = http_post_json(
            port,
            "/mcp",
            &[
                ("MCP-Protocol-Version", "2026-07-28"),
                ("Mcp-Method", "tools/call"),
                ("Mcp-Name", "wrong_tool"),
            ],
            quota_call_req,
        );
        let (mm_head, mm_body) = mismatch_resp.split_once("\r\n\r\n").unwrap();
        assert!(
            mm_head.starts_with("HTTP/1.1 400"),
            "expected HTTP 400 for Mcp-Name mismatch, got:\n{mismatch_resp}"
        );
        let mm_json: serde_json::Value = serde_json::from_str(mm_body.trim()).unwrap();
        assert_eq!(mm_json["error"]["code"], -32020);

        // Legacy 2025-11-25 initialize omits 2026-07-28 cache hints.
        let init_2025 = r#"{"jsonrpc":"2.0","id":5,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"http-smoke-legacy","version":"0"}}}"#;
        let init_2025_resp = http_post_json(port, "/mcp", &[], init_2025);
        let init_2025_json = parse_http_jsonrpc(&init_2025_resp);
        assert_eq!(init_2025_json["result"]["protocolVersion"], "2025-11-25");
        assert!(init_2025_json["result"].get("ttlMs").is_none());
        assert!(init_2025_json["result"].get("cacheScope").is_none());

        // Disallowed browser Origin must be rejected with 403.
        let evil_origin_resp = http_post_json(
            port,
            "/mcp",
            &[
                ("MCP-Protocol-Version", "2026-07-28"),
                ("Mcp-Method", "server/discover"),
                ("Origin", "https://evil.example"),
            ],
            discover,
        );
        assert!(
            evil_origin_resp.starts_with("HTTP/1.1 403"),
            "expected 403 for disallowed Origin, got:\n{evil_origin_resp}"
        );
    });

    let _ = child.kill();
    let _ = child.wait();
    if let Some(mut err) = stderr {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        if result.is_err() {
            eprintln!("server stderr:\n{s}");
        }
    }
    result.unwrap();
}
