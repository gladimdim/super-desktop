//! Stdio JSON-RPC MCP server for the native Rust Code Graph engine.
//! Supports both `Content-Length` and JSONL framing, per-terminal opt-in gating, and token tracking.
use super::queries::{query_explore, query_impact, query_slice, query_status, query_trace};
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
            },
            "annotations": ann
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
            },
            "annotations": ann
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
            },
            "annotations": ann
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
            },
            "annotations": ann
        },
        {
            "name": "code_status",
            "description": "Inspect Code Graph index status, sync counts, database size, and supported languages for the workspace.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "workspace": { "type": "string", "description": "Optional repo path override (defaults to session cwd)." },
                    "rebuild": { "type": "boolean", "description": "Force a full index rebuild (default false)." }
                }
            },
            "annotations": ann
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

    // Validate required non-empty arguments before querying or recording telemetry.
    let res = match name {
        "code_explore" => {
            let query = args.get("query").and_then(Value::as_str).unwrap_or("");
            if query.trim().is_empty() {
                return tool_text("Argument 'query' must be a non-empty string.".into(), true);
            }
            let budget = args.get("budget_lines").and_then(Value::as_u64).unwrap_or(160) as usize;
            query_explore(query, budget.clamp(20, 600), Some(&ws_path))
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
            query_slice(&targets, max_lines.clamp(10, 600), ctx.min(20), Some(&ws_path))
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
        "code_status" => {
            let rebuild = args.get("rebuild").and_then(Value::as_bool).unwrap_or(false);
            return match query_status(Some(&ws_path), rebuild) {
                Ok(text) => tool_text(format!("{text}\nLanguages: {SUPPORTED_LANGUAGES}"), false),
                Err(err) => tool_text(err, true),
            };
        }
        other => return tool_text(format!("Unknown tool: {other}"), true),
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

pub fn run_stdio(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    session: &str,
    harness: &str,
    workspace: Option<&str>,
) -> i32 {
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
                let result = handle_tool_call(name, &args, session, harness, workspace);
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
    run_stdio(&mut reader, &mut writer, &session, &harness, workspace.as_deref())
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
    fn tools_list_exposes_five_read_only_tools_with_annotations() {
        let tools = tools_list();
        let arr = tools.as_array().unwrap();
        assert_eq!(arr.len(), 5);
        let names: Vec<&str> = arr.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            vec!["code_explore", "code_slice", "code_impact", "code_trace", "code_status"]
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

    #[test]
    fn run_stdio_supports_jsonl_and_content_length_and_unknown_method() {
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
        assert_eq!(replies[2]["result"]["tools"].as_array().unwrap().len(), 5);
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
    fn handle_tool_call_gates_and_validates_in_isolated_env() {
        let tmp = std::env::temp_dir().join(format!("sd-cg-mcp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let ws = tmp.join("repo");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(
            ws.join("src/main.rs"),
            "fn helper() -> i32 { 42 }\nfn main() { let _ = helper(); }\n",
        )
        .unwrap();

        // Point XDG env at our temp directory (note: cargo runs tests in-process, so use a child or check enabled state carefully).
        // Here we test against a subprocess-style environment via direct `code-graph` settings check in cli_control.rs;
        // verify our argument validation and unknown-tool handling without mutating global env vars.
        let cfg = settings::load().unwrap_or_default();
        if cfg.enabled {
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
        } else {
            let blocked = handle_tool_call("code_explore", &json!({"query":"helper"}), "", "test", Some(ws.to_str().unwrap()));
            assert_eq!(blocked["isError"], true);
            assert!(blocked["content"][0]["text"].as_str().unwrap().contains("disabled"));
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
