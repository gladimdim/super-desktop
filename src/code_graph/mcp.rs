//! Stdio JSON-RPC MCP server for the native Rust Code Graph engine.
//! Supports both `Content-Length` and JSONL framing, per-terminal opt-in gating, and token tracking.
use super::queries::{
    query_diff_context, query_explore_with, query_impact, query_outline, query_search,
    query_slice_with, query_status, query_trace, ExploreMode, ExploreOptions, SearchOptions,
    SessionSliceCache, DEFAULT_MAX_TOKENS,
};
use super::settings;
use super::telemetry;
use super::SUPPORTED_LANGUAGES;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const DEFAULT_PROTOCOL: &str = "2025-03-26";
const MAX_CONTENT_LENGTH: usize = 4 * 1024 * 1024;

fn read_only_annotations() -> Value {
    json!({
        "readOnlyHint": true,
        "destructiveHint": false,
        "idempotentHint": true,
        "openWorldHint": false
    })
}

pub fn tools_list() -> Value {
    let ann = read_only_annotations();
    json!([
        {
            "name": "code_explore",
            "description": "FTS5 code search returning ranked slices (AND->OR, path hints, dedup, token cap).",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "query": { "type": "string", "description": "Keywords, symbol, path, or /api/v route." },
                    "mode": { "type": "string", "enum": ["full", "outline"], "description": "full (default) or compact outline." },
                    "budget_lines": { "type": "integer", "description": "Max lines (default 160)." },
                    "max_tokens": { "type": "integer", "description": "Max tokens (default 2500)." },
                    "path": { "type": "string", "description": "Optional path substring filter." },
                    "repo": { "type": "string", "description": "Optional repo name filter." },
                    "kind": { "type": "string", "description": "Optional symbol kind filter." },
                    "workspace": { "type": "string", "description": "Optional repo path." }
                },
                "required": ["query"]
            },
            "annotations": ann
        },
        {
            "name": "code_search",
            "description": "Regex/literal body search over indexed files, grouped by enclosing symbol (replaces rg/grep).",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "pattern": { "type": "string", "description": "Regex or literal pattern (e.g. foo|bar\\.baz)." },
                    "path": { "type": "string", "description": "Optional path filter (e.g. subdir/)." },
                    "repo": { "type": "string", "description": "Optional repo name filter." },
                    "literal": { "type": "boolean", "description": "Treat pattern as literal text." },
                    "ignore_case": { "type": "boolean", "description": "Case-insensitive match." },
                    "context_lines": { "type": "integer", "description": "Extra context lines (0–5)." },
                    "expand": { "type": "boolean", "description": "Return full enclosing symbol slices." },
                    "max_matches": { "type": "integer", "description": "Max hits (default 40)." },
                    "max_tokens": { "type": "integer", "description": "Max tokens (default 2500)." },
                    "workspace": { "type": "string", "description": "Optional repo path." }
                },
                "required": ["pattern"]
            },
            "annotations": ann
        },
        {
            "name": "code_slice",
            "description": "Exact numbered slices for symbols, Type::method, file:L1-L2, or routes.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "targets": { "type": "array", "items": { "type": "string" }, "description": "Slice specs." },
                    "max_lines": { "type": "integer", "description": "Max lines/target (default 220)." },
                    "context_lines": { "type": "integer", "description": "Extra lines around slice." },
                    "max_tokens": { "type": "integer", "description": "Max tokens (default 2500)." },
                    "workspace": { "type": "string", "description": "Optional repo path." }
                },
                "required": ["targets"]
            },
            "annotations": ann
        },
        {
            "name": "code_outline",
            "description": "Symbol map (names, lines, signatures, refs) of one file before reading.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "file": { "type": "string", "description": "Relative path or filename." },
                    "max_symbols": { "type": "integer", "description": "Max symbols (default 120)." },
                    "workspace": { "type": "string", "description": "Optional repo path." }
                },
                "required": ["file"]
            },
            "annotations": ann
        },
        {
            "name": "code_impact",
            "description": "Multi-hop callers, scene links, includes, and route consumers.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "symbol": { "type": "string", "description": "Symbol, file, class, or route." },
                    "depth": { "type": "integer", "description": "Hop depth (default 2, max 4)." },
                    "limit": { "type": "integer", "description": "Max hits/hop (default 25)." },
                    "workspace": { "type": "string", "description": "Optional repo path." }
                },
                "required": ["symbol"]
            },
            "annotations": ann
        },
        {
            "name": "code_trace",
            "description": "Shortest call/import/include path between two symbols, files, or routes.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "source": { "type": "string", "description": "Start symbol, file, or route." },
                    "target": { "type": "string", "description": "End symbol, file, or route." },
                    "max_hops": { "type": "integer", "description": "Max hops (default 5)." },
                    "workspace": { "type": "string", "description": "Optional repo path." }
                },
                "required": ["source", "target"]
            },
            "annotations": ann
        },
        {
            "name": "code_diff_context",
            "description": "Modified symbols from git diff plus 1-hop callers in one compact call.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "base": { "type": "string", "description": "Optional git ref (default HEAD)." },
                    "staged": { "type": "boolean", "description": "Diff staged changes only." },
                    "max_tokens": { "type": "integer", "description": "Max tokens (default 2500)." },
                    "workspace": { "type": "string", "description": "Optional repo path." }
                }
            },
            "annotations": ann
        },
        {
            "name": "code_status",
            "description": "Index status, sync counts, DB size, and supported languages.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "workspace": { "type": "string", "description": "Optional repo path." },
                    "rebuild": { "type": "boolean", "description": "Force full rebuild." }
                }
            },
            "annotations": ann
        }
    ])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing {
    Jsonl,
    ContentLength,
}

