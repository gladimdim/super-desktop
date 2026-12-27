//! Exercise both real entry points without a display, HOME state or daemon.
use std::os::unix::net::UnixListener;
use std::process::Command;

/// Copying an executable while another test forks can leave its write
/// descriptor open in that child, so running the copy fails with ETXTBSY.
static SPAWNING: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn cli_offline_entry_points_never_connect_or_start_the_application() {
    let _spawning = SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::env::temp_dir().join(format!("sd-cli-offline-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let listener = UnixListener::bind(root.join("super-desktop.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    // The installed executable can answer offline commands even if the GTK
    // sibling binary is absent. This also catches unintended exec fallbacks.
    let standalone = root.join("super-desktop-client");
    std::fs::copy(env!("CARGO_BIN_EXE_super-desktop-client"), &standalone).unwrap();
    for executable in [
        standalone.as_path(),
        std::path::Path::new(env!("CARGO_BIN_EXE_super-desktop")),
    ] {
        for (args, code) in [
            (vec!["--help"], 0),
            (vec!["help", "agents"], 0),
            (vec!["status", "--help"], 0),
            (vec!["harness", "list", "--help"], 0),
            (vec!["harness", "launch", "--help"], 0),
            (vec!["request", "inspect", "--help"], 0),
            (vec!["terminal", "--help"], 0),
            (vec!["terminal", "runtime", "--help"], 0),
            (vec!["terminal", "capture", "--help"], 0),
            (vec!["help", "terminal", "inspect"], 0),
            (vec!["schema", "harness", "list"], 0),
            (vec!["schema", "terminal", "follow"], 0),
            (vec!["--version"], 0),
            (vec!["schema", "--format", "json"], 0),
            (vec!["schema", "missing"], 2),
            (vec!["completion", "bash"], 0),
            (vec!["missing-command"], 2),
        ] {
            let output = Command::new(executable)
                .args(&args)
                .env("HOME", &root)
                .env("XDG_RUNTIME_DIR", &root)
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("WAYLAND_SOCKET")
                .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
                .env_remove("LD_PRELOAD")
                .output()
                .unwrap();
            assert_eq!(
                output.status.code(),
                Some(code),
                "{args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            if args[0] == "schema" {
                let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(value["schemaVersion"], 1);
                assert_eq!(value["ok"], code == 0);
                assert!(output.stderr.is_empty());
                if args==["schema","terminal","follow"] {
                    assert_eq!(value["data"]["automation"]["terminal follow"]["textPointer"],"/data/text");
                    assert!(value["data"]["responseSchemas"]["terminal follow"]["$defs"]["Capture"]["properties"]["text"].is_object());
                    assert_eq!(value["data"]["responseSchemaCoverage"]["complete"],false);
                }
            }
            if args[0] == "completion" {
                let mut bash = Command::new("bash")
                    .args(["-n"])
                    .stdin(std::process::Stdio::piped())
                    .spawn()
                    .unwrap();
                use std::io::Write;
                bash.stdin
                    .take()
                    .unwrap()
                    .write_all(&output.stdout)
                    .unwrap();
                assert!(bash.wait().unwrap().success());
            }
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }
    assert_eq!(
        std::fs::read_dir(&root).unwrap().count(),
        2,
        "offline commands wrote state"
    );
    drop(listener);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn cli_missing_control_daemon_is_an_error_without_legacy_fallback() {
    let root = std::env::temp_dir().join(format!("sd-cli-missing-{}", std::process::id()));
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let root = root.canonicalize().unwrap();
    let listener = UnixListener::bind(root.join("super-desktop.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    for binary in [
        env!("CARGO_BIN_EXE_super-desktop-client"),
        env!("CARGO_BIN_EXE_super-desktop"),
    ] {
        for extra in [
            vec!["--width","600"],
            vec!["--width","0","--height","300"],
            vec!["--ready-timeout","30s"],
            vec!["--prompt","Hello","--ready-timeout","301s"],
            vec!["--prompt","Hello","--prompt-stdin"],
        ] {
            let output=Command::new(binary).args(["harness","launch","claude","--cwd","/tmp","--request-id","invalid","--format=json"])
                .args(extra).env("HOME",&root).env("XDG_STATE_HOME",&root).env("XDG_RUNTIME_DIR",&root).output().unwrap();
            assert_eq!(output.status.code(),Some(2),"{}",String::from_utf8_lossy(&output.stdout));
        }
        let output = Command::new(binary)
            .args(["app", "status", "--format", "json"])
            .env("HOME", &root)
            .env("XDG_RUNTIME_DIR", &root)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("LD_PRELOAD")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(6));
        let data: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(data["error"]["code"], "unavailable");
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert!(!root.join("super-desktop").exists());
    }
    drop(listener);
    std::fs::remove_dir_all(root).unwrap();
}

/// Argument errors of the structured local commands are public output: pin
/// their exit codes, error codes and messages, including the forms that place
/// options between command words. None of them may reach a daemon.
#[test]
fn cli_structured_argument_errors_keep_their_codes_and_messages() {
    let _spawning = SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
    use std::os::unix::fs::DirBuilderExt;
    let root = std::env::temp_dir().join(format!("sd-cli-arguments-{}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(root.join("super-desktop"))
        .unwrap();
    let root = root.canonicalize().unwrap();
    let listener = UnixListener::bind(root.join("super-desktop/control-v1.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let rev = "a".repeat(64);
    let long_id = "a".repeat(65);
    let guards = ["--expect-epoch", "e", "--expect-revision", &rev, "--request-id", "r"];
    let mutation = "Mutation requires --request-id with 1-64 ASCII letters, digits, '_' or '-'.";
    let guard_misuse = "Guard options are for move/resize/close/mode changes; --clamp is only for move/resize.";
    let unknown = "Unknown option. Use this command's --help.";
    let invalid = "Invalid command or arguments. Use --help for accepted syntax.";
    let ranges = "Coordinates must be within -32768..32768; dimensions within 1..32768.";
    let capture = "Screen/history options are only for terminal capture; --lines requires --history.";
    let launch_only = "Launch options are only accepted by launch/create commands.";
    let lines = "--lines requires an integer from 1 to 2000.";
    let format = "Use --format text or --format json once.";
    let cases: Vec<(Vec<&str>, i32, &str, &str)> = vec![
        (vec!["terminal", "move", "card-1", "--x", "1"], 2, "invalid_arguments", mutation),
        (vec!["terminal", "move", "card-1", "--x"], 2, "invalid_arguments", "Missing geometry option value."),
        (vec!["terminal", "move", "card-1", "--x="], 2, "invalid_arguments", "Missing geometry option value."),
        (vec!["terminal", "move", "card-1", "--x", "1", "--x", "2"], 2, "invalid_arguments", "Do not repeat geometry options."),
        ([&["terminal", "move", "card-1", "--x", "1", "--y", "2", "--clamp", "--clamp"][..], &guards].concat(), 2, "invalid_arguments", unknown),
        ([&["terminal", "move", "card-1", "--x", "1", "--y", "2", "--clamp=1"][..], &guards].concat(), 2, "invalid_arguments", unknown),
        (vec!["terminal", "capture", "card-1", "--screen", "--history"], 2, "invalid_arguments", "Choose --screen or --history once."),
        (vec!["terminal", "capture", "card-1", "--screen", "--screen"], 2, "invalid_arguments", "Choose --screen or --history once."),
        (vec!["terminal", "capture", "card-1", "--lines", "0"], 2, "invalid_arguments", lines),
        (vec!["terminal", "capture", "card-1", "--lines=+5"], 2, "invalid_arguments", lines),
        (vec!["terminal", "capture", "card-1", "--history", "--lines", "5", "--lines", "6"], 2, "invalid_arguments", "Use --lines once."),
        (vec!["terminal", "capture", "card-1", "--lines", "5"], 2, "invalid_arguments", capture),
        (vec!["terminal", "runtime", "card-1", "--screen"], 2, "invalid_arguments", capture),
        (vec!["terminal", "list", "--request-id", "r"], 2, "invalid_arguments", "--request-id is only for mutation commands."),
        (vec!["terminal", "list", "--request-id"], 2, "invalid_arguments", "Missing option value."),
        (vec!["terminal", "list", "--cwd", "/tmp"], 2, "invalid_arguments", launch_only),
        (vec!["terminal", "list", "--allow-download"], 2, "invalid_arguments", launch_only),
        (vec!["terminal", "list", "--cwd", "/tmp", "--cwd", "/tmp"], 2, "invalid_arguments", "Do not repeat --cwd or --request-id."),
        (vec!["terminal", "list", "--format", "xml"], 2, "invalid_arguments", format),
        (vec!["terminal", "list", "--format=text", "--format=text"], 2, "invalid_arguments", format),
        (vec!["terminal", "list", "--format"], 2, "invalid_arguments", "Missing option value."),
        (vec!["terminal", "list", "--target", "remote"], 6, "unsupported_target", "This command supports --target local only; no local fallback was attempted."),
        (vec!["terminal", "list", "--target", "local", "--target", "local"], 2, "invalid_arguments", "Use --target once."),
        (vec!["terminal", "list", "--target"], 2, "invalid_arguments", "Missing option value."),
        (vec!["terminal", "list", "--bogus"], 2, "invalid_arguments", unknown),
        (vec!["terminal", "list", "--all"], 2, "invalid_arguments", invalid),
        (vec!["terminal", "list", "--clamp"], 2, "invalid_arguments", guard_misuse),
        (vec!["terminal", "list", "--x", "1"], 2, "invalid_arguments", guard_misuse),
        (vec!["terminal", "move", "card-1", "--x", "1", "--y", "2", "--expect-epoch", "e", "--expect-revision", &rev], 2, "invalid_arguments", mutation),
        (vec!["terminal", "move", "card-1", "--x", "1", "--expect-epoch", "e", "--expect-revision", &rev, "--request-id", "r"], 2, "invalid_arguments", "Move/resize require both coordinates/dimensions. All guarded operations require epoch/revision from terminal geometry; close also requires pane identity from terminal runtime."),
        (vec!["terminal", "move", "card-1", "--x", "1", "--y", "2", "--expect-epoch", "bad e", "--expect-revision", &rev, "--request-id", "r"], 2, "invalid_arguments", "Use the epoch and opaque revision returned by terminal geometry."),
        (vec!["terminal", "close", "card-1", "--expect-epoch", "e", "--expect-revision", &rev, "--expect-pane-identity", "bad", "--request-id", "r"], 2, "invalid_arguments", "Copy paneIdentity from terminal runtime."),
        ([&["terminal", "move", "card-1", "--x", "40000", "--y", "2"][..], &guards].concat(), 2, "invalid_arguments", ranges),
        ([&["terminal", "resize", "card-1", "--width", "0", "--height", "2"][..], &guards].concat(), 2, "invalid_arguments", ranges),
        ([&["terminal", "move", "card-1", "--x", "01", "--y", "2"][..], &guards].concat(), 2, "invalid_arguments", "Use canonical decimal integers for geometry."),
        ([&["terminal", "minimize", "card-1", "--clamp"][..], &guards].concat(), 2, "invalid_arguments", guard_misuse),
        (vec!["harness", "--format", "json", "launch", "claude", "--request-id", "r", "--cwd", "rel"], 2, "invalid_arguments", "Launch requires --cwd with an absolute directory path of at most 4096 bytes."),
        (vec!["harness", "--format", "json", "launch", "claude", "--cwd", "/tmp"], 2, "invalid_arguments", mutation),
        (vec!["harness", "--format", "json", "launch", "claude", "--cwd", "/tmp", "--request-id", "r", "--width", "600"], 2, "invalid_arguments", guard_misuse),
        (vec!["harness", "--format", "json", "launch", "claude", "--cwd", "/tmp", "--request-id", "r", "--args-file", "/x"], 2, "invalid_arguments", unknown),
        (vec!["terminal", "--format", "json", "create", "--cwd", "/tmp", "--request-id", "r", "--allow-download"], 2, "invalid_arguments", invalid),
        (vec!["terminal", "bogus", "x"], 2, "invalid_arguments", invalid),
        (vec!["terminal", "--format", "json", "status", "card-1"], 2, "invalid_arguments", invalid),
        (vec!["harness", "list", "extra"], 2, "invalid_arguments", invalid),
        (vec!["harness", "list", "--all", "--all"], 2, "invalid_arguments", unknown),
        (vec!["theme", "--format", "json", "inspect"], 2, "invalid_arguments", invalid),
        (vec!["request", "inspect", &long_id], 2, "invalid_arguments", invalid),
        (vec!["capabilities", "extra"], 2, "invalid_arguments", invalid),
    ];
    for executable in [
        env!("CARGO_BIN_EXE_super-desktop-client"),
        env!("CARGO_BIN_EXE_super-desktop"),
    ] {
        for (args, code, error, message) in &cases {
            let output = Command::new(executable)
                .args(args)
                .env("HOME", &root)
                .env("XDG_RUNTIME_DIR", &root)
                .env_remove("DISPLAY")
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("LD_PRELOAD")
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(*code), "{args:?}");
            if args.contains(&"json") {
                assert!(output.stderr.is_empty(), "{args:?}");
                let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
                assert_eq!(reply["ok"], false, "{args:?}");
                assert_eq!(reply["requestId"], "", "{args:?}");
                assert_eq!(reply["error"]["code"], *error, "{args:?}");
                assert_eq!(reply["error"]["message"], *message, "{args:?}");
            } else {
                assert!(output.stdout.is_empty(), "{args:?}");
                assert_eq!(
                    String::from_utf8_lossy(&output.stderr),
                    format!("{error}: {message}\n"),
                    "{args:?}"
                );
            }
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock,
                "{args:?} reached the daemon"
            );
        }
    }
    drop(listener);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn cli_code_graph_help_schema_and_negative_argument_checks() {
    let _spawning = SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::env::temp_dir().join(format!("sd-cli-cg-neg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let subcommands = [
        "serve",
        "status",
        "config",
        "stats",
        "sessions",
        "enable",
        "disable",
        "wire",
        "init-project",
        "project-auto",
        "session-opt-in",
        "explore",
        "search",
        "slice",
        "outline",
        "impact",
        "trace",
        "diff-context",
    ];
    for executable in [
        env!("CARGO_BIN_EXE_super-desktop-client"),
        env!("CARGO_BIN_EXE_super-desktop"),
    ] {
        // Positive: help and schema for every code-graph subcommand + terminal code-graph.
        for sub in subcommands {
            let out = Command::new(executable)
                .args(["code-graph", sub, "--help"])
                .env("HOME", &root)
                .env("XDG_CONFIG_HOME", &root)
                .env("XDG_STATE_HOME", &root)
                .env("XDG_CACHE_HOME", &root)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(0), "help failed for {sub}");
            let sch = Command::new(executable)
                .args(["schema", "code-graph", sub, "--format", "json"])
                .env("HOME", &root)
                .output()
                .unwrap();
            assert_eq!(sch.status.code(), Some(0), "schema failed for {sub}");
            let val: serde_json::Value = serde_json::from_slice(&sch.stdout).unwrap();
            assert_eq!(val["ok"], true);
            assert_eq!(val["data"]["commands"][0]["name"], format!("code-graph {sub}"));
        }
        let tc = Command::new(executable)
            .args(["schema", "terminal", "code-graph", "--format", "json"])
            .env("HOME", &root)
            .output()
            .unwrap();
        assert_eq!(tc.status.code(), Some(0));

        // Negative cases: missing args, invalid toggles/formats/numbers, unknown flags, control chars.
        let neg_cases: &[&[&str]] = &[
            &["code-graph", "unknown-sub"],
            &["code-graph", "explore"],
            &["code-graph", "slice"],
            &["code-graph", "impact"],
            &["code-graph", "trace", "one"],
            &["code-graph", "project-auto", "/tmp"],
            &["code-graph", "project-auto", "/tmp", "maybe"],
            &["code-graph", "session-opt-in", "s1"],
            &["code-graph", "session-opt-in", "s1", "maybe"],
            &["code-graph", "status", "--bogus"],
            &["code-graph", "enable", "--bogus"],
            &["code-graph", "serve", "--bogus"],
            &["code-graph", "serve", "extra-pos"],
            &["code-graph", "status", "--format", "yaml"],
            &["code-graph", "explore", "q", "--budget"],
            &["code-graph", "explore", "q", "--budget", "abc"],
            &["code-graph", "status", "--workspace"],
            &["code-graph", "slice", "a", "--max-lines"],
            &["code-graph", "impact", "a", "--depth"],
            &["code-graph", "impact", "a", "--depth", "xyz"],
            &["code-graph", "impact", "a", "--limit"],
            &["code-graph", "trace", "a", "b", "--max-hops"],
            &["code-graph", "status", "--rebuild=1"],
            &["code-graph", "enable", "--wire=1"],
            &["code-graph", "bad\x1b]52;c;secret"],
            &["code-graph", "explore", "q\x1b]52;c;secret"],
            &["code-graph", "session-opt-in", "s\x1b[31m", "on"],
            &["code-graph", "explore", "q\x1b]52;c;secret", "--json"],
            &["terminal", "code-graph", "card-1", "maybe"],
            &["terminal", "code-graph", "card-1", "on"],
            &["terminal", "code-graph", "bad id", "on", "--expect-epoch", "e", "--expect-revision", &"a".repeat(64), "--request-id", "r"],
        ];
        for args in neg_cases {
            let out = Command::new(executable)
                .args(*args)
                .env("HOME", &root)
                .env("XDG_CONFIG_HOME", &root)
                .env("XDG_STATE_HOME", &root)
                .env("XDG_CACHE_HOME", &root)
                .output()
                .unwrap();
            assert_eq!(
                out.status.code(),
                Some(2),
                "{args:?}: stdout={} stderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            assert!(
                !out.stdout.contains(&0x1b) && !out.stderr.contains(&0x1b),
                "raw ESC leaked for {args:?}"
            );
            if args.contains(&"--json") {
                let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
                assert_eq!(v["ok"], false);
            }
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cli_mcp_policy_positive_negative_and_security_checks() {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let _spawning = SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::env::temp_dir().join(format!("sd-cli-mcp-pol-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let cfg_dir = root.join("super-desktop");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&cfg_dir)
        .unwrap();
    let policy_path = cfg_dir.join("mcp.json");

    for executable in [
        env!("CARGO_BIN_EXE_super-desktop-client"),
        env!("CARGO_BIN_EXE_super-desktop"),
    ] {
        let _ = std::fs::remove_file(&policy_path);
        // Positive: show on fresh config returns all 15 boolean fields with codeGraph=false.
        let show = Command::new(executable)
            .args(["mcp", "policy", "show"])
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", &root)
            .output()
            .unwrap();
        assert_eq!(show.status.code(), Some(0));
        let mut policy: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
        assert_eq!(policy.as_object().unwrap().len(), 15);
        assert_eq!(policy["codeGraph"], false);

        // Positive: replace via --file persists 0600 file.
        policy["codeGraph"] = serde_json::json!(true);
        let good_file = root.join("good-policy.json");
        std::fs::write(&good_file, serde_json::to_string(&policy).unwrap()).unwrap();
        let rep = Command::new(executable)
            .args(["mcp", "policy", "replace", "--file", good_file.to_str().unwrap()])
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", &root)
            .output()
            .unwrap();
        assert_eq!(rep.status.code(), Some(0));
        assert_eq!(std::fs::metadata(&policy_path).unwrap().permissions().mode() & 0o777, 0o600);
        let after = Command::new(executable)
            .args(["mcp", "policy", "show"])
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", &root)
            .output()
            .unwrap();
        let after_val: serde_json::Value = serde_json::from_slice(&after.stdout).unwrap();
        assert_eq!(after_val["codeGraph"], true);

        // Negative payloads: missing field, extra field, non-boolean, bad JSON, --request-id, --target remote.
        let mut missing = policy.clone();
        missing.as_object_mut().unwrap().remove("codeGraph");
        let mut extra = policy.clone();
        extra.as_object_mut().unwrap().insert("evil".into(), serde_json::json!(true));
        let mut non_bool = policy.clone();
        non_bool["codeGraph"] = serde_json::json!("yes");
        for (idx, body) in [
            missing.to_string(),
            extra.to_string(),
            non_bool.to_string(),
            "not-json".to_string(),
        ]
        .into_iter()
        .enumerate()
        {
            let bad = root.join(format!("bad-{idx}.json"));
            std::fs::write(&bad, body).unwrap();
            let out = Command::new(executable)
                .args(["mcp", "policy", "replace", "--file", bad.to_str().unwrap()])
                .env("HOME", &root)
                .env("XDG_CONFIG_HOME", &root)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2), "case {idx} should fail");
        }
        for args in [
            vec!["mcp", "policy", "show", "--request-id", "r1"],
            vec!["mcp", "policy", "show", "--target", "remote"],
        ] {
            let out = Command::new(executable)
                .args(args)
                .env("HOME", &root)
                .env("XDG_CONFIG_HOME", &root)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2));
        }

        // Security: loose file mode, symlink, and world-writable parent dir fail closed.
        std::fs::set_permissions(&policy_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_ne!(
            Command::new(executable)
                .args(["mcp", "policy", "show"])
                .env("HOME", &root)
                .env("XDG_CONFIG_HOME", &root)
                .output()
                .unwrap()
                .status
                .code(),
            Some(0)
        );
        std::fs::set_permissions(&policy_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::set_permissions(&cfg_dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_ne!(
            Command::new(executable)
                .args(["mcp", "policy", "show"])
                .env("HOME", &root)
                .env("XDG_CONFIG_HOME", &root)
                .output()
                .unwrap()
                .status
                .code(),
            Some(0)
        );
        std::fs::set_permissions(&cfg_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let victim = root.join("victim.json");
        std::fs::write(&victim, "KEEP").unwrap();
        std::fs::remove_file(&policy_path).unwrap();
        std::os::unix::fs::symlink(&victim, &policy_path).unwrap();
        assert_ne!(
            Command::new(executable)
                .args(["mcp", "policy", "show"])
                .env("HOME", &root)
                .env("XDG_CONFIG_HOME", &root)
                .output()
                .unwrap()
                .status
                .code(),
            Some(0)
        );
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "KEEP");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cli_remaining_command_families_reject_invalid_arguments_offline() {
    let _spawning = SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::env::temp_dir().join(format!("sd-cli-fam-neg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let cases: &[&[&str]] = &[
        // telegram
        &["telegram", "bogus"],
        &["telegram", "status", "--request-id", "r1"],
        &["telegram", "setup-mini-app", "--request-id", "r1"],
        &["telegram", "set", "botToken", "--request-id", "r1"],
        // connection
        &["connection", "bogus"],
        &["connection", "invite", "--request-id", "r1"],
        &["connection", "approve", "abc", "--request-id", "r1"],
        &["connection", "reject", "abc", "--request-id", "r1"],
        &["connection", "tv-code", "bogus"],
        // peer
        &["peer", "add", "--port", "0"],
        &["peer", "add", "--port", "70000"],
        &["peer", "list", "extra"],
        // terminal files
        &["terminal", "files", "read", "card-1", &"a".repeat(64), "--offset", "1", "--output", "/tmp/x"],
        &["terminal", "files", "read", "card-1", "bad-asset"],
        &["terminal", "files", "read", "card-1", &"a".repeat(64), "--offset", "abc"],
        // audit / access / doctor / updates
        &["access", "list", "--request-id", "r1"],
        &["audit", "list", "--output", "/tmp/x"],
        &["audit", "export", "--limit", "10", "--output", "/tmp/x"],
        &["updates", "install", "--check", "c1", "--expect-version", "1.0.0", "--expect-commit", "short", "--request-id", "r1"],
        &["doctor", "--request-id", "r1"],
        // settings / note / workspace
        &["settings", "shortcut", "preview", "--combo", "SUPER + F8", "--preview", "abc"],
        &["settings", "shortcut", "apply", "--combo", "SUPER + F8", "--request-id", "r1"],
        &["note", "create", "--request-id", "r1"],
        &["workspace", "set", "/tmp"],
    ];
    for executable in [
        env!("CARGO_BIN_EXE_super-desktop-client"),
        env!("CARGO_BIN_EXE_super-desktop"),
    ] {
        for args in cases {
            let out = Command::new(executable)
                .args(*args)
                .env("HOME", &root)
                .env("XDG_CONFIG_HOME", &root)
                .env("XDG_STATE_HOME", &root)
                .env("XDG_RUNTIME_DIR", &root)
                .output()
                .unwrap();
            assert_eq!(
                out.status.code(),
                Some(2),
                "{args:?}: stdout={} stderr={}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}
