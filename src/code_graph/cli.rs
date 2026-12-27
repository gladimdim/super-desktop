//! CLI entry point for `super-desktop code-graph ...`.
use super::mcp;
use super::queries::{query_explore, query_impact, query_slice, query_status_data, query_trace};
use super::redact;
use super::settings;
use super::telemetry;
use super::SUPPORTED_LANGUAGES;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: super-desktop code-graph <command> [options]

  serve [--session ID] [--workspace PATH]
                                      run the standalone Code Graph MCP stdio server
  status [--workspace PATH] [--rebuild] [--json]
                                      inspect index status, sync counts and languages
  config [--json]                     show Code Graph settings, harness wiring and MCP config
  stats [--json]                      show token-savings totals, projects and sessions
  sessions [--json]                   list tracked harness sessions and badge colors
  enable [--wire] [--json]            enable Code Graph MCP globally (optionally wire harnesses)
  disable [--json]                    disable Code Graph MCP globally
  wire [--json]                       wire Code Graph MCP into installed harnesses
  init-project [PATH] [--workspace PATH] [--json]
                                      inject Code Graph MCP instructions into a project
  project-auto PATH on|off [--json]   toggle per-project Auto-ON
  session-opt-in SESSION on|off [--workspace PATH] [--harness NAME] [--json]
                                      toggle per-session opt-in override
  explore QUERY [--workspace PATH] [--budget N] [--session ID] [--json]
                                      search symbols and return ranked source slices
  slice TARGET... [--workspace PATH] [--max-lines N] [--context N] [--session ID] [--json]
                                      return exact numbered source slices
  impact SYMBOL [--workspace PATH] [--depth N] [--limit N] [--session ID] [--json]
                                      show multi-hop callers and consumers
  trace SOURCE TARGET [--workspace PATH] [--max-hops N] [--session ID] [--json]
                                      find shortest call/import/scene path

All read and control subcommands also accept --format text|json (alias for --json).
Pass --help or -h to any subcommand for details.";

fn command_help(command: &str) -> Option<String> {
    let mut lines = USAGE.lines().skip_while(|l| {
        let trimmed = l.trim_start();
        !(trimmed.starts_with(&format!("{command} ")) || trimmed == command)
    });
    let first = lines.next()?;
    let rest: Vec<&str> = lines.take_while(|l| l.starts_with("     ")).collect();
    Some(
        format!(
            "usage: super-desktop code-graph {}\n{}",
            first.trim_start(),
            rest.join("\n")
        )
        .trim_end()
        .to_owned(),
    )
}

#[derive(Debug)]
struct Flags {
    positional: Vec<String>,
    values: BTreeMap<String, String>,
    flags: Vec<String>,
    json: bool,
}

impl Flags {
    fn parse(args: &[String], valued: &[&str], bool_flags: &[&str]) -> Result<Self, String> {
        let mut parsed = Self {
            positional: Vec::new(),
            values: BTreeMap::new(),
            flags: Vec::new(),
            json: false,
        };
        let mut i = 0;
        while i < args.len() {
            let arg = &args[i];
            if arg == "--" {
                parsed.positional.extend(args[i + 1..].iter().cloned());
                break;
            }
            if arg == "--json" {
                parsed.json = true;
                i += 1;
                continue;
            }
            if let Some(rest) = arg.strip_prefix("--") {
                let (name, inline) = rest
                    .split_once('=')
                    .map_or((rest, None), |(a, b)| (a, Some(b)));
                if name == "format" {
                    let val = match inline {
                        Some(v) => v,
                        None => {
                            i += 1;
                            args.get(i)
                                .map(String::as_str)
                                .ok_or_else(|| "--format needs text or json".to_string())?
                        }
                    };
                    match val {
                        "json" => parsed.json = true,
                        "text" => parsed.json = false,
                        other => return Err(format!("invalid --format {other:?}; use text or json")),
                    }
                    i += 1;
                    continue;
                }
                if bool_flags.contains(&name) {
                    if inline.is_some() {
                        return Err(format!("--{name} does not take a value"));
                    }
                    if !parsed.flags.iter().any(|f| f == name) {
                        parsed.flags.push(name.to_string());
                    }
                    i += 1;
                    continue;
                }
                if valued.contains(&name) {
                    let val = match inline {
                        Some(v) => v.to_string(),
                        None => {
                            i += 1;
                            args.get(i)
                                .cloned()
                                .ok_or_else(|| format!("--{name} needs a value"))?
                        }
                    };
                    parsed.values.insert(name.to_string(), val);
                    i += 1;
                    continue;
                }
                return Err(format!("unknown option --{name}"));
            }
            parsed.positional.push(arg.clone());
            i += 1;
        }
        Ok(parsed)
    }

