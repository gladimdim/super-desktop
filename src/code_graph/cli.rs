//! CLI entry point for `super-desktop code-mcp ...` (alias: `code-graph`).
use super::mcp;
use super::queries::{
    query_diff_context, query_explore_with, query_impact, query_outline, query_search,
    query_slice_with, query_status_data, query_trace, ExploreMode, ExploreOptions, SearchOptions,
    DEFAULT_MAX_TOKENS,
};
use super::redact;
use super::settings;
use super::telemetry;
use super::SUPPORTED_LANGUAGES;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: super-desktop code-mcp <command> [options]   (alias: code-graph)

  serve [--session ID] [--workspace PATH]
                                      run the standalone Super Desktop Code MCP stdio server
  status [--workspace PATH] [--rebuild] [--json]
                                      inspect index status, sync counts and languages
  config [--json]                     show Super Desktop Code MCP settings, harness wiring and MCP config
  stats [--days N|all] [--json]       show daily savings history, API value estimates, projects and sessions
  sessions [--json]                   list tracked harness sessions and badge colors
  enable [--wire] [--json]            enable Super Desktop Code MCP globally (optionally wire harnesses)
  disable [--json]                    disable Super Desktop Code MCP globally
  wire [--json]                       wire Super Desktop Code MCP into installed harnesses
  init-project [PATH] [--workspace PATH] [--json]
                                      inject Super Desktop Code MCP instructions into a project
  project-auto PATH on|off [--json]   toggle per-project Auto-ON
  session-opt-in SESSION on|off [--workspace PATH] [--harness NAME] [--json]
                                      toggle per-session opt-in override
  explore QUERY [--workspace PATH] [--mode full|outline] [--budget N] [--max-tokens N] [--path P] [--repo R] [--kind K] [--session ID] [--json]
                                      search symbols and return ranked source slices or compact outline
  search PATTERN [--workspace PATH] [--path P] [--repo R] [--context N] [--expand] [--literal] [--ignore-case] [--max-matches N] [--max-tokens N] [--session ID] [--json]
                                      regex/literal body search grouped by enclosing symbol (replaces rg/grep)
  slice TARGET... [--workspace PATH] [--max-lines N] [--context N] [--max-tokens N] [--session ID] [--json]
                                      return exact numbered source slices
  outline FILE [--workspace PATH] [--max-symbols N] [--session ID] [--json]
                                      list symbols, lines, signatures and refs of one file
  impact SYMBOL [--workspace PATH] [--depth N] [--limit N] [--session ID] [--json]
                                      show multi-hop callers and consumers
  trace SOURCE TARGET [--workspace PATH] [--max-hops N] [--session ID] [--json]
                                      find shortest call/import/scene path
  diff-context [--workspace PATH] [--base REF] [--staged] [--max-tokens N] [--session ID] [--json]
                                      show modified symbols from git diff plus direct callers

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
            "usage: super-desktop code-mcp {}\n{}",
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

fn rollup_json(r: &telemetry::WindowRollup) -> Value {
    json!({
        "queries": r.queries,
        "errors": r.errors,
        "tokensSaved": r.tokens_saved,
        "returnedTokens": r.returned_tokens,
        "avoidedTokens": r.avoided_tokens,
        "reductionPct": r.reduction_pct,
        "estUsdSaved": r.est_usd_saved,
        "compressionRatio": r.compression_ratio,
        "contextWindowsSaved": r.context_windows_saved,
        "avgLatencyMs": r.avg_latency_ms,
        "maxLatencyMs": r.max_latency_ms,
        "fastQueries": r.fast_queries,
        "fastPct": r.fast_pct,
        "cacheHits": r.cache_hits,
        "activeDays": r.active_days
    })
}

fn peak_day_json(p: &Option<telemetry::PeakDayInfo>) -> Value {
    match p {
        Some(pk) => json!({
            "day": pk.day,
            "shortDay": pk.short_day,
            "queries": pk.queries,
            "tokensSaved": pk.tokens_saved,
            "estUsdSaved": pk.est_usd_saved
        }),
        None => Value::Null,
    }
}

