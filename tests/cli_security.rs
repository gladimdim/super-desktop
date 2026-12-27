//! Security & non-leakage integration tests for CLI, Code Graph, and MCP entry points.
//! Every test runs in isolated temp XDG/HOME directories and never touches real user state.
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, Stdio};

fn run_cmd(exe: &str, args: &[&str], home: &Path, cfg: &Path, state: &Path, cache: &Path) -> (i32, String, String) {
    let out = Command::new(exe)
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", cfg)
        .env("XDG_STATE_HOME", state)
        .env("XDG_CACHE_HOME", cache)
        .env("XDG_RUNTIME_DIR", state)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn send_stdio(exe: &str, sub: &[&str], msgs: &[Value], home: &Path, cfg: &Path, state: &Path, cache: &Path) -> Vec<Value> {
    let mut child = Command::new(exe)
        .args(sub)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", cfg)
        .env("XDG_STATE_HOME", state)
        .env("XDG_CACHE_HOME", cache)
        .env("XDG_RUNTIME_DIR", state)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for m in msgs {
        writeln!(stdin, "{m}").unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{sub:?} failed: {:?}", out);
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn assert_no_secrets(haystack: &str, secrets: &[&str], context: &str) {
    for s in secrets {
        assert!(!haystack.contains(s), "SECRET LEAK ({s}) in {context}");
    }
}

#[test]
fn code_graph_redacts_tokens_skips_sensitive_files_and_refuses_symlinks() {
    let nonce = super_desktop::control::new_request(super_desktop::control::Command::Status {})
        .unwrap()
        .request_id;
    let temp = std::env::temp_dir().join(format!("sd-cg-sec-e2e-{nonce}"));
    let home = temp.join("home");
    let cfg = temp.join("config");
    let state = temp.join("state");
    let cache = temp.join("cache");
    let repo = temp.join("repo");
    let outside = temp.join("outside_secret.rs");
    for d in [
        &home,
        &cfg,
        &state,
        &cache,
        &repo.join("src"),
        &repo.join(".git"),
    ] {
        fs::DirBuilder::new().mode(0o700).recursive(true).create(d).unwrap();
    }

    let secrets = [
        "sk-ant-api03-SECRETTOKEN1234567890ABCDEF",
        "ghp_1234567890abcdef1234567890abcdef",
        "AIzaSyDummyKey1234567890abcdefghijk",
        "AKIAIOSFODNN7EXAMPLE",
        "123456789:AAHfakeTelegramBotToken1234567890abcdef",
        "SuperSecretPass99",
        "MIIEowIBAAKCAQEAnFakeKeyBody123456",
        "DOTENV_LEAK_SENTINEL",
        "HIDDEN_MD_SENTINEL",
        "KEYFILE_SENTINEL",
        "OUTSIDE_SYMLINK_SENTINEL",
    ];

    fs::write(
        &outside,
        "pub fn outside() -> &'static str { \"OUTSIDE_SYMLINK_SENTINEL\" }\n",
    )
    .unwrap();
    fs::write(
        repo.join("src/app.rs"),
        r#"
pub fn load_token(name: &str) -> String {
    let a = "sk-ant-api03-SECRETTOKEN1234567890ABCDEF";
    let b = "ghp_1234567890abcdef1234567890abcdef";
    let c = "AIzaSyDummyKey1234567890abcdefghijk";
    let d = "AKIAIOSFODNN7EXAMPLE";
    let e = "123456789:AAHfakeTelegramBotToken1234567890abcdef";
    let f = "https://admin:SuperSecretPass99@db.internal/app";
    /*
    -----BEGIN RSA PRIVATE KEY-----
    MIIEowIBAAKCAQEAnFakeKeyBody123456
    -----END RSA PRIVATE KEY-----
    */
    format!("{name}:{a}:{b}:{c}:{d}:{e}:{f}")
}
"#,
    )
    .unwrap();
    fs::write(repo.join(".env"), "API_KEY=DOTENV_LEAK_SENTINEL\n").unwrap();
    fs::write(repo.join(".secrets.md"), "HIDDEN_MD_SENTINEL\n").unwrap();
    fs::write(repo.join("id_rsa"), "KEYFILE_SENTINEL\n").unwrap();
    fs::write(repo.join("server.pem"), "KEYFILE_SENTINEL\n").unwrap();
    std::os::unix::fs::symlink(&outside, repo.join("src/linked_secret.rs")).unwrap();

    let repo_s = repo.to_str().unwrap();
    for exe in [
        env!("CARGO_BIN_EXE_super-desktop-client"),
        env!("CARGO_BIN_EXE_super-desktop"),
    ] {
        let (code, stdout, stderr) = run_cmd(exe, &["code-graph", "enable", "--json"], &home, &cfg, &state, &cache);
        assert_eq!(code, 0, "{stdout} {stderr}");
        let (code, stdout, stderr) = run_cmd(
            exe,
            &["code-graph", "status", "--workspace", repo_s, "--rebuild", "--json"],
            &home,
            &cfg,
            &state,
            &cache,
        );
        assert_eq!(code, 0, "{stdout} {stderr}");
        assert_no_secrets(&stdout, &secrets, "status stdout");
        let status_json: Value = serde_json::from_str(&stdout).unwrap();
        let db_path = status_json["dbPath"].as_str().unwrap();
        assert_eq!(
            fs::metadata(Path::new(db_path).parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700,
            "cache DB dir must be 0700"
        );
        assert_eq!(
            fs::metadata(db_path).unwrap().permissions().mode() & 0o777,
            0o600,
            "cache DB file must be 0600"
        );

        let (code, exp_out, exp_err) = run_cmd(
            exe,
            &["code-graph", "explore", "load_token", "--workspace", repo_s, "--session", "sec-1", "--json"],
            &home,
            &cfg,
            &state,
            &cache,
        );
        assert_eq!(code, 0, "{exp_out} {exp_err}");
        assert!(exp_out.contains("load_token"));
        assert_no_secrets(&exp_out, &secrets, "explore stdout");
        assert_no_secrets(&exp_err, &secrets, "explore stderr");

        let (code, slc_out, slc_err) = run_cmd(
            exe,
            &["code-graph", "slice", "src/app.rs:L1-L20", "--workspace", repo_s, "--json"],
            &home,
            &cfg,
            &state,
            &cache,
        );
        assert_eq!(code, 0, "{slc_out} {slc_err}");
        assert!(slc_out.contains("load_token"));
        assert_no_secrets(&slc_out, &secrets, "slice stdout");

        // Verify raw SQLite DB contains zero secrets.
        let db_bytes = fs::read(db_path).unwrap();
        let db_lossy = String::from_utf8_lossy(&db_bytes);
        assert_no_secrets(&db_lossy, &secrets, "raw SQLite cache DB");

        // Verify telemetry DB dir and file permissions.
        let tel_db = state.join("super-desktop/code-graph-telemetry.sqlite");
        assert_eq!(
            fs::metadata(tel_db.parent().unwrap()).unwrap().permissions().mode() & 0o777,
            0o700,
            "telemetry DB dir must be 0700"
        );
        assert_eq!(
            fs::metadata(&tel_db).unwrap().permissions().mode() & 0o777,
            0o600,
            "telemetry DB file must be 0600"
        );

        // Standalone code-graph serve MCP check.
        let _ = run_cmd(
            exe,
            &["code-graph", "session-opt-in", "sec-1", "on", "--workspace", repo_s, "--json"],
            &home,
            &cfg,
            &state,
            &cache,
        );
        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"sec","version":"1"}}});
        let initialized = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        let cg_replies = send_stdio(
            exe,
            &["code-graph", "serve", "--session", "sec-1", "--workspace", repo_s],
            &[
                init.clone(),
                initialized.clone(),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"load_token"}}}),
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"code_slice","arguments":{"targets":["src/app.rs:L1-L20"]}}}),
            ],
            &home,
            &cfg,
            &state,
            &cache,
        );
        assert_no_secrets(&serde_json::to_string(&cg_replies).unwrap(), &secrets, "code-graph serve MCP");

        // Main mcp serve check.
        super_desktop::mcp_settings::save_at(
            &cfg.join("super-desktop/mcp.json"),
            super_desktop::mcp_settings::Config {
                enabled: true,
                code_graph: true,
                administration: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mcp_replies = send_stdio(
            exe,
            &["mcp", "serve"],
            &[
                init,
                initialized,
                json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"load_token","workspace":repo_s}}}),
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"code_slice","arguments":{"targets":["src/app.rs:L1-L20"],"workspace":repo_s}}}),
                json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"code_graph_command","arguments":{"command":"code-graph serve","requestId":"deny-serve"}}}),
            ],
            &home,
            &cfg,
            &state,
            &cache,
        );
        assert_no_secrets(&serde_json::to_string(&mcp_replies).unwrap(), &secrets, "main mcp serve");
        // code-graph serve MUST be rejected by code_graph_command.
        assert!(mcp_replies[3].get("error").is_some(), "expected JSON-RPC error for code-graph serve: {:?}", mcp_replies[3]);
    }

    // Post-index symlink swap test: replacing indexed file with a symlink must never leak target.
    fs::remove_file(repo.join("src/app.rs")).unwrap();
    std::os::unix::fs::symlink(&outside, repo.join("src/app.rs")).unwrap();
    let (_, swap_out, _) = run_cmd(
        env!("CARGO_BIN_EXE_super-desktop-client"),
        &["code-graph", "slice", "src/app.rs:L1-L5", "--workspace", repo_s, "--json"],
        &home,
        &cfg,
        &state,
        &cache,
    );
    assert_no_secrets(&swap_out, &["OUTSIDE_SYMLINK_SENTINEL"], "post-index symlink swap");

    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn code_graph_config_wire_and_settings_fail_closed_and_never_leak() {
    let nonce = super_desktop::control::new_request(super_desktop::control::Command::Status {})
        .unwrap()
        .request_id;
    let temp = std::env::temp_dir().join(format!("sd-cg-cfgsec-{nonce}"));
    let home = temp.join("home");
    let cfg = temp.join("config");
    let state = temp.join("state");
    let cache = temp.join("cache");
    for d in [
        home.join(".gemini/config"),
        cfg.join("super-desktop"),
        state.clone(),
        cache.clone(),
    ] {
        fs::DirBuilder::new().mode(0o700).recursive(true).create(&d).unwrap();
    }

    // Put fake API token in harness MCP config; `code-graph config` must never print it.
    let secret = "CLAUDE_CONFIG_SECRET_9999";
    fs::write(
        home.join(".gemini/config/mcp_config.json"),
        format!(r#"{{"mcpServers":{{"other":{{"env":{{"API_KEY":"{secret}"}}}}}}}}"#),
    )
    .unwrap();

    // Symlink ~/.claude.json to a victim file; `code-graph wire` must refuse to overwrite it.
    let victim = temp.join("victim.json");
    fs::write(&victim, "VICTIM_UNTOUCHED").unwrap();
    std::os::unix::fs::symlink(&victim, home.join(".claude.json")).unwrap();

    let exe = env!("CARGO_BIN_EXE_super-desktop-client");
    let (code, cfg_out, _) = run_cmd(exe, &["code-graph", "config", "--json"], &home, &cfg, &state, &cache);
    assert_eq!(code, 0);
    assert!(!cfg_out.contains(secret), "config leaked harness secret");

    let (code, wire_out, _) = run_cmd(exe, &["code-graph", "wire", "--json"], &home, &cfg, &state, &cache);
    assert_eq!(code, 0);
    assert_eq!(fs::read_to_string(&victim).unwrap(), "VICTIM_UNTOUCHED");
    let wire_json: Value = serde_json::from_str(&wire_out).unwrap();
    let claude_res = wire_json["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "claude")
        .unwrap();
    assert_eq!(claude_res["ok"], false);

    // Loose permissions, corrupt JSON, symlink, and 0777 dir must all fail closed.
    let cg_file = cfg.join("super-desktop/code-graph.json");
    fs::write(&cg_file, r#"{"enabled":true}"#).unwrap();
    fs::set_permissions(&cg_file, fs::Permissions::from_mode(0o644)).unwrap();
    for sub in [&["code-graph", "config"][..], &["code-graph", "enable"][..], &["code-graph", "disable"][..]] {
        let (code, _, _) = run_cmd(exe, sub, &home, &cfg, &state, &cache);
        assert_ne!(code, 0, "{sub:?} should fail closed on 0644 settings");
    }

    fs::set_permissions(&cg_file, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&cg_file, "NOT JSON").unwrap();
    assert_ne!(run_cmd(exe, &["code-graph", "config"], &home, &cfg, &state, &cache).0, 0);

    fs::write(&cg_file, r#"{"enabled":true}"#).unwrap();
    fs::set_permissions(cg_file.parent().unwrap(), fs::Permissions::from_mode(0o777)).unwrap();
    assert_ne!(run_cmd(exe, &["code-graph", "config"], &home, &cfg, &state, &cache).0, 0);
    fs::set_permissions(cg_file.parent().unwrap(), fs::Permissions::from_mode(0o700)).unwrap();

    fs::remove_file(&cg_file).unwrap();
    std::os::unix::fs::symlink(&victim, &cg_file).unwrap();
    assert_ne!(run_cmd(exe, &["code-graph", "config"], &home, &cfg, &state, &cache).0, 0);
    assert_ne!(run_cmd(exe, &["code-graph", "enable"], &home, &cfg, &state, &cache).0, 0);
    assert_eq!(fs::read_to_string(&victim).unwrap(), "VICTIM_UNTOUCHED");

    let _ = fs::remove_dir_all(&temp);
}

#[test]
fn journal_strips_tokens_and_sockets_from_persisted_receipts() {
    let nonce = super_desktop::control::new_request(super_desktop::control::Command::Status {})
        .unwrap()
        .request_id;
    let temp = std::env::temp_dir().join(format!("sd-journal-sec-{nonce}"));
    fs::DirBuilder::new().mode(0o700).recursive(true).create(&temp).unwrap();
    let req = super_desktop::control::Request {
        control_version: 1,
        request_id: "journal-tok-1".into(),
        command: super_desktop::control::Command::Status {},
    };
    let secret_tok = "TOP_SECRET_ATTACH_TOKEN_XYZ";
    let reply = super_desktop::control_journal::execute(&temp, &req, |_| {
        super_desktop::control::Reply::success(
            "journal-tok-1",
            json!({"token": secret_tok, "socket": "/tmp/secret.sock", "ok": true}),
        )
    });
    assert!(reply.ok);
    let raw_receipt = fs::read_to_string(temp.join("journal-tok-1.json")).unwrap();
    assert!(!raw_receipt.contains(secret_tok), "token leaked into journal receipt");
    assert!(!raw_receipt.contains("/tmp/secret.sock"), "socket leaked into journal receipt");
    let listed = super_desktop::control_journal::list(&temp, "list-1", None, 10, None);
    assert!(listed.ok);
    assert!(!serde_json::to_string(&listed).unwrap().contains(secret_tok));
    let _ = fs::remove_dir_all(&temp);
}