    fn has(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    fn workspace(&self) -> Option<PathBuf> {
        self.get("workspace")
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
    }

    fn usize_opt(&self, name: &str) -> Result<Option<usize>, String> {
        self.get(name)
            .map(|v| {
                v.parse::<usize>()
                    .map_err(|_| format!("--{name} needs a non-negative integer, got {v:?}"))
            })
            .transpose()
    }
}

fn wants_json(args: &[String]) -> bool {
    args.iter().any(|a| a == "--json" || a == "--format=json")
        || args
            .windows(2)
            .any(|w| w[0] == "--format" && w[1] == "json")
}

fn print_json(value: &Value) {
    let raw = serde_json::to_string_pretty(value).unwrap_or_default();
    println!("{}", redact::sanitize_json_output(&raw));
}

fn emit_error(json_mode: bool, code: i32, msg: &str) -> i32 {
    let safe_msg = redact::sanitize_output(&redact::redact_tokens(msg));
    if json_mode {
        print_json(&json!({ "ok": false, "error": safe_msg }));
    } else {
        eprintln!("super-desktop code-graph: {safe_msg}");
    }
    code
}

fn validate_path_arg(raw: &str) -> Result<(), &'static str> {
    if raw.chars().any(char::is_control) {
        return Err("path must not contain control characters");
    }
    Ok(())
}

fn validate_session_id(raw: &str) -> Result<&str, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_control) {
        return Err("SESSION must be 1-256 characters without control characters");
    }
    Ok(trimmed)
}

fn load_settings_checked() -> Result<settings::CodeGraphSettings, String> {
    settings::load().map_err(|e| format!("Failed to read Code Graph settings: {e}"))
}

fn parse_toggle(val: &str) -> Result<bool, String> {
    match val.trim().to_ascii_lowercase().as_str() {
        "on" | "true" | "1" => Ok(true),
        "off" | "false" | "0" => Ok(false),
        other => Err(format!("expected on or off, got {other:?}")),
    }
}

fn badge_color_str(color: telemetry::BadgeColor) -> &'static str {
    match color {
        telemetry::BadgeColor::Green => "green",
        telemetry::BadgeColor::Yellow => "yellow",
        telemetry::BadgeColor::Red => "red",
    }
}

fn wire_results_json(results: &[settings::HarnessWireResult]) -> Vec<Value> {
    results
        .iter()
        .map(|r| {
            json!({
                "id": r.id,
                "label": r.label,
                "ok": r.ok,
                "message": r.message
            })
        })
        .collect()
}