fn read_message(reader: &mut impl BufRead) -> io::Result<Option<(Value, Framing)>> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed
            .to_ascii_lowercase()
            .strip_prefix("content-length:")
        {
            let len: usize = rest.trim().parse().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "Invalid Content-Length header")
            })?;
            if len > MAX_CONTENT_LENGTH {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Content-Length exceeds maximum message size",
                ));
            }
            loop {
                line.clear();
                let h = reader.read_line(&mut line)?;
                if h == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
            }
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body)?;
            let val = serde_json::from_slice(&body)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            return Ok(Some((val, Framing::ContentLength)));
        }
        let val = serde_json::from_str(trimmed)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        return Ok(Some((val, Framing::Jsonl)));
    }
}

fn write_message(writer: &mut impl Write, payload: &Value, framing: Framing) -> io::Result<()> {
    let bytes = serde_json::to_vec(payload)?;
    match framing {
        Framing::ContentLength => {
            write!(writer, "Content-Length: {}\r\n\r\n", bytes.len())?;
            writer.write_all(&bytes)?;
        }
        Framing::Jsonl => {
            writer.write_all(&bytes)?;
            writer.write_all(b"\n")?;
        }
    }
    writer.flush()
}

fn tool_text(text: String, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error
    })
}

pub fn handle_tool_call(
    name: &str,
    args: &Value,
    default_session: &str,
    default_harness: &str,
    default_workspace: Option<&str>,
) -> Value {
    let mut cache = SessionSliceCache::default();
    handle_tool_call_with_cache(
        name,
        args,
        default_session,
        default_harness,
        default_workspace,
        &mut cache,
    )
}

