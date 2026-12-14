//! Starts the real binary with a dummy key and talks MCP over stdio.
//! No network: initialize and tools/list never call YouTube.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

fn bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yt-rust-mcp"));
    cmd.env("YOUTUBE_API_KEY", "dummy-key")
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
        );
    // Pin off so a developer .env cannot enable via dotenvy (it won't override).
    cmd.env("ENABLE_MCP_TRANSCRIPT", "0")
        .env(
            "XDG_CONFIG_HOME",
            std::env::temp_dir().join("yt-smoke-no-xdg"),
        )
        .env_remove("YT_RUST_MCP_USER_CONFIG");
    cmd
}

fn roundtrip_tools_list(enable_transcript: bool) -> (String, Vec<String>) {
    let cache = std::env::temp_dir().join(format!(
        "yt-smoke-{}-{}",
        std::process::id(),
        enable_transcript as u8
    ));
    let mut child = bin();
    if enable_transcript {
        child.env("ENABLE_MCP_TRANSCRIPT", "1"); // overrides the default 0 from bin()
    }
    let mut child = child
        .env("YT_RUST_MCP_CACHE_DIR", &cache)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();

    let (tx, rx) = mpsc::channel::<serde_json::Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str(&line) {
                let _ = tx.send(v);
            }
        }
    });

    for msg in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
    ] {
        writeln!(stdin, "{msg}").unwrap();
    }
    stdin.flush().unwrap();

    let mut init = None;
    let mut tools = None;
    while init.is_none() || tools.is_none() {
        let v = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("no reply from server");
        match v["id"].as_i64() {
            Some(1) => init = Some(v),
            Some(2) => tools = Some(v),
            _ => {}
        }
    }
    let init = init.unwrap();
    let server_info = &init["result"]["serverInfo"];
    assert_eq!(server_info["name"], "yt-rust-mcp", "{init}");
    assert_eq!(server_info["version"], env!("CARGO_PKG_VERSION"), "{init}");
    assert_eq!(server_info["title"], "YouTube Read-Only MCP", "{init}");
    assert_eq!(
        server_info["description"],
        env!("CARGO_PKG_DESCRIPTION"),
        "{init}"
    );
    assert_eq!(
        server_info["websiteUrl"], "https://github.com/AdrianBinDC/yt-rust-mcp",
        "{init}"
    );
    let instructions = init["result"]["instructions"].as_str().unwrap().to_string();
    let tools = tools.unwrap();
    assert!(tools["result"].get("ttlMs").is_none(), "{tools}");
    assert!(tools["result"].get("cacheScope").is_none(), "{tools}");
    let tool_list = tools["result"]["tools"].as_array().unwrap();
    for tool in tool_list {
        let name = tool["name"].as_str().unwrap();
        let title = tool["title"]
            .as_str()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| panic!("tool {name} missing title: {tool}"));
        let ann = &tool["annotations"];
        assert_eq!(ann["title"], title, "{tool}");
        assert_eq!(ann["readOnlyHint"], true, "{tool}");
        assert_eq!(ann["destructiveHint"], false, "{tool}");
        assert_eq!(ann["idempotentHint"], true, "{tool}");
        assert_eq!(
            ann["openWorldHint"],
            !matches!(name, "youtube_quota_status" | "youtube_diagnostics"),
            "{tool}"
        );
    }
    let names: Vec<String> = tool_list
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    let schema = tools["result"]["tools"].to_string();
    assert!(!schema.contains("forMine"));

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "server exited with {status}");
    let _ = std::fs::remove_dir_all(&cache);
    (instructions, names)
}

#[test]
fn starts_and_answers_initialize_and_tools_list() {
    let (instructions, names) = roundtrip_tools_list(false);
    assert!(instructions.contains("Read-only"));
    assert!(
        instructions.contains("youtube_channel_recent"),
        "{instructions}"
    );
    assert!(
        instructions.contains("youtube_quota_status"),
        "{instructions}"
    );
    assert!(
        !instructions.contains("youtube_transcript"),
        "{instructions}"
    );
    assert_eq!(names.len(), 8, "{names:?}");
    assert!(
        names.iter().any(|n| n == "youtube_channel_recent"),
        "{names:?}"
    );
    assert!(
        names.iter().any(|n| n == "youtube_quota_status"),
        "{names:?}"
    );
    assert!(
        names.iter().any(|n| n == "youtube_diagnostics"),
        "{names:?}"
    );
    assert!(
        !names.iter().any(|n| n == "youtube_transcript"),
        "{names:?}"
    );
}

