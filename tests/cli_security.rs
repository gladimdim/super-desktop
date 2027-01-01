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

fn canon_temp_dir() -> std::path::PathBuf {
    fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir())
}

#[test]
fn code_graph_redacts_tokens_skips_sensitive_files_and_refuses_symlinks() {
    let nonce = super_desktop::control::new_request(super_desktop::control::Command::Status {})
        .unwrap()
        .request_id;
    let temp = canon_temp_dir().join(format!("sd-cg-sec-e2e-{nonce}"));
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
    let exes: &[&str] = &[
        env!("CARGO_BIN_EXE_super-desktop-client"),
        #[cfg(feature = "desktop")]
        env!("CARGO_BIN_EXE_super-desktop"),
    ];
    for &exe in exes {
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
        let expected_db = repo.join(".codegraphtool/index.sqlite");
        assert_eq!(
            fs::canonicalize(db_path).unwrap(),
            fs::canonicalize(&expected_db).unwrap(),
            "code graph DB must live inside <repo>/.codegraphtool/index.sqlite"
        );
        assert_eq!(
            fs::read_to_string(repo.join(".codegraphtool/.gitignore")).unwrap(),
            "*\n",
            ".codegraphtool/.gitignore must ignore all contents"
        );
        assert!(
            fs::read_to_string(repo.join(".gitignore"))
                .unwrap()
                .contains(".codegraphtool/"),
            "repo .gitignore must include .codegraphtool/"
        );
        assert_eq!(
            fs::metadata(Path::new(db_path).parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700,
            "per-repo .codegraphtool dir must be 0700"
        );
        assert_eq!(
            fs::metadata(db_path).unwrap().permissions().mode() & 0o777,
            0o600,
            "per-repo index DB file must be 0600"
        );

        // Verify a sibling repo gets its own isolated DB and never leaks into `repo`.
        let sibling = temp.join("sibling_repo");
        fs::DirBuilder::new().mode(0o700).recursive(true).create(sibling.join(".git")).unwrap();
        fs::DirBuilder::new().mode(0o700).recursive(true).create(sibling.join("src")).unwrap();
        fs::write(sibling.join("src/other.rs"), "pub fn sibling_only_secret_symbol() -> i32 { 7 }\n").unwrap();
        let (scode, s_out, s_err) = run_cmd(
            exe,
            &["code-graph", "status", "--workspace", sibling.to_str().unwrap(), "--rebuild", "--json"],
            &home,
            &cfg,
            &state,
            &cache,
        );
        assert_eq!(scode, 0, "{s_out} {s_err}");
        let s_json: Value = serde_json::from_str(&s_out).unwrap();
        let s_db = s_json["dbPath"].as_str().unwrap();
        assert_eq!(
            fs::canonicalize(s_db).unwrap(),
            fs::canonicalize(sibling.join(".codegraphtool/index.sqlite")).unwrap()
        );
        assert_ne!(fs::canonicalize(s_db).unwrap(), fs::canonicalize(db_path).unwrap());
        let (xcode, x_out, x_err) = run_cmd(
            exe,
            &["code-graph", "explore", "sibling_only_secret_symbol", "--workspace", repo_s, "--json"],
            &home,
            &cfg,
            &state,
            &cache,
        );
        assert_eq!(xcode, 0, "{x_out} {x_err}");
        assert!(
            !x_out.contains("other.rs"),
            "sibling repo symbol leaked into repo query: {x_out}"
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
    let temp = canon_temp_dir().join(format!("sd-cg-cfgsec-{nonce}"));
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
    let temp = canon_temp_dir().join(format!("sd-journal-sec-{nonce}"));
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

#[test]
fn code_graph_repos_have_isolated_mcp_context_db_cache_instructions_and_opt_in() {
    use std::io::Write;
    use std::process::Stdio;

    let nonce = super_desktop::control::new_request(super_desktop::control::Command::Status {})
        .unwrap()
        .request_id;
    let temp = std::env::temp_dir().join(format!("sd-cg-full-iso-{nonce}"));
    let home = temp.join("home");
    let cfg = temp.join("config");
    let state = temp.join("state");
    let cache = temp.join("cache");
    let repos = temp.join("repos");

    // Generic sibling repo names (no repo-name special-casing anywhere).
    let repo_a = repos.join("game_client");
    let repo_b = repos.join("game_server");
    let repo_sd = repos.join("app_desktop");
    let repo_om = repos.join("app_mobile");
    let repo_untouched = repos.join("untouched_repo");
    let repo_sym = repos.join("symlink_repo");
    let outside_dir = temp.join("outside_victim");

    for d in [&home, &cfg, &state, &cache, &outside_dir] {
        fs::DirBuilder::new().mode(0o700).recursive(true).create(d).unwrap();
    }

    let init_git = |dir: &Path| {
        let _ = Command::new("git").args(["init", "-q"]).current_dir(dir).status();
        let _ = Command::new("git")
            .args(["config", "user.email", "test@example.com"])
            .current_dir(dir)
            .status();
        let _ = Command::new("git")
            .args(["config", "user.name", "Test"])
            .current_dir(dir)
            .status();
        let _ = Command::new("git").args(["add", "."]).current_dir(dir).status();
        let _ = Command::new("git")
            .args(["commit", "-q", "-m", "init"])
            .current_dir(dir)
            .status();
    };

    // Repo A: Godot + crates/ (should never see repo B)
    fs::create_dir_all(repo_a.join("godot3d")).unwrap();
    fs::create_dir_all(repo_a.join("crates")).unwrap();
    fs::write(repo_a.join("godot3d/project.godot"), "[application]\nconfig/name=\"RepoA\"\n").unwrap();
    fs::write(
        repo_a.join("crates/alpha.rs"),
        "pub fn alpha_unique_fn() -> &'static str {\n    \"ALPHA_ONLY_SENTINEL\"\n}\npub fn shared_handler() -> &'static str {\n    \"ALPHA_ONLY_SENTINEL\"\n}\npub fn alpha_caller() {\n    let _ = alpha_unique_fn();\n}\n",
    )
    .unwrap();
    fs::write(repo_a.join("CLAUDE.md"), "# Repo A\n").unwrap();
    init_git(&repo_a);

    // Repo B: Rust sibling (should never see repo A)
    fs::create_dir_all(repo_b.join("src")).unwrap();
    fs::write(repo_b.join("Cargo.toml"), "[package]\nname = \"repo_b\"\n").unwrap();
    fs::write(
        repo_b.join("src/beta.rs"),
        "pub fn beta_unique_fn() -> &'static str {\n    \"BETA_ONLY_SENTINEL\"\n}\npub fn shared_handler() -> &'static str {\n    \"BETA_ONLY_SENTINEL\"\n}\npub fn beta_caller() {\n    let _ = beta_unique_fn();\n}\n",
    )
    .unwrap();
    fs::write(repo_b.join("CLAUDE.md"), "@AGENTS.md\n").unwrap();
    init_git(&repo_b);

    // Desktop & mobile siblings (must remain isolated)
    fs::create_dir_all(repo_sd.join("src")).unwrap();
    fs::write(repo_sd.join("Cargo.toml"), "[package]\nname = \"sd_local\"\n").unwrap();
    fs::write(repo_sd.join("src/sd.rs"), "pub fn sd_only_symbol() -> i32 { 1 }\n").unwrap();
    init_git(&repo_sd);

    fs::create_dir_all(repo_om.join("android")).unwrap();
    fs::write(
        repo_om.join("android/App.kt"),
        "class MobileOnlyApp { fun mobile_only_sentinel() = \"MOBILE_SENTINEL\" }\n",
    )
    .unwrap();
    init_git(&repo_om);

    // Untouched repo (must stay completely unmodified)
    fs::create_dir_all(repo_untouched.join("src")).unwrap();
    fs::write(repo_untouched.join("src/u.rs"), "pub fn untouched_fn() {}\n").unwrap();
    init_git(&repo_untouched);

    // Symlinked .codegraphtool repo (must fail closed)
    fs::create_dir_all(&repo_sym).unwrap();
    std::os::unix::fs::symlink(&outside_dir, repo_sym.join(".codegraphtool")).unwrap();
    init_git(&repo_sym);

    let exe = env!("CARGO_BIN_EXE_super-desktop-client");
    let (code, out, err) = run_cmd(exe, &["code-graph", "enable", "--json"], &home, &cfg, &state, &cache);
    assert_eq!(code, 0, "{out} {err}");

    let send_stdio = |session: &str, workspace: &Path, msgs: &[Value]| -> Vec<Value> {
        let mut child = Command::new(exe)
            .args([
                "code-graph",
                "serve",
                "--session",
                session,
                "--workspace",
                workspace.to_str().unwrap(),
            ])
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", &cfg)
            .env("XDG_STATE_HOME", &state)
            .env("XDG_CACHE_HOME", &cache)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        for m in msgs {
            writeln!(input, "{m}").unwrap();
        }
        drop(input);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{:?}", output);
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    };

    // Initialize and rebuild the 4 enabled repos.
    for r in [&repo_a, &repo_b, &repo_sd, &repo_om] {
        let rs = r.to_str().unwrap();
        let (ic, io, ie) = run_cmd(exe, &["code-graph", "init-project", rs, "--json"], &home, &cfg, &state, &cache);
        assert_eq!(ic, 0, "{io} {ie}");
        let (sc, so, se) = run_cmd(
            exe,
            &["code-graph", "status", "--workspace", rs, "--rebuild", "--json"],
            &home,
            &cfg,
            &state,
            &cache,
        );
        assert_eq!(sc, 0, "{so} {se}");
        let sj: Value = serde_json::from_str(&so).unwrap();
        let db_path = sj["dbPath"].as_str().unwrap();
        assert_eq!(
            fs::canonicalize(db_path).unwrap(),
            fs::canonicalize(r.join(".codegraphtool/index.sqlite")).unwrap()
        );
        assert_eq!(
            fs::metadata(r.join(".codegraphtool")).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(db_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read_to_string(r.join(".codegraphtool/.gitignore")).unwrap(), "*\n");
        assert!(fs::read_to_string(r.join(".gitignore")).unwrap().contains(".codegraphtool/"));
    }

    // No shared global cache directory created.
    assert!(
        !cache.join("super-desktop/code-graph").exists(),
        "shared XDG cache dir must never be created"
    );

    // Git status must ignore .codegraphtool/index.sqlite.
    let gs = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(&repo_a)
        .output()
        .unwrap();
    let gs_txt = String::from_utf8_lossy(&gs.stdout);
    assert!(!gs_txt.contains("index.sqlite"), "index.sqlite leaked into git status: {gs_txt}");

    // Instructions isolation: repo_a AGENTS.md & CLAUDE.md updated with generic per-repo rules;
    // repo_b CLAUDE.md with @AGENTS.md preserved; repo_untouched completely untouched.
    let agents_a = fs::read_to_string(repo_a.join("AGENTS.md")).unwrap();
    assert!(agents_a.contains(".codegraphtool/index.sqlite"));
    assert!(agents_a.contains("code_search"));
    assert!(!agents_a.contains("sibling"));
    let claude_a = fs::read_to_string(repo_a.join("CLAUDE.md")).unwrap();
    assert!(claude_a.contains(".codegraphtool/index.sqlite"));
    assert_eq!(fs::read_to_string(repo_b.join("CLAUDE.md")).unwrap(), "@AGENTS.md\n");
    assert!(!repo_untouched.join(".codegraphtool").exists());
    assert!(!repo_untouched.join("AGENTS.md").exists());
    assert!(!repo_untouched.join(".gitignore").exists());

    // Per-repo Auto-ON & session opt-in isolation.
    assert_eq!(
        run_cmd(exe, &["code-graph", "project-auto", repo_a.to_str().unwrap(), "on", "--json"], &home, &cfg, &state, &cache).0,
        0
    );
    assert_eq!(
        run_cmd(exe, &["code-graph", "project-auto", repo_b.to_str().unwrap(), "off", "--json"], &home, &cfg, &state, &cache).0,
        0
    );

    let init_msg = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}}});
    let initd = json!({"jsonrpc":"2.0","method":"notifications/initialized"});

    // Session in repo_b blocked until explicitly opted in.
    let b_blocked = send_stdio(
        "sess_b",
        &repo_b,
        &[
            init_msg.clone(),
            initd.clone(),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"beta_unique_fn"}}}),
        ],
    );
    assert_eq!(b_blocked[1]["result"]["isError"], true);

    // Session in untouched repo stays blocked.
    let u_blocked = send_stdio(
        "sess_u",
        &repo_untouched,
        &[
            init_msg.clone(),
            initd.clone(),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"untouched_fn"}}}),
        ],
    );
    assert_eq!(u_blocked[1]["result"]["isError"], true);

    // Opt in only sess_b.
    assert_eq!(
        run_cmd(
            exe,
            &["code-graph", "session-opt-in", "sess_b", "on", "--workspace", repo_b.to_str().unwrap(), "--harness", "claude", "--json"],
            &home,
            &cfg,
            &state,
            &cache,
        ).0,
        0
    );

    // Modify both repo_a and repo_b to verify diff-context isolation.
    fs::write(
        repo_a.join("crates/alpha.rs"),
        "pub fn alpha_unique_fn() -> &'static str {\n    \"ALPHA_ONLY_SENTINEL_V2\"\n}\npub fn shared_handler() -> &'static str {\n    \"ALPHA_ONLY_SENTINEL\"\n}\npub fn alpha_caller() {\n    let _ = alpha_unique_fn();\n}\n",
    )
    .unwrap();
    fs::write(
        repo_b.join("src/beta.rs"),
        "pub fn beta_unique_fn() -> &'static str {\n    \"BETA_ONLY_SENTINEL_V2\"\n}\npub fn shared_handler() -> &'static str {\n    \"BETA_ONLY_SENTINEL\"\n}\npub fn beta_caller() {\n    let _ = beta_unique_fn();\n}\n",
    )
    .unwrap();

    // Full MCP context & session cache isolation test in repo_a.
    let a_replies = send_stdio(
        "sess_a",
        &repo_a,
        &[
            init_msg.clone(),
            initd.clone(),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"beta_unique_fn"}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"code_search","arguments":{"pattern":"BETA_ONLY_SENTINEL"}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"code_search","arguments":{"pattern":"BETA_ONLY_SENTINEL","path":"../game_server"}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"code_slice","arguments":{"targets":["../game_server/src/beta.rs:L1-L10"]}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"code_outline","arguments":{"file":"../game_server/src/beta.rs"}}}),
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"code_impact","arguments":{"symbol":"beta_unique_fn"}}}),
            json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"shared_handler"}}}),
            json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"code_diff_context","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"alpha_unique_fn"}}}),
            json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"alpha_unique_fn"}}}),
        ],
    );
    let txt = |r: &Value| r["result"]["content"][0]["text"].as_str().unwrap().to_string();
    assert!(!txt(&a_replies[1]).contains("BETA_ONLY_SENTINEL"), "explore leaked beta");
    assert!(txt(&a_replies[2]).contains("No matches found"), "search leaked beta: {}", txt(&a_replies[2]));
    assert!(txt(&a_replies[3]).contains("No matches found"), "sibling search leaked beta: {}", txt(&a_replies[3]));
    assert!(txt(&a_replies[4]).contains("not found"), "sibling slice leaked beta: {}", txt(&a_replies[4]));
    assert!(txt(&a_replies[5]).contains("not found"), "sibling outline leaked beta: {}", txt(&a_replies[5]));
    assert!(!txt(&a_replies[6]).contains("beta.rs"), "impact leaked beta: {}", txt(&a_replies[6]));
    assert!(txt(&a_replies[7]).contains("ALPHA_ONLY_SENTINEL"), "shared_handler missed alpha");
    assert!(!txt(&a_replies[7]).contains("BETA_ONLY_SENTINEL"), "shared_handler leaked beta");
    assert!(txt(&a_replies[8]).contains("ALPHA_ONLY_SENTINEL_V2"), "diff_context missed alpha");
    assert!(!txt(&a_replies[8]).contains("BETA_ONLY_SENTINEL"), "diff_context leaked beta");
    assert!(txt(&a_replies[9]).contains("ALPHA_ONLY_SENTINEL_V2"), "first alpha explore should return full code");
    assert!(txt(&a_replies[10]).contains("already sent in session"), "second alpha explore should hit session cache");

    // Repo B session is completely independent of Repo A's context & session cache.
    let b_replies = send_stdio(
        "sess_b",
        &repo_b,
        &[
            init_msg,
            initd,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"code_explore","arguments":{"query":"shared_handler"}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"code_search","arguments":{"pattern":"ALPHA_ONLY_SENTINEL"}}}),
        ],
    );
    assert!(txt(&b_replies[1]).contains("BETA_ONLY_SENTINEL"));
    assert!(!txt(&b_replies[1]).contains("ALPHA_ONLY_SENTINEL"));
    assert!(!txt(&b_replies[1]).contains("already sent in session"));
    assert!(txt(&b_replies[2]).contains("No matches found"));

    // Verify app_desktop never indexes app_mobile.
    let (sc, sd_exp, _) = run_cmd(
        exe,
        &["code-graph", "explore", "MobileOnlyApp", "--workspace", repo_sd.to_str().unwrap(), "--json"],
        &home,
        &cfg,
        &state,
        &cache,
    );
    assert_eq!(sc, 0);
    assert!(!sd_exp.contains("MOBILE_SENTINEL"), "app_desktop leaked app_mobile");

    // Per-project telemetry isolation.
    let (stc, st_out, st_err) = run_cmd(exe, &["code-graph", "stats", "--json"], &home, &cfg, &state, &cache);
    assert_eq!(stc, 0, "{st_out} {st_err}");
    let st_json: Value = serde_json::from_str(&st_out).unwrap();
    let proj_dirs: Vec<&str> = st_json["projects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["projectDir"].as_str())
        .collect();
    let ca = fs::canonicalize(&repo_a).unwrap().to_string_lossy().into_owned();
    let cb = fs::canonicalize(&repo_b).unwrap().to_string_lossy().into_owned();
    let cu = fs::canonicalize(&repo_untouched).unwrap().to_string_lossy().into_owned();
    assert!(proj_dirs.contains(&ca.as_str()), "missing repo_a in telemetry: {proj_dirs:?}");
    assert!(proj_dirs.contains(&cb.as_str()), "missing repo_b in telemetry: {proj_dirs:?}");
    assert!(!proj_dirs.contains(&cu.as_str()), "untouched repo leaked into telemetry");

    // Fail-closed: refuse $HOME and symlinked .codegraphtool.
    assert_ne!(
        run_cmd(exe, &["code-graph", "status", "--workspace", home.to_str().unwrap()], &home, &cfg, &state, &cache).0,
        0
    );
    assert!(!home.join(".codegraphtool").exists());
    run_cmd(exe, &["code-graph", "init-project", home.to_str().unwrap()], &home, &cfg, &state, &cache);
    assert!(!home.join("AGENTS.md").exists());
    assert!(!home.join(".codegraphtool").exists());

    assert_ne!(
        run_cmd(exe, &["code-graph", "status", "--workspace", repo_sym.to_str().unwrap()], &home, &cfg, &state, &cache).0,
        0
    );
    assert_eq!(fs::read_dir(&outside_dir).unwrap().count(), 0, "symlink target dir must stay empty");

    let _ = fs::remove_dir_all(&temp);
}