pub fn handle_tool_call_with_cache(
    name: &str,
    args: &Value,
    default_session: &str,
    default_harness: &str,
    default_workspace: Option<&str>,
    cache: &mut SessionSliceCache,
) -> Value {
    let cfg = settings::load().unwrap_or_default();
    if !cfg.enabled {
        return tool_text(
            "Super Desktop Code MCP is disabled in SUPER DESKTOP Settings → Super Desktop Code MCP. Turn it ON to enable code graph queries.".into(),
            true,
        );
    }

    let ws_str = args
        .get("workspace")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or(default_workspace)
        .map(String::from)
        .or_else(|| std::env::current_dir().ok().map(|p| p.to_string_lossy().into_owned()))
        .unwrap_or_else(|| ".".into());
    let ws_path = PathBuf::from(&ws_str);

    if !default_session.is_empty() && !telemetry::is_session_opted_in(default_session, &ws_str, &cfg) {
        return tool_text(
            "Super Desktop Code MCP is not enabled for this terminal window. Click the Super Desktop Code MCP badge (red dot) in the terminal card header or toggle it in Settings → Super Desktop Code MCP to opt in.".into(),
            true,
        );
    }

    // Validate required non-empty arguments before querying or recording telemetry.
    let started = std::time::Instant::now();
    let res = match name {
        "code_explore" => {
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            if query.trim().is_empty() {
                return tool_text("Argument 'query' must be a non-empty string.".into(), true);
            }
            let mode = match args.get("mode").and_then(Value::as_str) {
                Some(m) => match ExploreMode::parse(m) {
                    Ok(v) => v,
                    Err(e) => return tool_text(e.into(), true),
                },
                None => ExploreMode::Full,
            };
            let budget = args.get("budget_lines").and_then(Value::as_u64).unwrap_or(160) as usize;
            let max_tokens = args
                .get("max_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_MAX_TOKENS as u64) as usize;
            let opts = ExploreOptions {
                budget_lines: budget.clamp(20, 600),
                max_tokens: max_tokens.clamp(200, 16_000),
                mode,
                path_filter: args.get("path").and_then(Value::as_str),
                repo_filter: args.get("repo").and_then(Value::as_str),
                kind_filter: args.get("kind").and_then(Value::as_str),
            };
            query_explore_with(query, &opts, Some(&ws_path), Some(cache))
        }
        "code_search" => {
            let pattern = args.get("pattern").and_then(Value::as_str).unwrap_or("");
            if pattern.trim().is_empty() {
                return tool_text("Argument 'pattern' must be a non-empty string.".into(), true);
            }
            let opts = SearchOptions {
                path_filter: args.get("path").and_then(Value::as_str),
                repo_filter: args.get("repo").and_then(Value::as_str),
                literal: args.get("literal").and_then(Value::as_bool).unwrap_or(false),
                ignore_case: args.get("ignore_case").and_then(Value::as_bool).unwrap_or(false),
                context_lines: args.get("context_lines").and_then(Value::as_u64).unwrap_or(0) as usize,
                expand: args.get("expand").and_then(Value::as_bool).unwrap_or(false),
                max_matches: args.get("max_matches").and_then(Value::as_u64).unwrap_or(40) as usize,
                max_tokens: args
                    .get("max_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_MAX_TOKENS as u64) as usize,
            };
            query_search(pattern, &opts, Some(&ws_path), Some(cache))
        }
        "code_slice" => {
            let targets: Vec<String> = args
                .get("targets")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            if targets.is_empty() {
                return tool_text(
                    "Argument 'targets' must be a non-empty array of non-empty strings.".into(),
                    true,
                );
            }
            let max_lines = args.get("max_lines").and_then(Value::as_u64).unwrap_or(220) as usize;
            let ctx = args.get("context_lines").and_then(Value::as_u64).unwrap_or(0) as usize;
            let max_tokens = args
                .get("max_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_MAX_TOKENS as u64) as usize;
            query_slice_with(
                &targets,
                max_lines.clamp(10, 600),
                ctx.min(20),
                max_tokens.clamp(200, 16_000),
                Some(&ws_path),
                Some(cache),
            )
        }
        "code_outline" => {
            let file = args.get("file").and_then(Value::as_str).unwrap_or("");
            if file.trim().is_empty() {
                return tool_text("Argument 'file' must be a non-empty string.".into(), true);
            }
            let max_symbols = args.get("max_symbols").and_then(Value::as_u64).unwrap_or(120) as usize;
            query_outline(file, max_symbols.clamp(5, 250), Some(&ws_path))
        }
        "code_impact" => {
            let sym = args.get("symbol").and_then(Value::as_str).unwrap_or("");
            if sym.trim().is_empty() {
                return tool_text("Argument 'symbol' must be a non-empty string.".into(), true);
            }
            let depth = args.get("depth").and_then(Value::as_u64).unwrap_or(2) as usize;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(25) as usize;
            query_impact(sym, depth.clamp(1, 4), limit.clamp(5, 100), Some(&ws_path))
        }
        "code_trace" => {
            let src = args.get("source").and_then(Value::as_str).unwrap_or("");
            let dst = args.get("target").and_then(Value::as_str).unwrap_or("");
            if src.trim().is_empty() || dst.trim().is_empty() {
                return tool_text(
                    "Arguments 'source' and 'target' must be non-empty strings.".into(),
                    true,
                );
            }
            let hops = args.get("max_hops").and_then(Value::as_u64).unwrap_or(5) as usize;
            query_trace(src, dst, hops.clamp(1, 6), Some(&ws_path))
        }
        "code_diff_context" => {
            let base = args.get("base").and_then(Value::as_str);
            let staged = args.get("staged").and_then(Value::as_bool).unwrap_or(false);
            let max_tokens = args
                .get("max_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_MAX_TOKENS as u64) as usize;
            query_diff_context(base, staged, max_tokens.clamp(200, 16_000), Some(&ws_path))
        }
        "code_status" => {
            let rebuild = args.get("rebuild").and_then(Value::as_bool).unwrap_or(false);
            return match query_status(Some(&ws_path), rebuild) {
                Ok(text) => tool_text(format!("{text}\nLanguages: {SUPPORTED_LANGUAGES}"), false),
                Err(err) => tool_text(err, true),
            };
        }
        other => return tool_text(format!("Unknown tool: {other}"), true),
    };
    let latency_ms = started.elapsed().as_millis() as u64;

    match res {
        Ok(qr) => {
            telemetry::record_query_with_meta(
                default_session,
                default_harness,
                &ws_str,
                name,
                qr.returned_bytes,
                qr.avoided_bytes,
                latency_ms,
                qr.cache_hits,
                None,
            );
            tool_text(qr.text, false)
        }
        Err(err) => {
            telemetry::record_query_with_meta(
                default_session,
                default_harness,
                &ws_str,
                name,
                0,
                0,
                latency_ms,
                0,
                Some(&err),
            );
            tool_text(err, true)
        }
    }
}

fn tools_available_for(session: &str, workspace: Option<&str>) -> bool {
    let cfg = settings::load().unwrap_or_default();
    if !cfg.enabled {
        return false;
    }
    if session.is_empty() {
        return true;
    }
    let ws_str = workspace
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| std::env::current_dir().ok().map(|p| p.to_string_lossy().into_owned()))
        .unwrap_or_else(|| ".".into());
    telemetry::is_session_opted_in(session, &ws_str, &cfg)
}

fn file_stamp(path: Option<PathBuf>) -> Option<(u64, std::time::SystemTime)> {
    let p = path?;
    let meta = std::fs::metadata(p).ok()?;
    let mtime = meta.modified().ok()?;
    Some((meta.len(), mtime))
}

fn list_changed_notification() -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "notifications/tools/list_changed"
    })
}