#[test]
fn enable_flag_registers_transcript_and_mentions_it() {
    let (instructions, names) = roundtrip_tools_list(true);
    assert!(
        instructions.contains("youtube_channel_recent"),
        "{instructions}"
    );
    assert!(
        instructions.contains("youtube_quota_status"),
        "{instructions}"
    );
    assert!(
        instructions.contains("youtube_transcript"),
        "{instructions}"
    );
    assert!(instructions.contains("experimental"), "{instructions}");
    assert_eq!(names.len(), 9, "{names:?}");
    assert!(
        names.iter().any(|n| n == "youtube_channel_recent"),
        "{names:?}"
    );
    assert!(
        names.iter().any(|n| n == "youtube_quota_status"),
        "{names:?}"
    );
    assert!(
        names.iter().any(|n| n == "youtube_diagnostics"),
        "{names:?}"
    );
    assert!(names.iter().any(|n| n == "youtube_transcript"), "{names:?}");
}

#[test]
fn quota_status_tool_call_returns_budgets_without_network_or_debit() {
    let cache = std::env::temp_dir().join(format!("yt-smoke-quota-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let mut child = bin()
        .env("YOUTUBE_SEARCH_BUDGET", "42")
        .env("YOUTUBE_NON_SEARCH_BUDGET", "500")
        .env("YOUTUBE_TRANSCRIPT_BUDGET", "25")
        .env("YT_RUST_MCP_CACHE_DIR", &cache)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();

    let (tx, rx) = mpsc::channel::<serde_json::Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str(&line) {
                let _ = tx.send(v);
            }
        }
    });

    for msg in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"youtube_quota_status","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"youtube_quota_status"}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"youtube_quota_status","arguments":{"mine":true}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"youtube_quota_status","arguments":{"bogus":true}}}"#,
    ] {
        writeln!(stdin, "{msg}").unwrap();
    }
    stdin.flush().unwrap();

    let mut replies = std::collections::HashMap::new();
    while replies.len() < 6 {
        let v = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("no reply from server");
        if let Some(id) = v["id"].as_i64() {
            replies.insert(id, v);
        }
    }

    let quota_tool = replies[&2]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "youtube_quota_status")
        .expect("youtube_quota_status missing from tools/list");
    let desc = quota_tool["description"].as_str().unwrap();
    assert!(desc.contains("When to use"), "description: {desc}");
    assert!(desc.contains("When not to use"), "description: {desc}");
    assert!(desc.contains("Quota: 0"), "description: {desc}");

    for tool in replies[&2]["result"]["tools"].as_array().unwrap() {
        assert!(
            tool.get("outputSchema").is_some(),
            "tool {} missing outputSchema: {tool}",
            tool["name"]
        );
    }

    let first_result = &replies[&3]["result"];
    assert_ne!(first_result["isError"], true, "{first_result}");
    let first_text = first_result["content"][0]["text"].as_str().unwrap();
    let first_body: serde_json::Value = serde_json::from_str(first_text).unwrap();
    assert_eq!(
        first_result["structuredContent"], first_body,
        "structuredContent must match content[0].text JSON"
    );
    let day = first_body["quota_day"].as_str().unwrap();
    assert_eq!(day.len(), 10, "expected YYYY-MM-DD quota_day, got {day}");
    assert_eq!(first_body["counters"]["search"]["spent"], 0);
    assert_eq!(first_body["counters"]["search"]["budget"], 42);
    assert_eq!(first_body["counters"]["search"]["remaining"], 42);
    assert_eq!(first_body["counters"]["non_search"]["spent"], 0);
    assert_eq!(first_body["counters"]["non_search"]["budget"], 500);
    assert_eq!(first_body["counters"]["non_search"]["remaining"], 500);
    assert_eq!(first_body["counters"]["transcript"]["enabled"], false);
    assert_eq!(first_body["counters"]["transcript"]["spent"], 0);
    assert_eq!(first_body["counters"]["transcript"]["budget"], 25);
    assert_eq!(first_body["counters"]["transcript"]["remaining"], 25);
    assert_eq!(first_body["cache"]["entries"], 0);
    assert_eq!(first_body["cache"]["max_entries"], 10_000);

    // Second call (omitted arguments) succeeds identically with zero debit.
    let second_result = &replies[&4]["result"];
    assert_ne!(second_result["isError"], true, "{second_result}");
    let second_body: serde_json::Value =
        serde_json::from_str(second_result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(second_body, first_body);

    // Auth-only argument is refused as a tool error.
    let bad_result = &replies[&5]["result"];
    assert_eq!(bad_result["isError"], true, "{bad_result}");
    let bad_text = bad_result["content"][0]["text"].as_str().unwrap();
    assert!(
        bad_text.contains("refused auth-only parameter: mine"),
        "{bad_text}"
    );

    // Unknown argument is refused as a tool error.
    let unknown_result = &replies[&6]["result"];
    assert_eq!(unknown_result["isError"], true, "{unknown_result}");
    let unknown_text = unknown_result["content"][0]["text"].as_str().unwrap();
    assert!(
        unknown_text.contains("unknown parameter: bogus"),
        "{unknown_text}"
    );

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "server exited with {status}");
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn missing_prompts_file_fails_loudly() {
    let out = bin()
        .env("YT_RUST_MCP_PROMPTS", "/nonexistent-prompts-dir")
        .env(
            "YT_RUST_MCP_CACHE_DIR",
            std::env::temp_dir().join(format!("yt-smoke-np-{}", std::process::id())),
        )
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("server.yaml"), "stderr: {err}");
}