fn workspace_key(ws: Option<&Path>) -> String {
    ws.map(|p| p.to_string_lossy().into_owned())
        .or_else(|| {
            std::env::current_dir()
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

fn tokens_saved_from_bytes(returned_bytes: usize, avoided_bytes: usize) -> u64 {
    ((avoided_bytes / 4) as u64).saturating_sub((returned_bytes / 4) as u64)
}

fn session_json(s: &telemetry::SessionStats, global_enabled: bool) -> Value {
    json!({
        "sessionId": s.session_id,
        "harness": s.harness,
        "projectDir": s.project_dir,
        "optedIn": s.opted_in,
        "badgeColor": badge_color_str(s.color(global_enabled)),
        "queries": s.queries,
        "tokensSaved": s.tokens_saved,
        "returnedTokens": s.returned_tokens,
        "avoidedTokens": s.avoided_tokens,
        "lastQueryAt": s.last_query_at,
        "lastError": s.last_error,
        "updatedAt": s.updated_at
    })
}

pub fn run(args: &[String]) -> i32 {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };

    if matches!(sub, "help" | "--help" | "-h") {
        if let Some(topic) = rest.first() {
            if let Some(help) = command_help(topic) {
                println!("{help}\n\nAll commands: super-desktop code-graph help");
                return 0;
            }
        }
        println!("{USAGE}");
        return 0;
    }

    if rest.iter().any(|a| a == "--help" || a == "-h") {
        let lookup = if sub == "graph" { "status" } else { sub };
        match command_help(lookup) {
            Some(help) => println!("{help}\n\nAll commands: super-desktop code-graph help"),
            None => println!("{USAGE}"),
        }
        return 0;
    }

    let json_hint = wants_json(rest);

    match sub {
        "serve" => {
            let f = match Flags::parse(rest, &["session", "workspace"], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            if !f.positional.is_empty() {
                return emit_error(json_hint, 2, "serve takes no positional arguments");
            }
            if let Some(s) = f.get("session") {
                if let Err(e) = validate_session_id(s) {
                    return emit_error(json_hint, 2, e);
                }
            }
            if let Some(w) = f.get("workspace") {
                if let Err(e) = validate_path_arg(w) {
                    return emit_error(json_hint, 2, e);
                }
            }
            mcp::serve(
                f.get("session").map(String::from),
                f.get("workspace").map(String::from),
            )
        }
        "enable" => {
            let f = match Flags::parse(rest, &[], &["wire"]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            let mut s = match load_settings_checked() {
                Ok(s) => s,
                Err(e) => return emit_error(f.json, 1, &e),
            };
            s.enabled = true;
            if let Err(e) = settings::save(&s) {
                return emit_error(f.json, 1, &format!("Failed to save Code Graph settings: {e}"));
            }
            let wire_res = f.has("wire").then(|| {
                let exe = settings::executable();
                (exe.clone(), settings::wire_harnesses(&exe))
            });
            if f.json {
                let mut payload = json!({ "ok": true, "enabled": true });
                if let Some((exe, results)) = wire_res {
                    payload["executable"] = json!(exe);
                    payload["wiredCount"] = json!(results.iter().filter(|r| r.ok).count());
                    payload["totalCount"] = json!(results.len());
                    payload["wired"] = json!(wire_results_json(&results));
                }
                print_json(&payload);
            } else {
                println!("Code Graph MCP enabled.");
                if let Some((exe, results)) = wire_res {
                    println!("Wiring Code Graph MCP -> {} code-graph serve", exe.display());
                    for r in results {
                        println!(
                            "  [{}] {}: {}",
                            if r.ok { "OK" } else { "SKIP" },
                            r.label,
                            r.message
                        );
                    }
                }
            }
            0
        }
        "disable" => {
            let f = match Flags::parse(rest, &[], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            let mut s = match load_settings_checked() {
                Ok(s) => s,
                Err(e) => return emit_error(f.json, 1, &e),
            };
            s.enabled = false;
            if let Err(e) = settings::save(&s) {
                return emit_error(f.json, 1, &format!("Failed to save Code Graph settings: {e}"));
            }
            if f.json {
                print_json(&json!({ "ok": true, "enabled": false }));
            } else {
                println!("Code Graph MCP disabled.");
            }
            0
        }
        "wire" => {
            let f = match Flags::parse(rest, &[], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            let exe = settings::executable();
            let results = settings::wire_harnesses(&exe);
            let wired_count = results.iter().filter(|r| r.ok).count();
            if f.json {
                print_json(&json!({
                    "ok": true,
                    "executable": exe,
                    "wiredCount": wired_count,
                    "totalCount": results.len(),
                    "results": wire_results_json(&results)
                }));
            } else {
                println!("Wiring Code Graph MCP -> {} code-graph serve", exe.display());
                for r in &results {
                    println!(
                        "  [{}] {}: {}",
                        if r.ok { "OK" } else { "SKIP" },
                        r.label,
                        r.message
                    );
                }
            }
            0
        }
        "config" => {
            let f = match Flags::parse(rest, &[], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            let cfg = match load_settings_checked() {
                Ok(c) => c,
                Err(e) => return emit_error(f.json, 1, &e),
            };
            let exe = settings::executable();
            let settings_path = settings::path()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mcp_cfg: Value =
                serde_json::from_str(&settings::connection_config(&exe)).unwrap_or(json!({}));
            let harnesses = settings::detect_harness_wiring(&exe);
            if f.json {
                let harness_rows: Vec<Value> = harnesses
                    .iter()
                    .map(|h| {
                        json!({
                            "id": h.id,
                            "label": h.label,
                            "configPath": h.config_path,
                            "configExists": h.config_exists,
                            "wiredToSd": h.wired_to_sd,
                            "wiredOther": h.wired_other
                        })
                    })
                    .collect();
                print_json(&json!({
                    "ok": true,
                    "enabled": cfg.enabled,
                    "autoProjects": cfg.auto_projects,
                    "settingsPath": settings_path,
                    "executable": exe,
                    "mcpConfig": mcp_cfg,
                    "harnesses": harness_rows,
                    "languages": SUPPORTED_LANGUAGES
                }));
            } else {
                println!("Enabled: {}", cfg.enabled);
                println!("Settings: {settings_path}");
                println!("Executable: {}", exe.display());
                println!("Harnesses:");
                for h in &harnesses {
                    let state = if h.wired_to_sd {
                        "SD Native"
                    } else if h.wired_other {
                        "External"
                    } else {
                        "Not wired"
                    };
                    println!("  {:<12}: {state} ({})", h.label, h.config_path.display());
                }
                if !cfg.auto_projects.is_empty() {
                    println!("Auto-ON projects:");
                    for (dir, on) in &cfg.auto_projects {
                        println!("  {dir}: {}", if *on { "on" } else { "off" });
                    }
                }
                println!("Languages: {SUPPORTED_LANGUAGES}");
            }
            0
        }
        "init-project" => {
            let f = match Flags::parse(rest, &["workspace"], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            let dir = f
                .positional
                .first()
                .cloned()
                .or_else(|| f.get("workspace").map(String::from))
                .or_else(|| {
                    std::env::current_dir()
                        .ok()
                        .map(|p| p.to_string_lossy().into_owned())
                })
                .unwrap_or_default();
            if let Err(e) = validate_path_arg(&dir) {
                return emit_error(f.json, 2, e);
            }
            let updated = settings::ensure_project_instructions(&dir);
            if f.json {
                print_json(&json!({
                    "ok": true,
                    "project": dir,
                    "updated": updated
                }));
            } else {
                println!(
                    "Code Graph instructions {}: {dir}",
                    if updated { "updated" } else { "already configured" }
                );
            }
            0
        }
        "project-auto" => {
            let f = match Flags::parse(rest, &[], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            if f.positional.len() != 2 {
                return emit_error(f.json, 2, "Usage: super-desktop code-graph project-auto PATH on|off");
            }
            if let Err(e) = validate_path_arg(&f.positional[0]) {
                return emit_error(f.json, 2, e);
            }
            let on = match parse_toggle(&f.positional[1]) {
                Ok(v) => v,
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let canon = settings::canonical_dir(&f.positional[0]);
            if canon.is_empty() {
                return emit_error(f.json, 2, "Invalid project path");
            }
            let mut cfg = match load_settings_checked() {
                Ok(c) => c,
                Err(e) => return emit_error(f.json, 1, &e),
            };
            cfg.set_project_auto(&canon, on);
            if let Err(e) = settings::save(&cfg) {
                return emit_error(f.json, 1, &format!("Failed to save Code Graph settings: {e}"));
            }
            let instructions_updated = if on {
                settings::ensure_project_instructions(&canon)
            } else {
                false
            };
            if f.json {
                print_json(&json!({
                    "ok": true,
                    "project": canon,
                    "autoOn": on,
                    "instructionsUpdated": instructions_updated
                }));
            } else {
                println!(
                    "Code Graph Auto-ON {}: {canon}",
                    if on { "enabled" } else { "disabled" }
                );
            }
            0
        }
        "session-opt-in" => {
            let f = match Flags::parse(rest, &["workspace", "harness"], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            if f.positional.len() != 2 {
                return emit_error(
                    f.json,
                    2,
                    "Usage: super-desktop code-graph session-opt-in SESSION on|off [--workspace PATH] [--harness NAME]",
                );
            }
            let session_id = match validate_session_id(&f.positional[0]) {
                Ok(s) => s,
                Err(e) => return emit_error(f.json, 2, e),
            };
            if let Some(w) = f.get("workspace") {
                if let Err(e) = validate_path_arg(w) {
                    return emit_error(f.json, 2, e);
                }
            }
            let opted_in = match parse_toggle(&f.positional[1]) {
                Ok(v) => v,
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let ws_str = f
                .get("workspace")
                .map(settings::canonical_dir)
                .unwrap_or_default();
            let harness = f.get("harness").unwrap_or("");
            if harness.chars().any(char::is_control) {
                return emit_error(f.json, 2, "harness must not contain control characters");
            }
            telemetry::set_session_opt_in(session_id, harness, &ws_str, opted_in);
            let instructions_updated = if opted_in && !ws_str.is_empty() {
                settings::ensure_project_instructions(&ws_str)
            } else {
                false
            };
            let cfg = match load_settings_checked() {
                Ok(c) => c,
                Err(e) => return emit_error(f.json, 1, &e),
            };
            let bstate = telemetry::session_state(session_id, &ws_str, &cfg);
            if f.json {
                print_json(&json!({
                    "ok": true,
                    "sessionId": session_id,
                    "optedIn": opted_in,
                    "workspace": ws_str,
                    "harness": harness,
                    "badgeColor": badge_color_str(bstate.color),
                    "instructionsUpdated": instructions_updated
                }));
            } else {
                println!(
                    "Code Graph session {session_id}: {} ({})",
                    if opted_in { "opted in" } else { "opted out" },
                    bstate.color.label()
                );
            }
            0
        }
        "stats" => {
            let f = match Flags::parse(rest, &[], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            let cfg = match load_settings_checked() {
                Ok(c) => c,
                Err(e) => return emit_error(f.json, 1, &e),
            };
            let tot = telemetry::total_stats();
            let total_pct = telemetry::reduction_pct(tot.tokens_saved, tot.avoided_tokens);
            let mut projects: Vec<(String, telemetry::ProjectStats)> =
                telemetry::all_project_stats().into_iter().collect();
            projects.sort_by(|a, b| {
                b.1.tokens_saved
                    .cmp(&a.1.tokens_saved)
                    .then_with(|| b.1.queries.cmp(&a.1.queries))
                    .then_with(|| a.0.cmp(&b.0))
            });
            let sessions = telemetry::all_sessions();
            if f.json {
                let proj_json: Vec<Value> = projects
                    .iter()
                    .map(|(dir, st)| {
                        json!({
                            "projectDir": dir,
                            "queries": st.queries,
                            "tokensSaved": st.tokens_saved,
                            "returnedTokens": st.returned_tokens,
                            "avoidedTokens": st.avoided_tokens,
                            "reductionPct": telemetry::reduction_pct(st.tokens_saved, st.avoided_tokens),
                            "lastQueryAt": st.last_query_at
                        })
                    })
                    .collect();
                let sess_json: Vec<Value> =
                    sessions.iter().map(|s| session_json(s, cfg.enabled)).collect();
                print_json(&json!({
                    "ok": true,
                    "enabled": cfg.enabled,
                    "totals": {
                        "queries": tot.queries,
                        "tokensSaved": tot.tokens_saved,
                        "returnedTokens": tot.returned_tokens,
                        "avoidedTokens": tot.avoided_tokens,
                        "reductionPct": total_pct,
                        "lastQueryAt": tot.last_query_at
                    },
                    "projects": proj_json,
                    "sessions": sess_json
                }));
            } else {
                println!(
                    "Code Graph Totals: {} queries, ~{} tokens saved ({}% reduction, returned ~{}, avoided ~{})",
                    tot.queries,
                    telemetry::format_tokens(tot.tokens_saved),
                    total_pct,
                    telemetry::format_tokens(tot.returned_tokens),
                    telemetry::format_tokens(tot.avoided_tokens)
                );
                for (proj, st) in &projects {
                    println!(
                        "  {proj}: {} queries, ~{} tokens saved ({}%)",
                        st.queries,
                        telemetry::format_tokens(st.tokens_saved),
                        telemetry::reduction_pct(st.tokens_saved, st.avoided_tokens)
                    );
                }
            }
            0
        }
        "sessions" => {
            let f = match Flags::parse(rest, &[], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            let cfg = match load_settings_checked() {
                Ok(c) => c,
                Err(e) => return emit_error(f.json, 1, &e),
            };
            let sessions = telemetry::all_sessions();
            if f.json {
                let rows: Vec<Value> =
                    sessions.iter().map(|s| session_json(s, cfg.enabled)).collect();
                print_json(&json!({
                    "ok": true,
                    "globalEnabled": cfg.enabled,
                    "sessions": rows
                }));
            } else if sessions.is_empty() {
                println!("No Code Graph sessions recorded yet.");
            } else {
                println!("Global enabled: {}", cfg.enabled);
                for s in &sessions {
                    let color = s.color(cfg.enabled);
                    println!(
                        "  [{}] {} ({}) {} · {} queries · ~{} saved",
                        color.label(),
                        s.session_id,
                        if s.harness.is_empty() { "unknown" } else { &s.harness },
                        s.project_dir,
                        s.queries,
                        telemetry::format_tokens(s.tokens_saved)
                    );
                }
            }
            0
        }
        "status" | "graph" => {
            let f = match Flags::parse(rest, &["workspace"], &["rebuild"]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            if let Some(w) = f.get("workspace") {
                if let Err(e) = validate_path_arg(w) {
                    return emit_error(f.json, 2, e);
                }
            }
            let ws = f.workspace();
            let rebuild = f.has("rebuild");
            let cfg = match load_settings_checked() {
                Ok(c) => c,
                Err(e) => return emit_error(f.json, 1, &e),
            };
            match query_status_data(ws.as_deref(), rebuild) {
                Ok(data) => {
                    if f.json {
                        print_json(&json!({
                            "ok": true,
                            "enabled": cfg.enabled,
                            "workspace": data.workspace,
                            "profile": data.profile,
                            "gitRoot": data.git_root,
                            "dbPath": data.db_path,
                            "dbBytes": data.db_bytes,
                            "sync": data.sync,
                            "totals": data.totals,
                            "repos": data.repos,
                            "languages": SUPPORTED_LANGUAGES
                        }));
                    } else {
                        let db_kb = data.db_bytes as f64 / 1024.0;
                        println!("Workspace: {} (profile={})", data.workspace, data.profile);
                        println!("Enabled: {}", cfg.enabled);
                        println!("DB: {} ({db_kb:.1} KB)", data.db_path);
                        println!(
                            "Sync: scanned={} added={} updated={} deleted={} rebuilt={} in {:.2} ms",
                            data.sync.scanned,
                            data.sync.added,
                            data.sync.updated,
                            data.sync.deleted,
                            data.sync.rebuilt,
                            data.sync.ms
                        );
                        println!(
                            "Totals: {} files, {} symbols, {} edges",
                            data.totals.files, data.totals.symbols, data.totals.edges
                        );
                        for r in data.repos {
                            println!("  {:<14}: {} files", r.repo, r.files);
                        }
                        println!("Languages: {SUPPORTED_LANGUAGES}");
                    }
                    0
                }
                Err(e) => emit_error(f.json, 1, &e),
            }
        }
        "explore" => {
            let f = match Flags::parse(rest, &["workspace", "session", "budget"], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            let q = f.positional.join(" ");
            if q.trim().is_empty() {
                return emit_error(f.json, 2, "Usage: super-desktop code-graph explore QUERY");
            }
            if q.chars().any(char::is_control) {
                return emit_error(f.json, 2, "query must not contain control characters");
            }
            if let Some(w) = f.get("workspace") {
                if let Err(e) = validate_path_arg(w) {
                    return emit_error(f.json, 2, e);
                }
            }
            if let Some(s) = f.get("session") {
                if let Err(e) = validate_session_id(s) {
                    return emit_error(f.json, 2, e);
                }
            }
            let budget = match f.usize_opt("budget") {
                Ok(v) => v.unwrap_or(160).clamp(20, 600),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let ws = f.workspace();
            let ws_str = workspace_key(ws.as_deref());
            let session = f.get("session").unwrap_or("");
            match query_explore(&q, budget, ws.as_deref()) {
                Ok(r) => {
                    telemetry::record_query(
                        session,
                        "cli",
                        &ws_str,
                        r.returned_bytes,
                        r.avoided_bytes,
                        None,
                    );
                    if f.json {
                        print_json(&json!({
                            "ok": true,
                            "query": q,
                            "workspace": ws_str,
                            "text": r.text,
                            "returnedBytes": r.returned_bytes,
                            "avoidedBytes": r.avoided_bytes,
                            "tokensSaved": tokens_saved_from_bytes(r.returned_bytes, r.avoided_bytes)
                        }));
                    } else {
                        println!("{}", redact::sanitize_output(&r.text));
                    }
                    0
                }
                Err(e) => emit_error(f.json, 1, &e),
            }
        }
        "slice" => {
            let f = match Flags::parse(rest, &["workspace", "session", "max-lines", "context"], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            if f.positional.is_empty() {
                return emit_error(f.json, 2, "Usage: super-desktop code-graph slice TARGET...");
            }
            if f.positional.iter().any(|t| t.chars().any(char::is_control)) {
                return emit_error(f.json, 2, "targets must not contain control characters");
            }
            if let Some(w) = f.get("workspace") {
                if let Err(e) = validate_path_arg(w) {
                    return emit_error(f.json, 2, e);
                }
            }
            if let Some(s) = f.get("session") {
                if let Err(e) = validate_session_id(s) {
                    return emit_error(f.json, 2, e);
                }
            }
            let max_lines = match f.usize_opt("max-lines") {
                Ok(v) => v.unwrap_or(220).clamp(10, 600),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let context = match f.usize_opt("context") {
                Ok(v) => v.unwrap_or(0).min(20),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let ws = f.workspace();
            let ws_str = workspace_key(ws.as_deref());
            let session = f.get("session").unwrap_or("");
            match query_slice(&f.positional, max_lines, context, ws.as_deref()) {
                Ok(r) => {
                    telemetry::record_query(
                        session,
                        "cli",
                        &ws_str,
                        r.returned_bytes,
                        r.avoided_bytes,
                        None,
                    );
                    if f.json {
                        print_json(&json!({
                            "ok": true,
                            "targets": f.positional,
                            "workspace": ws_str,
                            "text": r.text,
                            "returnedBytes": r.returned_bytes,
                            "avoidedBytes": r.avoided_bytes,
                            "tokensSaved": tokens_saved_from_bytes(r.returned_bytes, r.avoided_bytes)
                        }));
                    } else {
                        println!("{}", redact::sanitize_output(&r.text));
                    }
                    0
                }
                Err(e) => emit_error(f.json, 1, &e),
            }
        }
        "impact" => {
            let f = match Flags::parse(rest, &["workspace", "session", "depth", "limit"], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            let Some(sym) = f.positional.first().map(String::as_str).filter(|s| !s.trim().is_empty()) else {
                return emit_error(f.json, 2, "Usage: super-desktop code-graph impact SYMBOL");
            };
            if sym.chars().any(char::is_control) {
                return emit_error(f.json, 2, "symbol must not contain control characters");
            }
            if let Some(w) = f.get("workspace") {
                if let Err(e) = validate_path_arg(w) {
                    return emit_error(f.json, 2, e);
                }
            }
            if let Some(s) = f.get("session") {
                if let Err(e) = validate_session_id(s) {
                    return emit_error(f.json, 2, e);
                }
            }
            let depth = match f.usize_opt("depth") {
                Ok(v) => v.unwrap_or(2).clamp(1, 4),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let limit = match f.usize_opt("limit") {
                Ok(v) => v.unwrap_or(25).clamp(5, 100),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let ws = f.workspace();
            let ws_str = workspace_key(ws.as_deref());
            let session = f.get("session").unwrap_or("");
            match query_impact(sym, depth, limit, ws.as_deref()) {
                Ok(r) => {
                    telemetry::record_query(
                        session,
                        "cli",
                        &ws_str,
                        r.returned_bytes,
                        r.avoided_bytes,
                        None,
                    );
                    if f.json {
                        print_json(&json!({
                            "ok": true,
                            "symbol": sym,
                            "depth": depth,
                            "limit": limit,
                            "workspace": ws_str,
                            "text": r.text,
                            "returnedBytes": r.returned_bytes,
                            "avoidedBytes": r.avoided_bytes,
                            "tokensSaved": tokens_saved_from_bytes(r.returned_bytes, r.avoided_bytes)
                        }));
                    } else {
                        println!("{}", redact::sanitize_output(&r.text));
                    }
                    0
                }
                Err(e) => emit_error(f.json, 1, &e),
            }
        }
        "trace" => {
            let f = match Flags::parse(rest, &["workspace", "session", "max-hops"], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            if f.positional.len() < 2
                || f.positional[0].trim().is_empty()
                || f.positional[1].trim().is_empty()
            {
                return emit_error(f.json, 2, "Usage: super-desktop code-graph trace SOURCE TARGET");
            }
            let src = &f.positional[0];
            let dst = &f.positional[1];
            if src.chars().any(char::is_control) || dst.chars().any(char::is_control) {
                return emit_error(f.json, 2, "source and target must not contain control characters");
            }
            if let Some(w) = f.get("workspace") {
                if let Err(e) = validate_path_arg(w) {
                    return emit_error(f.json, 2, e);
                }
            }
            if let Some(s) = f.get("session") {
                if let Err(e) = validate_session_id(s) {
                    return emit_error(f.json, 2, e);
                }
            }
            let max_hops = match f.usize_opt("max-hops") {
                Ok(v) => v.unwrap_or(5).clamp(1, 6),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let ws = f.workspace();
            let ws_str = workspace_key(ws.as_deref());
            let session = f.get("session").unwrap_or("");
            match query_trace(src, dst, max_hops, ws.as_deref()) {
                Ok(r) => {
                    telemetry::record_query(
                        session,
                        "cli",
                        &ws_str,
                        r.returned_bytes,
                        r.avoided_bytes,
                        None,
                    );
                    if f.json {
                        print_json(&json!({
                            "ok": true,
                            "source": src,
                            "target": dst,
                            "maxHops": max_hops,
                            "workspace": ws_str,
                            "text": r.text,
                            "returnedBytes": r.returned_bytes,
                            "avoidedBytes": r.avoided_bytes,
                            "tokensSaved": tokens_saved_from_bytes(r.returned_bytes, r.avoided_bytes)
                        }));
                    } else {
                        println!("{}", r.text);
                    }
                    0
                }
                Err(e) => emit_error(f.json, 1, &e),
            }
        }
        other => emit_error(json_hint, 2, &format!("unknown command {other:?}\n\n{USAGE}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_string()).collect()
    }

    #[test]
    fn flags_parse_supports_inline_and_separate_values_and_format() {
        let f = Flags::parse(
            &s(&["--workspace=/tmp/r", "--budget", "90", "--format=json", "hello"]),
            &["workspace", "budget"],
            &[],
        )
        .unwrap();
        assert_eq!(f.get("workspace"), Some("/tmp/r"));
        assert_eq!(f.usize_opt("budget").unwrap(), Some(90));
        assert!(f.json);
        assert_eq!(f.positional, vec!["hello"]);

        let f2 = Flags::parse(&s(&["--format", "text", "--rebuild"]), &[], &["rebuild"]).unwrap();
        assert!(!f2.json);
        assert!(f2.has("rebuild"));

        assert!(Flags::parse(&s(&["--format", "yaml"]), &[], &[]).is_err());
        assert!(Flags::parse(&s(&["--unknown"]), &[], &[]).is_err());
        assert!(Flags::parse(&s(&["--budget"]), &["budget"], &[]).is_err());
        assert!(Flags::parse(&s(&["--rebuild=yes"]), &[], &["rebuild"]).is_err());
    }

    #[test]
    fn help_and_usage_errors_return_expected_codes() {
        assert_eq!(run(&s(&["--help"])), 0);
        assert_eq!(run(&s(&["help", "explore"])), 0);
        assert_eq!(run(&s(&["status", "--help"])), 0);
        assert_eq!(run(&s(&["unknown-cmd"])), 2);
        assert_eq!(run(&s(&["explore"])), 2);
        assert_eq!(run(&s(&["slice"])), 2);
        assert_eq!(run(&s(&["impact"])), 2);
        assert_eq!(run(&s(&["trace", "only-one"])), 2);
        assert_eq!(run(&s(&["project-auto", "/tmp"])), 2);
        assert_eq!(run(&s(&["project-auto", "/tmp", "maybe"])), 2);
        assert_eq!(run(&s(&["session-opt-in", "s1", "maybe"])), 2);
    }

    #[test]
    fn toggle_parser_handles_on_off_variants() {
        assert_eq!(parse_toggle("on").unwrap(), true);
        assert_eq!(parse_toggle("TRUE").unwrap(), true);
        assert_eq!(parse_toggle("1").unwrap(), true);
        assert_eq!(parse_toggle("off").unwrap(), false);
        assert_eq!(parse_toggle("False").unwrap(), false);
        assert_eq!(parse_toggle("0").unwrap(), false);
            assert!(parse_toggle("yes").is_err());
    }

    #[test]
    fn control_chars_and_invalid_numeric_flags_are_rejected() {
        assert_eq!(run(&s(&["explore", "q\x1b]52;c;secret"])), 2);
        assert_eq!(run(&s(&["slice", "src/a.rs\x1b[31m"])), 2);
        assert_eq!(run(&s(&["session-opt-in", "s\x1b[31m", "on"])), 2);
        assert_eq!(run(&s(&["session-opt-in", &"x".repeat(257), "on"])), 2);
        assert_eq!(run(&s(&["project-auto", "/tmp/a\x07", "on"])), 2);
        assert_eq!(run(&s(&["status", "--workspace", "/tmp/a\x1b"])), 2);
        assert_eq!(run(&s(&["explore", "ok", "--budget", "abc"])), 2);
        assert_eq!(run(&s(&["impact", "sym", "--depth", "-1"])), 2);
        assert_eq!(run(&s(&["trace", "a", "b", "--max-hops", "abc"])), 2);
        assert_eq!(run(&s(&["serve", "--bogus"])), 2);
        assert_eq!(run(&s(&["serve", "unexpected"])), 2);
        assert_eq!(run(&s(&["enable", "--wire=yes"])), 2);
        assert_eq!(run(&s(&["status", "--rebuild=yes"])), 2);
    }
}