pub fn run_stdio(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    session: &str,
    harness: &str,
    workspace: Option<&str>,
) -> i32 {
    let mut cache = SessionSliceCache::default();
    while let Ok(Some((msg, framing))) = read_message(reader) {
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        if id.is_none() || method == "notifications/initialized" {
            continue;
        }
        let id_val = id.unwrap();
        let resp = match method {
            "initialize" => {
                let proto = msg
                    .pointer("/params/protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or(DEFAULT_PROTOCOL);
                json!({
                    "jsonrpc": "2.0",
                    "id": id_val,
                    "result": {
                        "protocolVersion": proto,
                        "capabilities": { "tools": { "listChanged": true } },
                        "serverInfo": { "name": "super-desktop-code", "version": env!("CARGO_PKG_VERSION") }
                    }
                })
            }
            "ping" => json!({ "jsonrpc": "2.0", "id": id_val, "result": {} }),
            "tools/list" => {
                let tools = if tools_available_for(session, workspace) {
                    tools_list()
                } else {
                    json!([])
                };
                json!({ "jsonrpc": "2.0", "id": id_val, "result": { "tools": tools } })
            }
            "tools/call" => {
                let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
                let args = msg.pointer("/params/arguments").cloned().unwrap_or_else(|| json!({}));
                let result = handle_tool_call_with_cache(name, &args, session, harness, workspace, &mut cache);
                json!({ "jsonrpc": "2.0", "id": id_val, "result": result })
            }
            other => json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "error": { "code": -32601, "message": format!("Method not found: {other}") }
            }),
        };
        if write_message(writer, &resp, framing).is_err() {
            return 1;
        }
    }
    0
}