#[test]
fn missing_tool_prompt_file_fails_loudly() {
    let tmp = std::env::temp_dir().join(format!("yt-smoke-missing-tool-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("tools")).unwrap();
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/prompts/server.yaml"),
        tmp.join("server.yaml"),
    )
    .unwrap();
    let out = bin()
        .env("YT_RUST_MCP_PROMPTS", &tmp)
        .env(
            "YT_RUST_MCP_CACHE_DIR",
            std::env::temp_dir().join(format!("yt-smoke-mt-cache-{}", std::process::id())),
        )
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains(".md"), "stderr: {err}");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn missing_api_key_points_at_setup() {
    let out = bin()
        .env_remove("YOUTUBE_API_KEY")
        .env(
            "YT_RUST_MCP_CACHE_DIR",
            std::env::temp_dir().join(format!("yt-smoke-nokey-{}", std::process::id())),
        )
        // Avoid picking up a developer .env from the repo while running smoke tests.
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("YOUTUBE_API_KEY is not set"), "stderr: {err}");
    assert!(err.contains("docs/SETUP.md"), "stderr: {err}");
}

#[test]
fn skills_and_local_resources_work_with_zero_quota_debit() {
    let cache = std::env::temp_dir().join(format!("yt-smoke-skills-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let mut child = bin()
        .env("YT_RUST_MCP_CACHE_DIR", &cache)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();

    let (tx, rx) = mpsc::channel::<serde_json::Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str(&line) {
                let _ = tx.send(v);
            }
        }
    });

    let meta_2026 = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;
    let msgs = [
        format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{{{meta_2026}}}}}"#
        ),
        format!(r#"{{"jsonrpc":"2.0","id":2,"method":"skills/list","params":{{{meta_2026}}}}}"#),
        format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"skills/get","params":{{"uri":"skill://youtube-quota-hygiene/SKILL.md",{meta_2026}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":4,"method":"resources/directory/read","params":{{"uri":"skill://youtube-quota-hygiene/references",{meta_2026}}}}}"#
        ),
        format!(r#"{{"jsonrpc":"2.0","id":5,"method":"resources/list","params":{{{meta_2026}}}}}"#),
        format!(
            r#"{{"jsonrpc":"2.0","id":6,"method":"resources/read","params":{{"uri":"youtube://quota/status",{meta_2026}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":7,"method":"resources/read","params":{{"uri":"youtube://server/config",{meta_2026}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":8,"method":"resources/read","params":{{"uri":"youtube://unknown/item",{meta_2026}}}}}"#
        ),
    ];
    for msg in msgs {
        writeln!(stdin, "{msg}").unwrap();
    }
    stdin.flush().unwrap();

    let mut replies = std::collections::HashMap::new();
    while replies.len() < 8 {
        let v = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("no reply from server");
        if let Some(id) = v["id"].as_i64() {
            replies.insert(id, v);
        }
    }

    let skills = replies[&2]["result"]["skills"].as_array().unwrap();
    assert_eq!(skills.len(), 3, "{skills:?}");
    let skill_get = &replies[&3]["result"]["skill"];
    assert_eq!(skill_get["frontmatter"]["name"], "youtube-quota-hygiene");
    assert!(skill_get["resources"].as_array().unwrap().len() >= 2);

    let dir_items = replies[&4]["result"]["resources"].as_array().unwrap();
    assert_eq!(dir_items.len(), 1);
    assert_eq!(
        dir_items[0]["uri"],
        "skill://youtube-quota-hygiene/references/quota-reference.md"
    );

    let res_uris: Vec<&str> = replies[&5]["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["uri"].as_str())
        .collect();
    assert!(res_uris.contains(&"youtube://quota/status"));
    assert!(res_uris.contains(&"youtube://server/config"));
    assert!(res_uris.contains(&"youtube://diagnostics"));

    let quota_res = &replies[&6]["result"];
    assert_eq!(quota_res["ttlMs"], 0);
    assert_eq!(quota_res["cacheScope"], "private");
    let quota_json: serde_json::Value =
        serde_json::from_str(quota_res["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(quota_json["counters"]["search"]["spent"], 0);

    let discover_res = &replies[&1]["result"];
    assert_eq!(discover_res["ttlMs"], 300_000);
    assert_eq!(discover_res["cacheScope"], "public");

    let cfg_res = &replies[&7]["result"];
    assert_eq!(cfg_res["ttlMs"], 300_000);
    assert_eq!(cfg_res["cacheScope"], "public");
    let cfg_text = cfg_res["contents"][0]["text"].as_str().unwrap();
    assert!(!cfg_text.contains("YOUTUBE_API_KEY"));
    assert!(!cfg_text.contains("dummy-key"));

    let err_code = replies[&8]["error"]["code"].as_i64().unwrap();
    assert_eq!(err_code, -32602, "{}", replies[&8]);

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "server exited with {status}");
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn prompts_and_completions_work_with_zero_network() {
    let cache = std::env::temp_dir().join(format!("yt-smoke-prompts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let mut child = bin()
        .env("YT_RUST_MCP_CACHE_DIR", &cache)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();

    let (tx, rx) = mpsc::channel::<serde_json::Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str(&line) {
                let _ = tx.send(v);
            }
        }
    });

    let meta_2026 = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;
    let msgs = [
        format!(r#"{{"jsonrpc":"2.0","id":1,"method":"prompts/list","params":{{{meta_2026}}}}}"#),
        format!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"prompts/get","params":{{"name":"channel-digest","arguments":{{"channel":"@aiDotEngineer"}},{meta_2026}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"prompts/get","params":{{"name":"quota-check",{meta_2026}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":4,"method":"prompts/get","params":{{"name":"missing-prompt",{meta_2026}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":5,"method":"completion/complete","params":{{"ref":{{"type":"ref/prompt","name":"video-brief"}},"argument":{{"name":"lang","value":"e"}},{meta_2026}}}}}"#
        ),
    ];
    for msg in msgs {
        writeln!(stdin, "{msg}").unwrap();
    }
    stdin.flush().unwrap();

    let mut replies = std::collections::HashMap::new();
    while replies.len() < 5 {
        let v = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("no reply from server");
        if let Some(id) = v["id"].as_i64() {
            replies.insert(id, v);
        }
    }

    let prompts = replies[&1]["result"]["prompts"].as_array().unwrap();
    assert_eq!(prompts.len(), 4, "{prompts:?}");
    assert_eq!(replies[&1]["result"]["ttlMs"], 300_000);
    assert_eq!(replies[&1]["result"]["cacheScope"], "public");

    let digest_msgs = replies[&2]["result"]["messages"].as_array().unwrap();
    assert_eq!(digest_msgs.len(), 1);
    assert!(digest_msgs[0]["content"]["text"]
        .as_str()
        .unwrap()
        .contains("for_handle: \"@aiDotEngineer\""));

    let qc_msgs = replies[&3]["result"]["messages"].as_array().unwrap();
    assert_eq!(qc_msgs.len(), 2);
    assert_eq!(qc_msgs[0]["content"]["type"], "resource");
    assert_eq!(
        qc_msgs[0]["content"]["resource"]["uri"],
        "youtube://quota/status"
    );

    assert!(replies[&4].get("error").is_some(), "{}", replies[&4]);

    let comp = &replies[&5]["result"]["completion"];
    assert_eq!(comp["values"], serde_json::json!(["en", "es"]));
    assert_eq!(comp["total"], 2);
    assert_eq!(comp["hasMore"], false);

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "server exited with {status}");
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn user_config_override_in_cache_dir_updates_transcript_budget() {
    let cache = std::env::temp_dir().join(format!("yt-smoke-ucfg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("config.toml"), "transcript_budget = 777\n").unwrap();

    let mut child = bin()
        .env("YT_RUST_MCP_CACHE_DIR", &cache)
        .env_remove("YOUTUBE_TRANSCRIPT_BUDGET")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();

    let (tx, rx) = mpsc::channel::<serde_json::Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str(&line) {
                let _ = tx.send(v);
            }
        }
    });

    for msg in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2026-07-28","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"youtube_quota_status","arguments":{}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"resources/read","params":{"uri":"youtube://server/config"}}"#,
    ] {
        writeln!(stdin, "{msg}").unwrap();
    }
    stdin.flush().unwrap();

    let mut replies = std::collections::HashMap::new();
    while replies.len() < 3 {
        let v = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("no reply from server");
        if let Some(id) = v["id"].as_i64() {
            replies.insert(id, v);
        }
    }

    let quota_body: serde_json::Value = serde_json::from_str(
        replies[&2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(quota_body["counters"]["transcript"]["budget"], 777);
    assert_eq!(quota_body["counters"]["search"]["budget"], 100);

    let cfg_body: serde_json::Value = serde_json::from_str(
        replies[&3]["result"]["contents"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(cfg_body["transcript_budget"], 777);
    assert_eq!(cfg_body["user_config_loaded"], true);

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "server exited with {status}");
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn diagnostics_tool_and_resource_work_zero_network_and_record_errors() {
    let cache = std::env::temp_dir().join(format!("yt-smoke-diag-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let mut child = bin()
        .env("YT_RUST_MCP_CACHE_DIR", &cache)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();

    let (tx, rx) = mpsc::channel::<serde_json::Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str(&line) {
                let _ = tx.send(v);
            }
        }
    });

    let meta_2026 = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;
    for msg in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2026-07-28","capabilities":{},"clientInfo":{"name":"smoke","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"youtube_search","arguments":{"q":"rust","forMine":true}}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"youtube_search","arguments":{"q":"rust","forMine":true}}}"#,
    ] {
        writeln!(stdin, "{msg}").unwrap();
    }
    stdin.flush().unwrap();

    let mut replies = std::collections::HashMap::new();
    while replies.len() < 3 {
        let v = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("no reply from server");
        if let Some(id) = v["id"].as_i64() {
            replies.insert(id, v);
        }
    }

    for msg in [
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"youtube_diagnostics","arguments":{}}}"#.to_string(),
        format!(
            r#"{{"jsonrpc":"2.0","id":5,"method":"resources/read","params":{{"uri":"youtube://diagnostics",{meta_2026}}}}}"#
        ),
    ] {
        writeln!(stdin, "{msg}").unwrap();
    }
    stdin.flush().unwrap();

    while replies.len() < 5 {
        let v = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("no reply from server");
        if let Some(id) = v["id"].as_i64() {
            replies.insert(id, v);
        }
    }

    assert_eq!(replies[&2]["result"]["isError"], true);
    assert_eq!(replies[&3]["result"]["isError"], true);

    let diag_tool: serde_json::Value = serde_json::from_str(
        replies[&4]["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(diag_tool["quota"]["counters"]["search"]["spent"], 0);
    assert_eq!(diag_tool["errors"][0]["tool"], "youtube_search");
    assert_eq!(diag_tool["errors"][0]["error_kind"], "auth_only_param");
    assert_eq!(diag_tool["errors"][0]["count"], 2);
    assert!(!diag_tool["recommendations"].as_array().unwrap().is_empty());

    let diag_res = &replies[&5]["result"];
    assert_eq!(diag_res["ttlMs"], 0);
    assert_eq!(diag_res["cacheScope"], "private");
    let diag_res_body: serde_json::Value =
        serde_json::from_str(diag_res["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(diag_res_body["errors"][0]["count"], 2);

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "server exited with {status}");
    let _ = std::fs::remove_dir_all(&cache);
}
