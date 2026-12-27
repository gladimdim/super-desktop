//! Stdio JSON-RPC MCP server for the native Rust Code Graph engine.
//! Supports both `Content-Length` and JSONL framing, per-terminal opt-in gating, and token tracking.
use super::queries::{query_explore, query_impact, query_slice, query_trace};
use super::settings;
use super::telemetry;
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const DEFAULT_PROTOCOL: &str = "2025-03-26";

pub fn tools_list() -> Value {
    json!([
        {
            "name": "code_explore",
            "description": "Search the native Rust SQLite FTS5 code graph (Godot, Unity, Unreal, Rust, TS/JS, Python, Go, Java, Kotlin, Swift, PHP, Ruby, Lua, shaders) and return ranked exact source slices in one call.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "query": { "type": "string", "description": "Feature keywords, symbol, HTTP route, or class name." },
                    "budget_lines": { "type": "integer", "description": "Max output lines (default 160)." },
                    "workspace": { "type": "string", "description": "Optional repo path override (defaults to session cwd)." }
                },
                "required": ["query"]
            }
        },
        {
            "name": "code_slice",
            "description": "Return exact numbered source slices for symbols, Type::method, Class.method, file:L1-L2, or routes.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "targets": { "type": "array", "items": { "type": "string" }, "description": "One or more slice specs." },
                    "max_lines": { "type": "integer", "description": "Max lines per target slice (default 220)." },
                    "context_lines": { "type": "integer", "description": "Extra lines around each slice (default 0)." },
                    "workspace": { "type": "string", "description": "Optional repo path override." }
                },
                "required": ["targets"]
            }
        },
        {
            "name": "code_impact",
            "description": "Show multi-hop callers/consumers, Unity prefab/scene script links, Godot scene attachments, C++ includes, and HTTP routes for a symbol or file.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "symbol": { "type": "string", "description": "Symbol, file, class, or /api/v1/... route." },
                    "depth": { "type": "integer", "description": "Hop depth (default 2, max 4)." },
                    "limit": { "type": "integer", "description": "Max hits per hop (default 25)." },
                    "workspace": { "type": "string", "description": "Optional repo path override." }
                },
                "required": ["symbol"]
            }
        },
        {
            "name": "code_trace",
            "description": "Find the shortest call, import, include, or scene path between two files, classes, or routes.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "source": { "type": "string", "description": "Start symbol, file, or route." },
                    "target": { "type": "string", "description": "End symbol, file, or route." },
                    "max_hops": { "type": "integer", "description": "Max BFS hops (default 5)." },
                    "workspace": { "type": "string", "description": "Optional repo path override." }
                },
                "required": ["source", "target"]
            }
        }
    ])
}

#[derive(Clone, Copy, Debug)]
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
    let cfg = settings::load().unwrap_or_default();
    if !cfg.enabled {
        return tool_text(
            "Code Graph MCP is disabled in SUPER DESKTOP Settings → Code Graph. Turn it ON to enable code graph queries.".into(),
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
            "Code Graph MCP is not enabled for this terminal window. Click the Code Graph badge (red dot) in the terminal card header or toggle it in Settings → Code Graph to opt in.".into(),
            true,
        );
    }

    let res = match name {
        "code_explore" => {
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            let budget = args.get("budget_lines").and_then(Value::as_u64).unwrap_or(160) as usize;
            query_explore(query, budget.clamp(20, 600), Some(&ws_path))
        }
        "code_slice" => {
            let targets: Vec<String> = args
                .get("targets")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                .unwrap_or_default();
            let max_lines = args.get("max_lines").and_then(Value::as_u64).unwrap_or(220) as usize;
            let ctx = args.get("context_lines").and_then(Value::as_u64).unwrap_or(0) as usize;
            query_slice(&targets, max_lines.clamp(10, 600), ctx.min(20), Some(&ws_path))
        }
        "code_impact" => {
            let sym = args.get("symbol").and_then(Value::as_str).unwrap_or("");
            let depth = args.get("depth").and_then(Value::as_u64).unwrap_or(2) as usize;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(25) as usize;
            query_impact(sym, depth.clamp(1, 4), limit.clamp(5, 100), Some(&ws_path))
        }
        "code_trace" => {
            let src = args.get("source").and_then(Value::as_str).unwrap_or("");
            let dst = args.get("target").and_then(Value::as_str).unwrap_or("");
            let hops = args.get("max_hops").and_then(Value::as_u64).unwrap_or(5) as usize;
            query_trace(src, dst, hops.clamp(1, 6), Some(&ws_path))
        }
        other => Err(format!("Unknown tool: {other}")),
    };

    match res {
        Ok(qr) => {
            telemetry::record_query(
                default_session,
                default_harness,
                &ws_str,
                qr.returned_bytes,
                qr.avoided_bytes,
                None,
            );
            tool_text(qr.text, false)
        }
        Err(err) => {
            telemetry::record_query(default_session, default_harness, &ws_str, 0, 0, Some(&err));
            tool_text(err, true)
        }
    }
}

pub fn serve(session_override: Option<String>, workspace_override: Option<String>) -> i32 {
    let session = session_override
        .or_else(|| std::env::var("SD_CODE_GRAPH_SESSION").ok())
        .unwrap_or_default();
    let harness = std::env::var("SD_CODE_GRAPH_HARNESS").unwrap_or_default();
    let workspace = workspace_override
        .or_else(|| std::env::var("SD_CODE_GRAPH_WORKSPACE").ok());

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = stdout.lock();

    while let Ok(Some((msg, framing))) = read_message(&mut reader) {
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
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "super-desktop-code-graph", "version": env!("CARGO_PKG_VERSION") }
                    }
                })
            }
            "ping" => json!({ "jsonrpc": "2.0", "id": id_val, "result": {} }),
            "tools/list" => json!({ "jsonrpc": "2.0", "id": id_val, "result": { "tools": tools_list() } }),
            "tools/call" => {
                let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
                let args = msg.pointer("/params/arguments").cloned().unwrap_or_else(|| json!({}));
                let result = handle_tool_call(name, &args, &session, &harness, workspace.as_deref());
                json!({ "jsonrpc": "2.0", "id": id_val, "result": result })
            }
            other => json!({
                "jsonrpc": "2.0",
                "id": id_val,
                "error": { "code": -32601, "message": format!("Method not found: {other}") }
            }),
        };
        if write_message(&mut writer, &resp, framing).is_err() {
            return 1;
        }
    }
    0
}