pub fn serve(session_override: Option<String>, workspace_override: Option<String>) -> i32 {
    use std::sync::{Arc, Condvar, Mutex};

    let session = session_override
        .or_else(|| std::env::var("SD_CODE_GRAPH_SESSION").ok())
        .unwrap_or_default();
    let harness = std::env::var("SD_CODE_GRAPH_HARNESS").unwrap_or_default();
    let workspace = workspace_override
        .or_else(|| std::env::var("SD_CODE_GRAPH_WORKSPACE").ok());

    let shared_state = Arc::new(Mutex::new((None::<Framing>, None::<bool>)));
    let stdout_lock = Arc::new(Mutex::new(()));
    let done = Arc::new((Mutex::new(false), Condvar::new()));

    let watcher = {
        let done = Arc::clone(&done);
        let shared_state = Arc::clone(&shared_state);
        let stdout_lock = Arc::clone(&stdout_lock);
        let sess = session.clone();
        let ws = workspace.clone();
        std::thread::Builder::new()
            .name("sd-cg-mcp-watch".into())
            .spawn(move || {
                let (lock, cvar) = &*done;
                let mut prev_cfg = file_stamp(settings::path().ok());
                let mut prev_tel = file_stamp(telemetry::telemetry_db_path().ok());
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                while !*guard {
                    let (next_guard, _) = cvar
                        .wait_timeout(guard, std::time::Duration::from_millis(1500))
                        .unwrap_or_else(|e| e.into_inner());
                    guard = next_guard;
                    if *guard {
                        break;
                    }
                    drop(guard);
                    let cur_cfg = file_stamp(settings::path().ok());
                    let cur_tel = file_stamp(telemetry::telemetry_db_path().ok());
                    if cur_cfg != prev_cfg || cur_tel != prev_tel {
                        prev_cfg = cur_cfg;
                        prev_tel = cur_tel;
                        let framing = {
                            let st = shared_state.lock().unwrap_or_else(|e| e.into_inner());
                            st.0
                        };
                        if let Some(framing) = framing {
                            let avail = tools_available_for(&sess, ws.as_deref());
                            let changed = {
                                let mut st = shared_state.lock().unwrap_or_else(|e| e.into_inner());
                                if st.1 == Some(avail) {
                                    false
                                } else {
                                    st.1 = Some(avail);
                                    true
                                }
                            };
                            if changed {
                                let _g = stdout_lock.lock().unwrap_or_else(|e| e.into_inner());
                                let stdout = io::stdout();
                                let mut w = stdout.lock();
                                if write_message(&mut w, &list_changed_notification(), framing)
                                    .is_err()
                                {
                                    return;
                                }
                            }
                        }
                    }
                    guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                }
            })
            .ok()
    };

    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut cache = SessionSliceCache::default();
    let mut code = 0;
    while let Ok(Some((msg, framing))) = read_message(&mut reader) {
        let id = msg.get("id").cloned();
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        if id.is_none() || method == "notifications/initialized" {
            continue;
        }
        let id_val = id.unwrap();
        let resp = match method {
            "initialize" => {
                let mut st = shared_state.lock().unwrap_or_else(|e| e.into_inner());
                st.0 = Some(framing);
                let proto = msg
                    .pointer("/params/protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or(DEFAULT_PROTOCOL);
                json!({
                    "jsonrpc": "2.0",
                    "id": id_val,
                    "result": {
                        "protocolVersion": proto,
                        "capabilities": { "tools": { "listChanged": true } },
                        "serverInfo": { "name": "super-desktop-code", "version": env!("CARGO_PKG_VERSION") }
                    }
                })
            }
            "ping" => json!({ "jsonrpc": "2.0", "id": id_val, "result": {} }),
            "tools/list" => {
                let avail = tools_available_for(&session, workspace.as_deref());
                {
                    let mut st = shared_state.lock().unwrap_or_else(|e| e.into_inner());
                    st.0 = Some(framing);
                    st.1 = Some(avail);
                }
                let tools = if avail { tools_list() } else { json!([]) };
                json!({ "jsonrpc": "2.0", "id": id_val, "result": { "tools": tools } })
            }
            "tools/call" => {
                let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
                let args = msg.pointer("/params/arguments").cloned().unwrap_or_else(|| json!({}));
                let result = handle_tool_call_with_cache(name, &args, &session, &harness, workspace.as_deref(), &mut cache);
                json!({ "jsonrpc": "2.0", "id": id_val, "result": result })
            }
            other => json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "error": { "code": -32601, "message": format!("Method not found: {other}") }
            }),
        };
        let write_ok = {
            let _g = stdout_lock.lock().unwrap_or_else(|e| e.into_inner());
            let stdout = io::stdout();
            let mut w = stdout.lock();
            write_message(&mut w, &resp, framing).is_ok()
        };
        if !write_ok {
            code = 1;
            break;
        }
    }
    {
        let (lock, cvar) = &*done;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        *guard = true;
        cvar.notify_all();
    }
    if let Some(h) = watcher {
        let _ = h.join();
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn frame_cl(msg: &Value) -> Vec<u8> {
        let bytes = serde_json::to_vec(msg).unwrap();
        let mut out = format!("Content-Length: {}\r\n\r\n", bytes.len()).into_bytes();
        out.extend_from_slice(&bytes);
        out
    }

    #[test]
    fn tools_list_exposes_eight_read_only_tools_with_annotations() {
        let tools = tools_list();
        let arr = tools.as_array().unwrap();
        assert_eq!(arr.len(), 8);
        let names: Vec<&str> = arr.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            vec![
                "code_explore",
                "code_search",
                "code_slice",
                "code_outline",
                "code_impact",
                "code_trace",
                "code_diff_context",
                "code_status"
            ]
        );
        for t in arr {
            assert_eq!(t["annotations"]["readOnlyHint"], true);
            assert_eq!(t["annotations"]["destructiveHint"], false);
            assert_eq!(t["annotations"]["idempotentHint"], true);
            assert_eq!(t["annotations"]["openWorldHint"], false);
        }
    }

    #[test]
    fn read_message_rejects_oversized_content_length() {
        let header = format!("Content-Length: {}\r\n\r\n", MAX_CONTENT_LENGTH + 1);
        let mut reader = Cursor::new(header.into_bytes());
        let err = read_message(&mut reader).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn run_stdio_supports_jsonl_and_content_length_and_unknown_method() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let msgs = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"ping"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":4,"method":"unknown/method"}),
        ];
        // JSONL
        let input: String = msgs.iter().map(|m| format!("{m}\n")).collect();
        let mut out = Vec::new();
        assert_eq!(run_stdio(&mut Cursor::new(input), &mut out, "", "test", None), 0);
        let replies: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(replies[1]["result"], json!({}));
        let expected_tools = if tools_available_for("", None) { 8 } else { 0 };
        assert_eq!(replies[2]["result"]["tools"].as_array().unwrap().len(), expected_tools);
        assert_eq!(replies[3]["error"]["code"], -32601);

        // Content-Length
        let mut cl_in = Vec::new();
        for m in &msgs[..3] {
            cl_in.extend_from_slice(&frame_cl(m));
        }
        let mut cl_out = Vec::new();
        assert_eq!(run_stdio(&mut Cursor::new(cl_in), &mut cl_out, "", "test", None), 0);
        let mut cl_reader = Cursor::new(cl_out);
        let (first, f1) = read_message(&mut cl_reader).unwrap().unwrap();
        assert!(matches!(f1, Framing::ContentLength));
        assert_eq!(first["id"], 1);
        let (second, _) = read_message(&mut cl_reader).unwrap().unwrap();
        assert_eq!(second["id"], 2);
    }

    #[test]
    fn list_changed_notification_frames_in_jsonl_and_content_length() {
        let notif = list_changed_notification();
        assert_eq!(notif["jsonrpc"], "2.0");
        assert_eq!(notif["method"], "notifications/tools/list_changed");

        let mut jsonl_buf = Vec::new();
        write_message(&mut jsonl_buf, &notif, Framing::Jsonl).unwrap();
        let (parsed_j, fj) = read_message(&mut Cursor::new(jsonl_buf)).unwrap().unwrap();
        assert_eq!(fj, Framing::Jsonl);
        assert_eq!(parsed_j["method"], "notifications/tools/list_changed");

        let mut cl_buf = Vec::new();
        write_message(&mut cl_buf, &notif, Framing::ContentLength).unwrap();
        let (parsed_c, fc) = read_message(&mut Cursor::new(cl_buf)).unwrap().unwrap();
        assert_eq!(fc, Framing::ContentLength);
        assert_eq!(parsed_c["method"], "notifications/tools/list_changed");
    }

    #[test]
    fn handle_tool_call_gates_and_validates_in_isolated_env() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = std::env::temp_dir().join(format!("sd-cg-mcp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let ws = tmp.join("repo");
        let cfg_dir = tmp.join("cfg");
        let state_dir = tmp.join("state");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::create_dir_all(cfg_dir.join("super-desktop")).unwrap();
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::write(
            ws.join("src/main.rs"),
            "fn helper() -> i32 { 42 }\nfn main() { let _ = helper(); }\n",
        )
        .unwrap();

        let prev_cfg = std::env::var_os("SD_CODE_GRAPH_CONFIG_DIR");
        let prev_state = std::env::var_os("SD_CODE_GRAPH_STATE_DIR");
        std::env::set_var("SD_CODE_GRAPH_CONFIG_DIR", &cfg_dir);
        std::env::set_var("SD_CODE_GRAPH_STATE_DIR", &state_dir);

        // Enabled: validate every required argument check unconditionally.
        settings::save(&settings::CodeGraphSettings { enabled: true, ..Default::default() }).unwrap();
        let empty_q = handle_tool_call("code_explore", &json!({"query":"  "}), "", "test", Some(ws.to_str().unwrap()));
        assert_eq!(empty_q["isError"], true);
        let empty_t = handle_tool_call("code_slice", &json!({"targets":[]}), "", "test", Some(ws.to_str().unwrap()));
        assert_eq!(empty_t["isError"], true);
        let empty_s = handle_tool_call("code_impact", &json!({"symbol":""}), "", "test", Some(ws.to_str().unwrap()));
        assert_eq!(empty_s["isError"], true);
        let empty_tr = handle_tool_call("code_trace", &json!({"source":"a","target":"  "}), "", "test", Some(ws.to_str().unwrap()));
        assert_eq!(empty_tr["isError"], true);
        let unk = handle_tool_call("no_such_tool", &json!({}), "", "test", Some(ws.to_str().unwrap()));
        assert_eq!(unk["isError"], true);

        // Disabled: tool calls are rejected with a clear disabled message.
        settings::save(&settings::CodeGraphSettings { enabled: false, ..Default::default() }).unwrap();
        let blocked = handle_tool_call("code_explore", &json!({"query":"helper"}), "", "test", Some(ws.to_str().unwrap()));
        assert_eq!(blocked["isError"], true);
        assert!(blocked["content"][0]["text"].as_str().unwrap().contains("disabled"));

        match prev_cfg {
            Some(v) => std::env::set_var("SD_CODE_GRAPH_CONFIG_DIR", v),
            None => std::env::remove_var("SD_CODE_GRAPH_CONFIG_DIR"),
        }
        match prev_state {
            Some(v) => std::env::set_var("SD_CODE_GRAPH_STATE_DIR", v),
            None => std::env::remove_var("SD_CODE_GRAPH_STATE_DIR"),
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