fn repo_graph_json(info: Option<&telemetry::RepoGraphInfo>) -> Value {
    match info {
        Some(g) => json!({
            "autoEnabled": g.auto_enabled,
            "indexed": g.indexed,
            "files": g.files,
            "lines": g.lines,
            "sourceBytes": g.source_bytes,
            "symbols": g.symbols,
            "edges": g.edges,
            "indexDbBytes": g.index_db_bytes,
            "topExtensions": g.top_extensions.iter().take(6).map(|e| json!({
                "ext": e.ext,
                "files": e.files,
                "lines": e.lines
            })).collect::<Vec<_>>(),
            "topSymbolKinds": g.top_symbol_kinds.iter().take(6).map(|k| json!({
                "kind": k.kind,
                "count": k.count
            })).collect::<Vec<_>>()
        }),
        None => json!({
            "autoEnabled": false,
            "indexed": false,
            "files": 0,
            "lines": 0,
            "sourceBytes": 0,
            "symbols": 0,
            "edges": 0,
            "indexDbBytes": 0,
            "topExtensions": [],
            "topSymbolKinds": []
        }),
    }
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
                println!("{help}\n\nAll commands: super-desktop code-mcp help");
                return 0;
            }
        }
        println!("{USAGE}");
        return 0;
    }

    if rest.iter().any(|a| a == "--help" || a == "-h") {
        let lookup = if sub == "graph" { "status" } else { sub };
        match command_help(lookup) {
            Some(help) => println!("{help}\n\nAll commands: super-desktop code-mcp help"),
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
            settings::remove_global_rules();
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
            let f = match Flags::parse(rest, &["days"], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            let explicit_days = match f.get("days") {
                None => None,
                Some(raw) if raw.eq_ignore_ascii_case("all") => Some(None),
                Some(raw) => match raw.parse::<usize>() {
                    Ok(n) if (1..=3650).contains(&n) => Some(Some(n)),
                    _ => {
                        return emit_error(
                            f.json,
                            2,
                            &format!("--days needs an integer in 1..=3650 or 'all', got {raw:?}"),
                        )
                    }
                },
            };
            let cfg = match load_settings_checked() {
                Ok(c) => c,
                Err(e) => return emit_error(f.json, 1, &e),
            };
            let window_days = explicit_days.unwrap_or(Some(30));
            let snap = telemetry::analytics_snapshot(&cfg, window_days);
            let ext = telemetry::extended_analytics(&cfg, window_days);
            let sessions = telemetry::all_sessions();

            // When --days is omitted, keep legacy all-time totals/projects for backward compatibility.
            let use_all_time_totals = explicit_days.is_none();
            let (tot_q, tot_saved, tot_ret, tot_avoided, tot_last) = if use_all_time_totals {
                let tot = telemetry::total_stats();
                (
                    tot.queries,
                    tot.tokens_saved,
                    tot.returned_tokens,
                    tot.avoided_tokens,
                    tot.last_query_at,
                )
            } else {
                (
                    snap.total_queries,
                    snap.total_tokens_saved,
                    snap.total_returned_tokens,
                    snap.total_avoided_tokens,
                    0,
                )
            };
            let total_pct = telemetry::reduction_pct(tot_saved, tot_avoided);
            let est_usd = snap.total_est_usd_saved;
            let ctx_win = telemetry::context_windows_saved(tot_saved);
            let ratio = telemetry::compression_ratio(tot_avoided, tot_ret);

            let proj_json: Vec<Value> = if use_all_time_totals {
                let mut projects: Vec<(String, telemetry::ProjectStats)> =
                    telemetry::all_project_stats().into_iter().collect();
                projects.sort_by(|a, b| {
                    b.1.tokens_saved
                        .cmp(&a.1.tokens_saved)
                        .then_with(|| b.1.queries.cmp(&a.1.queries))
                        .then_with(|| a.0.cmp(&b.0))
                });
                let period_usd: BTreeMap<&str, f64> = snap
                    .by_project
                    .iter()
                    .map(|p| (p.project_dir.as_str(), p.est_usd_saved))
                    .collect();
                projects
                    .iter()
                    .map(|(dir, st)| {
                        let canon = settings::canonical_dir(dir);
                        let ginfo = ext.graph_inventory.by_repo.get(&canon);
                        let pextra = ext.project_extras.get(dir.as_str()).or_else(|| ext.project_extras.get(&canon));
                        json!({
                            "projectDir": dir,
                            "queries": st.queries,
                            "tokensSaved": st.tokens_saved,
                            "returnedTokens": st.returned_tokens,
                            "avoidedTokens": st.avoided_tokens,
                            "reductionPct": telemetry::reduction_pct(st.tokens_saved, st.avoided_tokens),
                            "estUsdSaved": period_usd.get(dir.as_str()).copied().unwrap_or(0.0),
                            "lastQueryAt": st.last_query_at,
                            "avgLatencyMs": pextra.and_then(|e| e.avg_latency_ms()),
                            "cacheHits": pextra.map(|e| e.cache_hits).unwrap_or(0),
                            "graph": repo_graph_json(ginfo)
                        })
                    })
                    .collect()
            } else {
                snap.by_project
                    .iter()
                    .map(|st| {
                        let canon = settings::canonical_dir(&st.project_dir);
                        let ginfo = ext.graph_inventory.by_repo.get(&canon);
                        let pextra = ext
                            .project_extras
                            .get(st.project_dir.as_str())
                            .or_else(|| ext.project_extras.get(&canon));
                        json!({
                            "projectDir": st.project_dir,
                            "queries": st.queries,
                            "errors": st.errors,
                            "tokensSaved": st.tokens_saved,
                            "returnedTokens": st.returned_tokens,
                            "avoidedTokens": st.avoided_tokens,
                            "reductionPct": telemetry::reduction_pct(st.tokens_saved, st.avoided_tokens),
                            "estUsdSaved": st.est_usd_saved,
                            "lastDay": st.last_day,
                            "avgLatencyMs": pextra.and_then(|e| e.avg_latency_ms()),
                            "cacheHits": pextra.map(|e| e.cache_hits).unwrap_or(0),
                            "graph": repo_graph_json(ginfo)
                        })
                    })
                    .collect()
            };

            if f.json {
                let daily_json: Vec<Value> = snap
                    .daily
                    .iter()
                    .map(|d| {
                        let dex = ext.daily_extras.get(&d.day);
                        json!({
                            "day": d.day,
                            "shortDay": telemetry::format_short_day(&d.day),
                            "queries": d.queries,
                            "errors": d.errors,
                            "tokensSaved": d.tokens_saved,
                            "returnedTokens": d.returned_tokens,
                            "avoidedTokens": d.avoided_tokens,
                            "reductionPct": telemetry::reduction_pct(d.tokens_saved, d.avoided_tokens),
                            "estUsdSaved": d.est_usd_saved,
                            "avgLatencyMs": dex.and_then(|e| e.avg_latency_ms()),
                            "maxLatencyMs": dex.map(|e| e.max_latency_ms).unwrap_or(0),
                            "fastQueries": dex.map(|e| e.fast_queries).unwrap_or(0),
                            "cacheHits": dex.map(|e| e.cache_hits).unwrap_or(0),
                            "byHarness": d.by_harness
                        })
                    })
                    .collect();
                let win_saved_denom = snap.total_tokens_saved.max(1);
                let harness_json: Vec<Value> = snap
                    .by_harness
                    .iter()
                    .map(|h| {
                        let hex = ext.harness_extras.get(&h.harness);
                        let fast_q = hex.map(|e| e.fast_queries).unwrap_or(0);
                        let fast_pct = (fast_q * 100).checked_div(h.queries).map(|p| p.min(100)).unwrap_or(0);
                        let share_pct = ((h.tokens_saved * 100) / win_saved_denom).min(100);
                        json!({
                            "harness": h.harness,
                            "queries": h.queries,
                            "errors": h.errors,
                            "tokensSaved": h.tokens_saved,
                            "returnedTokens": h.returned_tokens,
                            "avoidedTokens": h.avoided_tokens,
                            "reductionPct": telemetry::reduction_pct(h.tokens_saved, h.avoided_tokens),
                            "sharePct": share_pct,
                            "rateUsdPerMillion": h.rate_usd_per_1m,
                            "estUsdSaved": h.est_usd_saved,
                            "avgLatencyMs": h.avg_latency_ms(),
                            "maxLatencyMs": hex.map(|e| e.max_latency_ms).unwrap_or(0),
                            "fastQueries": fast_q,
                            "fastPct": fast_pct,
                            "cacheHits": hex.map(|e| e.cache_hits).unwrap_or(0)
                        })
                    })
                    .collect();
                let tool_json: Vec<Value> = snap
                    .by_tool
                    .iter()
                    .map(|t| {
                        let tex = ext.tool_extras.get(&t.tool_name);
                        let fast_q = tex.map(|e| e.fast_queries).unwrap_or(0);
                        let fast_pct = (fast_q * 100).checked_div(t.queries).map(|p| p.min(100)).unwrap_or(0);
                        let share_pct = ((t.tokens_saved * 100) / win_saved_denom).min(100);
                        json!({
                            "tool": t.tool_name,
                            "queries": t.queries,
                            "errors": t.errors,
                            "tokensSaved": t.tokens_saved,
                            "returnedTokens": t.returned_tokens,
                            "avoidedTokens": t.avoided_tokens,
                            "reductionPct": telemetry::reduction_pct(t.tokens_saved, t.avoided_tokens),
                            "sharePct": share_pct,
                            "avgLatencyMs": t.avg_latency_ms(),
                            "maxLatencyMs": tex.map(|e| e.max_latency_ms).unwrap_or(0),
                            "fastQueries": fast_q,
                            "fastPct": fast_pct,
                            "cacheHits": tex.map(|e| e.cache_hits).unwrap_or(0)
                        })
                    })
                    .collect();
                let sess_json: Vec<Value> =
                    sessions.iter().map(|s| session_json(s, cfg.enabled)).collect();
                let (mut green_n, mut yellow_n, mut red_n, mut opted_in_n) = (0usize, 0usize, 0usize, 0usize);
                for s in &sessions {
                    if s.opted_in {
                        opted_in_n += 1;
                    }
                    match s.color(cfg.enabled) {
                        telemetry::BadgeColor::Green => green_n += 1,
                        telemetry::BadgeColor::Yellow => yellow_n += 1,
                        telemetry::BadgeColor::Red => red_n += 1,
                    }
                }
                let hourly_json: Vec<Value> = ext
                    .hourly
                    .iter()
                    .map(|hb| {
                        json!({
                            "hour": hb.hour,
                            "queries": hb.queries,
                            "errors": hb.errors,
                            "tokensSaved": hb.tokens_saved,
                            "todayQueries": hb.today_queries,
                            "todayTokensSaved": hb.today_tokens_saved
                        })
                    })
                    .collect();
                let prev_json = match &ext.prev_period {
                    Some(p) => json!({
                        "queries": p.prev_queries,
                        "tokensSaved": p.prev_tokens_saved,
                        "estUsdSaved": p.prev_est_usd_saved,
                        "tokensDeltaPct": p.tokens_delta_pct,
                        "queriesDeltaPct": p.queries_delta_pct
                    }),
                    None => Value::Null,
                };
                let wire_summary: Vec<Value> = settings::detect_harness_wiring(&settings::executable())
                    .into_iter()
                    .map(|w| {
                        json!({
                            "id": w.id,
                            "label": w.label,
                            "installed": w.config_exists,
                            "wired": w.wired_to_sd || w.wired_other,
                            "wiredToSuperDesktop": w.wired_to_sd
                        })
                    })
                    .collect();
                let ginv = &ext.graph_inventory;
                let graph_inv_json = json!({
                    "trackedRepos": ginv.tracked_repos,
                    "indexedRepos": ginv.indexed_repos,
                    "autoEnabledRepos": ginv.auto_enabled_repos,
                    "totalFiles": ginv.total_files,
                    "totalLines": ginv.total_lines,
                    "totalSourceBytes": ginv.total_source_bytes,
                    "totalSymbols": ginv.total_symbols,
                    "totalEdges": ginv.total_edges,
                    "totalIndexBytes": ginv.total_index_bytes,
                    "byExtension": ginv.by_extension.iter().map(|e| json!({
                        "ext": e.ext,
                        "files": e.files,
                        "lines": e.lines
                    })).collect::<Vec<_>>(),
                    "bySymbolKind": ginv.by_symbol_kind.iter().map(|k| json!({
                        "kind": k.kind,
                        "count": k.count
                    })).collect::<Vec<_>>()
                });
                print_json(&json!({
                    "ok": true,
                    "enabled": cfg.enabled,
                    "todayDay": telemetry::today_local_day(),
                    "windowDays": window_days,
                    "totals": {
                        "queries": tot_q,
                        "errors": snap.total_errors,
                        "tokensSaved": tot_saved,
                        "returnedTokens": tot_ret,
                        "avoidedTokens": tot_avoided,
                        "reductionPct": total_pct,
                        "estUsdSaved": est_usd,
                        "contextWindowsSaved": ctx_win,
                        "compressionRatio": ratio,
                        "avgLatencyMs": snap.avg_latency_ms,
                        "maxLatencyMs": ext.window.max_latency_ms,
                        "fastQueries": ext.window.fast_queries,
                        "fastPct": ext.window.fast_pct,
                        "cacheHits": ext.window.cache_hits,
                        "activeDays": snap.active_days,
                        "lastQueryAt": tot_last
                    },
                    "today": rollup_json(&ext.windows.today),
                    "windows": {
                        "today": rollup_json(&ext.windows.today),
                        "days7": rollup_json(&ext.windows.days_7),
                        "days30": rollup_json(&ext.windows.days_30),
                        "allTime": rollup_json(&ext.windows.all_time)
                    },
                    "prevPeriod": prev_json,
                    "peakDay": peak_day_json(&ext.window_peak),
                    "allTimePeakDay": peak_day_json(&ext.all_time_peak),
                    "streaks": {
                        "currentDays": ext.streaks.current_days,
                        "longestDays": ext.streaks.longest_days,
                        "totalActiveDays": ext.streaks.total_active_days,
                        "activeToday": ext.streaks.active_today,
                        "firstActiveDay": ext.streaks.first_active_day,
                        "lastActiveDay": ext.streaks.last_active_day
                    },
                    "hourly": hourly_json,
                    "daily": daily_json,
                    "byHarness": harness_json,
                    "byTool": tool_json,
                    "projects": proj_json,
                    "graphInventory": graph_inv_json,
                    "harnessesWired": wire_summary,
                    "sessionCounts": {
                        "total": sessions.len(),
                        "optedIn": opted_in_n,
                        "green": green_n,
                        "yellow": yellow_n,
                        "red": red_n
                    },
                    "sessions": sess_json
                }));
            } else {
                let lat_str = snap
                    .avg_latency_ms
                    .map(|ms| format!(", avg {ms:.1} ms"))
                    .unwrap_or_default();
                let win_label = match window_days {
                    Some(n) => format!("last {n}d"),
                    None => "all time".to_string(),
                };
                println!(
                    "Super Desktop Code MCP Totals ({win_label}): {} queries, ~{} tokens saved ({}% reduction, {:.1}× less context, ~{:.1}× 200k windows, ~{} est. API value{lat_str})",
                    tot_q,
                    telemetry::format_tokens(tot_saved),
                    total_pct,
                    ratio,
                    ctx_win,
                    telemetry::format_usd(est_usd)
                );
                if !snap.by_harness.is_empty() {
                    println!("By harness ({win_label}):");
                    for h in &snap.by_harness {
                        println!(
                            "  {:<12}: {} queries, ~{} saved ({}%), ${:.2}/1M -> ~{}",
                            h.harness,
                            h.queries,
                            telemetry::format_tokens(h.tokens_saved),
                            telemetry::reduction_pct(h.tokens_saved, h.avoided_tokens),
                            h.rate_usd_per_1m,
                            telemetry::format_usd(h.est_usd_saved)
                        );
                    }
                }
                if !snap.by_tool.is_empty() {
                    println!("By tool ({win_label}):");
                    for t in &snap.by_tool {
                        let tlat = t
                            .avg_latency_ms()
                            .map(|ms| format!(", {ms:.1} ms"))
                            .unwrap_or_default();
                        println!(
                            "  {:<14}: {} queries, ~{} saved{tlat}",
                            t.tool_name,
                            t.queries,
                            telemetry::format_tokens(t.tokens_saved)
                        );
                    }
                }
                let active_days: Vec<&telemetry::DailyPoint> =
                    snap.daily.iter().filter(|d| d.queries > 0 || d.tokens_saved > 0).collect();
                if !active_days.is_empty() {
                    let peak = active_days.iter().map(|d| d.tokens_saved).max().unwrap_or(1).max(1);
                    println!("Daily ({win_label}):");
                    for d in active_days.iter().rev().take(14) {
                        let bars = ((d.tokens_saved as f64 / peak as f64) * 16.0).round() as usize;
                        let bar = "█".repeat(bars.max(usize::from(d.tokens_saved > 0)));
                        println!(
                            "  {}  {:<16}  ~{:<6}  {}q  ~{}",
                            d.day,
                            bar,
                            telemetry::format_tokens(d.tokens_saved),
                            d.queries,
                            telemetry::format_usd(d.est_usd_saved)
                        );
                    }
                }
                if !snap.by_project.is_empty() {
                    println!("Projects ({win_label}):");
                    for st in &snap.by_project {
                        println!(
                            "  {}: {} queries, ~{} tokens saved ({}%, ~{})",
                            st.project_dir,
                            st.queries,
                            telemetry::format_tokens(st.tokens_saved),
                            telemetry::reduction_pct(st.tokens_saved, st.avoided_tokens),
                            telemetry::format_usd(st.est_usd_saved)
                        );
                    }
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
            let f = match Flags::parse(
                rest,
                &["workspace", "session", "budget", "max-tokens", "mode", "path", "repo", "kind"],
                &[],
            ) {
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
            let mode = match f.get("mode") {
                Some(m) => match ExploreMode::parse(m) {
                    Ok(v) => v,
                    Err(e) => return emit_error(f.json, 2, e),
                },
                None => ExploreMode::Full,
            };
            let budget = match f.usize_opt("budget") {
                Ok(v) => v.unwrap_or(160).clamp(20, 600),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let max_tokens = match f.usize_opt("max-tokens") {
                Ok(v) => v.unwrap_or(DEFAULT_MAX_TOKENS).clamp(200, 16_000),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let ws = f.workspace();
            let ws_str = workspace_key(ws.as_deref());
            let session = f.get("session").unwrap_or("");
            let opts = ExploreOptions {
                budget_lines: budget,
                max_tokens,
                mode,
                path_filter: f.get("path"),
                repo_filter: f.get("repo"),
                kind_filter: f.get("kind"),
            };
            let started = std::time::Instant::now();
            match query_explore_with(&q, &opts, ws.as_deref(), None) {
                Ok(r) => {
                    telemetry::record_query_with_meta(
                        session,
                        "cli",
                        &ws_str,
                        "code_explore",
                        r.returned_bytes,
                        r.avoided_bytes,
                        started.elapsed().as_millis() as u64,
                        r.cache_hits,
                        None,
                    );
                    if f.json {
                        print_json(&json!({
                            "ok": true,
                            "query": q,
                            "mode": match mode { ExploreMode::Full => "full", ExploreMode::Outline => "outline" },
                            "maxTokens": max_tokens,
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
        "search" => {
            let f = match Flags::parse(
                rest,
                &["workspace", "session", "path", "repo", "context", "max-matches", "max-tokens"],
                &["expand", "literal", "ignore-case"],
            ) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            let pattern = f.positional.join(" ");
            if pattern.trim().is_empty() {
                return emit_error(f.json, 2, "Usage: super-desktop code-graph search PATTERN");
            }
            if pattern.chars().any(char::is_control) {
                return emit_error(f.json, 2, "pattern must not contain control characters");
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
            let context_lines = match f.usize_opt("context") {
                Ok(v) => v.unwrap_or(0).min(5),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let max_matches = match f.usize_opt("max-matches") {
                Ok(v) => v.unwrap_or(40).clamp(1, 200),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let max_tokens = match f.usize_opt("max-tokens") {
                Ok(v) => v.unwrap_or(DEFAULT_MAX_TOKENS).clamp(200, 16_000),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let ws = f.workspace();
            let ws_str = workspace_key(ws.as_deref());
            let session = f.get("session").unwrap_or("");
            let opts = SearchOptions {
                path_filter: f.get("path"),
                repo_filter: f.get("repo"),
                literal: f.has("literal"),
                ignore_case: f.has("ignore-case"),
                context_lines,
                expand: f.has("expand"),
                max_matches,
                max_tokens,
            };
            let started = std::time::Instant::now();
            match query_search(&pattern, &opts, ws.as_deref(), None) {
                Ok(r) => {
                    telemetry::record_query_with_meta(
                        session,
                        "cli",
                        &ws_str,
                        "code_search",
                        r.returned_bytes,
                        r.avoided_bytes,
                        started.elapsed().as_millis() as u64,
                        r.cache_hits,
                        None,
                    );
                    if f.json {
                        print_json(&json!({
                            "ok": true,
                            "pattern": pattern,
                            "maxTokens": max_tokens,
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
            let f = match Flags::parse(
                rest,
                &["workspace", "session", "max-lines", "context", "max-tokens"],
                &[],
            ) {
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
            let max_tokens = match f.usize_opt("max-tokens") {
                Ok(v) => v.unwrap_or(DEFAULT_MAX_TOKENS).clamp(200, 16_000),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let ws = f.workspace();
            let ws_str = workspace_key(ws.as_deref());
            let session = f.get("session").unwrap_or("");
            let started = std::time::Instant::now();
            match query_slice_with(&f.positional, max_lines, context, max_tokens, ws.as_deref(), None) {
                Ok(r) => {
                    telemetry::record_query_detailed(
                        session,
                        "cli",
                        &ws_str,
                        "code_slice",
                        r.returned_bytes,
                        r.avoided_bytes,
                        started.elapsed().as_millis() as u64,
                        None,
                    );
                    if f.json {
                        print_json(&json!({
                            "ok": true,
                            "targets": f.positional,
                            "maxTokens": max_tokens,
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
        "outline" => {
            let f = match Flags::parse(rest, &["workspace", "session", "max-symbols"], &[]) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
            let Some(file) = f.positional.first().map(String::as_str).filter(|s| !s.trim().is_empty()) else {
                return emit_error(f.json, 2, "Usage: super-desktop code-graph outline FILE");
            };
            if file.chars().any(char::is_control) {
                return emit_error(f.json, 2, "file must not contain control characters");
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
            let max_symbols = match f.usize_opt("max-symbols") {
                Ok(v) => v.unwrap_or(120).clamp(5, 250),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let ws = f.workspace();
            let ws_str = workspace_key(ws.as_deref());
            let session = f.get("session").unwrap_or("");
            let started = std::time::Instant::now();
            match query_outline(file, max_symbols, ws.as_deref()) {
                Ok(r) => {
                    telemetry::record_query_detailed(
                        session,
                        "cli",
                        &ws_str,
                        "code_outline",
                        r.returned_bytes,
                        r.avoided_bytes,
                        started.elapsed().as_millis() as u64,
                        None,
                    );
                    if f.json {
                        print_json(&json!({
                            "ok": true,
                            "file": file,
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
        "diff-context" => {
            let f = match Flags::parse(
                rest,
                &["workspace", "session", "base", "max-tokens"],
                &["staged"],
            ) {
                Ok(f) => f,
                Err(e) => return emit_error(json_hint, 2, &e),
            };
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
            let base = f.get("base");
            if let Some(b) = base {
                if b.trim().is_empty() || b.trim().starts_with('-') || b.chars().any(char::is_control) {
                    return emit_error(f.json, 2, "invalid --base ref");
                }
            }
            let staged = f.has("staged");
            let max_tokens = match f.usize_opt("max-tokens") {
                Ok(v) => v.unwrap_or(DEFAULT_MAX_TOKENS).clamp(200, 16_000),
                Err(e) => return emit_error(f.json, 2, &e),
            };
            let ws = f.workspace();
            let ws_str = workspace_key(ws.as_deref());
            let session = f.get("session").unwrap_or("");
            let started = std::time::Instant::now();
            match query_diff_context(base, staged, max_tokens, ws.as_deref()) {
                Ok(r) => {
                    telemetry::record_query_detailed(
                        session,
                        "cli",
                        &ws_str,
                        "code_diff_context",
                        r.returned_bytes,
                        r.avoided_bytes,
                        started.elapsed().as_millis() as u64,
                        None,
                    );
                    if f.json {
                        print_json(&json!({
                            "ok": true,
                            "staged": staged,
                            "base": base,
                            "maxTokens": max_tokens,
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
            let started = std::time::Instant::now();
            match query_impact(sym, depth, limit, ws.as_deref()) {
                Ok(r) => {
                    telemetry::record_query_detailed(
                        session,
                        "cli",
                        &ws_str,
                        "code_impact",
                        r.returned_bytes,
                        r.avoided_bytes,
                        started.elapsed().as_millis() as u64,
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
            let started = std::time::Instant::now();
            match query_trace(src, dst, max_hops, ws.as_deref()) {
                Ok(r) => {
                    telemetry::record_query_detailed(
                        session,
                        "cli",
                        &ws_str,
                        "code_trace",
                        r.returned_bytes,
                        r.avoided_bytes,
                        started.elapsed().as_millis() as u64,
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
                        println!("{}", redact::sanitize_output(&r.text));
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
        assert!(parse_toggle("on").unwrap());
        assert!(parse_toggle("TRUE").unwrap());
        assert!(parse_toggle("1").unwrap());
        assert!(!parse_toggle("off").unwrap());
        assert!(!parse_toggle("False").unwrap());
        assert!(!parse_toggle("0").unwrap());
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
