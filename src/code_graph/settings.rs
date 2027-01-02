//! Persistent owner-only Code Graph settings and harness MCP wiring helpers.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CodeGraphSettings {
    /// Global master switch for the entire Code Graph MCP feature.
    pub enabled: bool,
    /// Per-project auto-ON flags keyed by canonical absolute directory path.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub auto_projects: BTreeMap<String, bool>,
    /// Optional per-harness input API cost overrides in USD per 1M input tokens
    /// (keyed by canonical harness key, e.g. "claude", "codex", "antigravity", "opencode").
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub harness_input_cost_per_million: BTreeMap<String, f64>,
}

impl CodeGraphSettings {
    /// Set a per-harness input API cost override (USD per 1M input tokens).
    pub fn set_harness_input_cost(&mut self, harness: &str, usd_per_million: f64) {
        let key = harness.trim().to_ascii_lowercase();
        let key = if key == "agy" {
            "antigravity".to_string()
        } else {
            key
        };
        if key.is_empty() || !usd_per_million.is_finite() {
            return;
        }
        let clamped = usd_per_million.clamp(0.0, 1000.0);
        let rounded = (clamped * 100.0).round() / 100.0;
        self.harness_input_cost_per_million.insert(key, rounded);
    }

    /// Clear all custom per-harness input API cost overrides.
    pub fn clear_harness_input_costs(&mut self) {
        self.harness_input_cost_per_million.clear();
    }

    /// Check whether a project directory (or its longest matching ancestor) has Auto-ON enabled.
    pub fn is_project_auto_enabled(&self, dir: &str) -> bool {
        if dir.trim().is_empty() {
            return false;
        }
        let target = canonical_dir(dir);
        if let Some(&val) = self.auto_projects.get(&target) {
            return val;
        }
        let mut best_len = 0usize;
        let mut best_val = false;
        for (k, &v) in &self.auto_projects {
            let ck = canonical_dir(k);
            let boundary = ck.ends_with('/') || target.as_bytes().get(ck.len()) == Some(&b'/');
            if (target == ck || (target.starts_with(&ck) && boundary)) && ck.len() > best_len {
                best_len = ck.len();
                best_val = v;
            }
        }
        best_val
    }

    pub fn set_project_auto(&mut self, dir: &str, enabled: bool) {
        let key = canonical_dir(dir);
        if key.is_empty() {
            return;
        }
        self.auto_projects.insert(key, enabled);
    }
}

/// Normalize a directory path for settings and telemetry keys (resolving symlinks when possible).
pub fn canonical_dir(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let expanded = if trimmed == "~" {
        match home_dir() {
            Some(h) => h.to_string_lossy().into_owned(),
            None => trimmed.to_string(),
        }
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        match home_dir() {
            Some(h) => h.join(rest).to_string_lossy().into_owned(),
            None => trimmed.to_string(),
        }
    } else {
        trimmed.to_string()
    };
    let p = Path::new(&expanded);
    if let Ok(canon) = fs::canonicalize(p) {
        return canon.to_string_lossy().into_owned();
    }
    let s = p.to_string_lossy().into_owned();
    if s.len() > 1 {
        s.trim_end_matches('/').to_string()
    } else {
        s
    }
}

/// Returns `$HOME` if it is set and absolute. Never falls back to `/tmp`.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

pub fn home_dir_checked() -> io::Result<PathBuf> {
    home_dir().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is unset or not absolute"))
}

pub fn config_root() -> io::Result<PathBuf> {
    if let Some(dir) = std::env::var_os("SD_CODE_GRAPH_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Ok(dir);
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home_dir().map(|h| h.join(".config")))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No user config directory"))
}

pub fn path() -> io::Result<PathBuf> {
    Ok(config_root()?.join("super-desktop/code-graph.json"))
}

pub fn load() -> io::Result<CodeGraphSettings> {
    match path() {
        Ok(p) => load_at(&p),
        Err(e) => Err(e),
    }
}

pub fn save(settings: &CodeGraphSettings) -> io::Result<()> {
    save_at(&path()?, settings)
}

pub fn load_at(path: &Path) -> io::Result<CodeGraphSettings> {
    if let Some(parent) = path.parent() {
        match fs::symlink_metadata(parent) {
            Ok(metadata)
                if !metadata.is_dir()
                    || metadata.file_type().is_symlink()
                    || metadata.uid() != unsafe { libc::getuid() }
                    || metadata.mode() & 0o022 != 0 =>
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Unsafe Code Graph settings directory",
                ));
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(CodeGraphSettings::default()),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != unsafe { libc::getuid() } || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Code Graph settings must be an owner-only regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(1024 * 1024).read_to_end(&mut bytes)?;
    serde_json::from_slice(&bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("Invalid settings: {e}")))
}

pub fn save_at(path: &Path, settings: &CodeGraphSettings) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid settings path"))?;
    if !parent.is_absolute()
        || parent
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid settings path",
        ));
    }
    let mut cur = PathBuf::new();
    for comp in parent.components() {
        cur.push(comp.as_os_str());
        match fs::symlink_metadata(&cur) {
            Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {}
            // System mount symlinks owned by root (e.g. macOS `/var -> private/var`
            // or ostree `/home -> var/home`) are safe ancestor aliases as long as
            // `parent` itself is a real owner-only directory checked below.
            Ok(m)
                if cur != parent
                    && m.file_type().is_symlink()
                    && m.uid() == 0
                    && fs::metadata(&cur).is_ok_and(|t| t.is_dir()) => {}
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Unsafe Code Graph settings directory",
                ))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::DirBuilder::new().mode(0o700).create(&cur)?;
            }
            Err(e) => return Err(e),
        }
    }
    let parent_meta = fs::symlink_metadata(parent)?;
    if !parent_meta.is_dir()
        || parent_meta.file_type().is_symlink()
        || parent_meta.uid() != unsafe { libc::getuid() }
        || parent_meta.mode() & 0o022 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Unsafe Code Graph settings directory",
        ));
    }
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Code Graph settings target must be a regular file",
            ));
        }
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = parent.join(format!(".code-graph-{}-{nonce}.tmp", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&temp)?;
        serde_json::to_writer_pretty(&mut file, settings)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Prefer `super-desktop-client` (small GTK-free binary) next to the running exe or in PATH.
pub fn executable() -> PathBuf {
    if let Ok(app) = std::env::current_exe() {
        let client = app.with_file_name("super-desktop-client");
        if client.is_file() {
            return client;
        }
        return app;
    }
    PathBuf::from("super-desktop")
}

pub const MCP_SERVER_KEY: &str = "super-desktop-code";
pub const LEGACY_MCP_SERVER_KEY: &str = "code-graph";

pub fn connection_config(exe: &Path) -> String {
    serde_json::to_string_pretty(&json!({
        "mcpServers": {
            MCP_SERVER_KEY: {
                "command": exe,
                "args": ["code-mcp", "serve"]
            }
        }
    }))
    .expect("json serializes")
}

#[derive(Clone, Debug)]
pub struct HarnessWireStatus {
    pub id: &'static str,
    pub label: &'static str,
    pub config_path: PathBuf,
    pub config_exists: bool,
    pub wired_to_sd: bool,
    pub wired_other: bool,
}

#[derive(Clone, Debug)]
pub struct HarnessWireResult {
    pub id: &'static str,
    pub label: &'static str,
    pub ok: bool,
    pub message: String,
}

/// Atomically write `content` to `path` with file mode `mode` while refusing
/// symlinks on both the target file and its parent directory, and **never**
/// changing the parent directory's permissions (safe for `$HOME`, `<git_root>`,
/// and third-party harness config directories).
pub(crate) fn atomic_write_preserving_parent(path: &Path, content: &[u8], mode: u32) -> io::Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Refusing to write to symlink or non-regular file",
            ));
        }
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let pmeta = fs::symlink_metadata(parent)?;
    if pmeta.file_type().is_symlink() || !pmeta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Refusing to write inside symlinked or non-directory parent",
        ));
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = path.with_file_name(format!(".cg-wire-{}-{nonce}.tmp", std::process::id()));
    let res = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&temp)?;
        f.write_all(content)?;
        f.sync_all()?;
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&temp);
    }
    res
}

fn is_sd_subcommand(sub: Option<&str>) -> bool {
    matches!(sub, Some("code-mcp" | "super-desktop-code" | "code-graph"))
}

fn is_sd_command_entry(entry: &Value, exe_str: &str) -> bool {
    if let Some(cmd) = entry.get("command").and_then(Value::as_str) {
        let args = entry.get("args").and_then(Value::as_array);
        cmd == exe_str
            || (cmd.contains("super-desktop")
                && args.is_some_and(|a| {
                    is_sd_subcommand(a.first().and_then(Value::as_str))
                        && a.get(1).and_then(Value::as_str) == Some("serve")
                }))
    } else if let Some(arr) = entry.get("command").and_then(Value::as_array) {
        let first = arr.first().and_then(Value::as_str).unwrap_or("");
        (first == exe_str || first.contains("super-desktop"))
            && is_sd_subcommand(arr.get(1).and_then(Value::as_str))
            && arr.get(2).and_then(Value::as_str) == Some("serve")
    } else {
        false
    }
}

fn check_json_entry(val: Option<&Value>, exe_str: &str) -> (bool, bool) {
    let Some(entry) = val else {
        return (false, false);
    };
    let is_sd = is_sd_command_entry(entry, exe_str);
    (is_sd, !is_sd)
}

pub fn detect_harness_wiring(exe: &Path) -> Vec<HarnessWireStatus> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    let exe_str = exe.to_string_lossy();
    let mut out = Vec::new();

    // Antigravity
    let agy_path = home.join(".gemini/config/mcp_config.json");
    let (wired_to_sd, wired_other) = agy_path
        .is_file()
        .then(|| fs::read_to_string(&agy_path).ok())
        .flatten()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .map(|v| check_json_entry(v.pointer("/mcpServers/super-desktop-code"), &exe_str))
        .unwrap_or((false, false));
    out.push(HarnessWireStatus {
        id: "antigravity",
        label: "Antigravity",
        config_exists: agy_path.is_file(),
        config_path: agy_path,
        wired_to_sd,
        wired_other,
    });

    // OpenCode
    let oc_path = home.join(".config/opencode/opencode.json");
    let (wired_to_sd, wired_other) = oc_path
        .is_file()
        .then(|| fs::read_to_string(&oc_path).ok())
        .flatten()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .map(|v| check_json_entry(v.pointer("/mcp/super-desktop-code"), &exe_str))
        .unwrap_or((false, false));
    out.push(HarnessWireStatus {
        id: "opencode",
        label: "OpenCode",
        config_exists: oc_path.is_file(),
        config_path: oc_path,
        wired_to_sd,
        wired_other,
    });

    // Claude Code
    let cl_path = home.join(".claude.json");
    let (wired_to_sd, wired_other) = cl_path
        .is_file()
        .then(|| fs::read_to_string(&cl_path).ok())
        .flatten()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .map(|v| check_json_entry(v.pointer("/mcpServers/super-desktop-code"), &exe_str))
        .unwrap_or((false, false));
    out.push(HarnessWireStatus {
        id: "claude",
        label: "Claude Code",
        config_exists: cl_path.is_file(),
        config_path: cl_path,
        wired_to_sd,
        wired_other,
    });

    // Codex
    let cx_path = home.join(".codex/config.toml");
    let (wired_to_sd, wired_other) = if cx_path.is_file() {
        let text = fs::read_to_string(&cx_path).unwrap_or_default();
        if let Some(block) = extract_toml_section(&text, "mcp_servers.super-desktop-code") {
            let has_cmd = block.contains("super-desktop")
                && (block.contains("\"code-mcp\"")
                    || block.contains("\"super-desktop-code\"")
                    || block.contains("\"code-graph\""));
            let has_env = block.contains("env_vars") && block.contains("SD_CODE_GRAPH_SESSION");
            (has_cmd && has_env, !has_cmd)
        } else {
            (false, false)
        }
    } else {
        (false, false)
    };
    out.push(HarnessWireStatus {
        id: "codex",
        label: "Codex",
        config_exists: cx_path.is_file(),
        config_path: cx_path,
        wired_to_sd,
        wired_other,
    });

    out
}

fn find_toml_headers_span(text: &str, headers: &[&str]) -> Option<(usize, usize, usize)> {
    for header in headers {
        if let Some((start, _)) = text
            .match_indices(header)
            .find(|(idx, _)| *idx == 0 || text.as_bytes()[idx - 1] == b'\n')
        {
            let body_start = start + header.len();
            let rest = &text[body_start..];
            let next_sec = rest
                .match_indices("\n[")
                .map(|(i, _)| body_start + i + 1)
                .next()
                .unwrap_or(text.len());
            return Some((start, body_start, next_sec));
        }
    }
    None
}

fn find_toml_sd_code_span(text: &str) -> Option<(usize, usize, usize)> {
    find_toml_headers_span(
        text,
        &[
            "[mcp_servers.super-desktop-code]",
            "[mcp_servers.\"super-desktop-code\"]",
        ],
    )
}

fn find_toml_legacy_cg_span(text: &str) -> Option<(usize, usize, usize)> {
    find_toml_headers_span(
        text,
        &["[mcp_servers.code-graph]", "[mcp_servers.\"code-graph\"]"],
    )
}

fn extract_toml_section<'a>(text: &'a str, section: &str) -> Option<&'a str> {
    if section == "mcp_servers.super-desktop-code" {
        let (_, body_start, next_sec) = find_toml_sd_code_span(text)?;
        return Some(&text[body_start..next_sec]);
    }
    if section == "mcp_servers.code-graph" {
        let (_, body_start, next_sec) = find_toml_legacy_cg_span(text)?;
        return Some(&text[body_start..next_sec]);
    }
    let header = format!("[{section}]");
    let start = text
        .match_indices(&header)
        .find(|(idx, _)| *idx == 0 || text.as_bytes()[idx - 1] == b'\n')?
        .0;
    let body_start = start + header.len();
    let rest = &text[body_start..];
    let end = rest
        .match_indices("\n[")
        .map(|(i, _)| i + 1)
        .next()
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

fn upsert_toml_code_graph(text: &str, exe: &str) -> String {
    let escaped_exe = exe.replace('\\', "\\\\").replace('"', "\\\"");
    let cmd_line = format!("command = \"{escaped_exe}\"");
    let args_line = "args = [\"code-mcp\", \"serve\"]";
    let env_line = "env_vars = [\"SD_CODE_GRAPH_SESSION\", \"SD_CODE_GRAPH_WORKSPACE\", \"SD_CODE_GRAPH_HARNESS\"]";

    // Auto-migrate legacy [mcp_servers.code-graph] pointing to super-desktop if present.
    let mut working = text.to_string();
    let mut migrated_extras: Vec<String> = Vec::new();
    if let Some((l_start, l_body_start, l_next)) = find_toml_legacy_cg_span(&working) {
        let l_body = &working[l_body_start..l_next];
        if l_body.contains("super-desktop") {
            for line in l_body.lines() {
                let trim = line.trim_start();
                let is_std = (trim.starts_with("command") && trim[7..].trim_start().starts_with('='))
                    || (trim.starts_with("args") && trim[4..].trim_start().starts_with('='))
                    || (trim.starts_with("env_vars") && trim[8..].trim_start().starts_with('='));
                if !is_std && !line.trim().is_empty() {
                    migrated_extras.push(line.to_string());
                }
            }
            let before = working[..l_start].trim_end_matches('\n');
            let after = working[l_next..].trim_start_matches('\n');
            working = match (before.is_empty(), after.is_empty()) {
                (true, true) => String::new(),
                (true, false) => after.to_string(),
                (false, true) => format!("{before}\n"),
                (false, false) => format!("{before}\n\n{after}"),
            };
        }
    }

    if let Some((start, body_start, next_sec)) = find_toml_sd_code_span(&working) {
        let header = &working[start..body_start];
        let body = &working[body_start..next_sec];
        let mut saw_cmd = false;
        let mut saw_args = false;
        let mut saw_env = false;
        let mut rebuilt = Vec::new();
        for line in body.lines() {
            let trim = line.trim_start();
            if trim.starts_with("command") && trim[7..].trim_start().starts_with('=') {
                rebuilt.push(cmd_line.clone());
                saw_cmd = true;
            } else if trim.starts_with("args") && trim[4..].trim_start().starts_with('=') {
                rebuilt.push(args_line.to_string());
                saw_args = true;
            } else if trim.starts_with("env_vars") && trim[8..].trim_start().starts_with('=') {
                rebuilt.push(env_line.to_string());
                saw_env = true;
            } else if !line.is_empty() {
                rebuilt.push(line.to_string());
            }
        }
        for extra in migrated_extras {
            if !rebuilt.contains(&extra) {
                rebuilt.push(extra);
            }
        }
        if !saw_cmd {
            rebuilt.insert(0, cmd_line);
        }
        if !saw_args {
            rebuilt.push(args_line.to_string());
        }
        if !saw_env {
            rebuilt.push(env_line.to_string());
        }
        let mut out = String::with_capacity(working.len() + 64);
        out.push_str(&working[..start]);
        out.push_str(header);
        out.push('\n');
        out.push_str(&rebuilt.join("\n"));
        out.push('\n');
        if next_sec < working.len() {
            out.push('\n');
            out.push_str(&working[next_sec..]);
        }
        return out;
    }

    let mut lines = vec![
        "[mcp_servers.super-desktop-code]".to_string(),
        cmd_line,
        args_line.to_string(),
        env_line.to_string(),
    ];
    lines.extend(migrated_extras);
    let new_block = format!("{}\n", lines.join("\n"));
    let mut out = working;
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(&new_block);
    out
}

const GLOBAL_START: &str = "<!-- super-desktop-code-mcp:start -->";
const GLOBAL_END: &str = "<!-- super-desktop-code-mcp:end -->";
const LEGACY_GLOBAL_START: &str = "<!-- code-graph-mcp:start -->";
const LEGACY_GLOBAL_END: &str = "<!-- code-graph-mcp:end -->";
const GLOBAL_RULE_BLOCK: &str = r#"<!-- super-desktop-code-mcp:start -->
## Super Desktop Code MCP (Use First When Enabled)

When `super-desktop-code` MCP is enabled for the current repository (opted-in repos have `.codegraphtool/` or a `Super Desktop Code MCP` section in their project `AGENTS.md`/`CLAUDE.md`, or `super-desktop-code` tools are active in this terminal), call `super-desktop-code` MCP **before** reading source files with `read_file` or running broad `grep`/`rg` scans. Skip `super-desktop-code` in non-opted-in folders, and if any `super-desktop-code` tool reports that it is disabled or not enabled for this terminal window, do **not** retry it or run the CLI fallback — use normal file/search tools instead.

Replace `rg`/`grep` with `code_search` (grouped by enclosing symbol) and replace full-file `read_file` with `code_outline` + batched `code_slice`. Each enabled repository is strictly isolated in its own gitignored `.codegraphtool/index.sqlite`. Do NOT read schema JSON files first — call these exact signatures directly:
- `code_explore`: `{"query": "<keywords/symbol/path/route>", "mode": "outline|full", "budget_lines": 160, "max_tokens": 2500}`
- `code_search`: `{"pattern": "<regex|literal>", "path": "<subdir/>", "expand": false, "max_tokens": 2500}`
- `code_slice`: `{"targets": ["Type::method", "file:L1-L40"], "max_lines": 220, "max_tokens": 2500}`
- `code_outline`: `{"file": "<path>", "max_symbols": 120}`
- `code_impact`: `{"symbol": "<symbol|file|/api/v1/...>", "depth": 2}`
- `code_trace`: `{"source": "<from>", "target": "<to>", "max_hops": 5}`
- `code_diff_context`: `{"base": "HEAD", "staged": false, "max_tokens": 2500}`
- CLI fallback (only when enabled for this project): `super-desktop code-mcp explore "<query>"`

Supports Rust, Godot (`.gd`, `.tscn`, `.gdshader`, `.cs`), Unity (`.cs`, `.prefab`, `.unity`, `.asmdef`, HLSL), Unreal (C++, `UCLASS`/`UFUNCTION`, `.uproject`), TS/JS, Vue/Svelte/Astro, HTML/CSS/SCSS, Python, Go, Java, Kotlin, Scala, Swift, Dart, Zig, Elixir, PHP, Ruby, Lua, SQL, Protobuf, GraphQL, Shell, Terraform, Dockerfile, QML, WGSL/GLSL, and Markdown. The SQLite FTS5 index auto-syncs by `(mtime_ns, size)` — never ask to re-index it.
<!-- super-desktop-code-mcp:end -->"#;

const PROJECT_START: &str = "<!-- super-desktop-code-mcp:start -->";
const PROJECT_END: &str = "<!-- super-desktop-code-mcp:end -->";
const LEGACY_PROJECT_START: &str = "<!-- super-desktop-code-graph:start -->";
const LEGACY_PROJECT_END: &str = "<!-- super-desktop-code-graph:end -->";
const PROJECT_RULE_BLOCK: &str = r#"<!-- super-desktop-code-mcp:start -->
## Super Desktop Code MCP

This repository is opted in to **Super Desktop Code MCP** (`super-desktop-code`, isolated in `.codegraphtool/index.sqlite`). Query `code_explore`, `code_search`, `code_outline`, `code_slice`, `code_impact`, `code_trace`, and `code_diff_context` before broad `rg`/`grep` or full-file reads when active in this terminal.
<!-- super-desktop-code-mcp:end -->"#;

fn strip_marked_block(existing: &str, start_marker: &str, end_marker: &str) -> String {
    let (Some(s), Some(rel_e)) = (
        existing.find(start_marker),
        existing.find(start_marker).and_then(|s| existing[s..].find(end_marker)),
    ) else {
        return existing.to_string();
    };
    let end_idx = s + rel_e + end_marker.len();
    let before = existing[..s].trim_end_matches('\n');
    let after = existing[end_idx..].trim_start_matches('\n');
    match (before.is_empty(), after.is_empty()) {
        (true, true) => String::new(),
        (true, false) => after.to_string(),
        (false, true) => format!("{before}\n"),
        (false, false) => format!("{before}\n\n{after}"),
    }
}

fn upsert_marked_block(existing: &str, start_marker: &str, end_marker: &str, block: &str) -> String {
    if let Some(s) = existing.find(start_marker) {
        if let Some(rel_e) = existing[s..].find(end_marker) {
            let e = s + rel_e + end_marker.len();
            let mut out = String::with_capacity(existing.len() + block.len());
            out.push_str(&existing[..s]);
            out.push_str(block);
            out.push_str(&existing[e..]);
            return out;
        }
    }
    let mut out = existing.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(block);
    out.push('\n');
    out
}

fn insert_project_block(existing: &str) -> String {
    if existing.contains(PROJECT_START) {
        return upsert_marked_block(existing, PROJECT_START, PROJECT_END, PROJECT_RULE_BLOCK);
    }
    if existing.contains(LEGACY_PROJECT_START) {
        return upsert_marked_block(
            existing,
            LEGACY_PROJECT_START,
            LEGACY_PROJECT_END,
            PROJECT_RULE_BLOCK,
        );
    }
    if existing.trim().is_empty() {
        return format!("{PROJECT_RULE_BLOCK}\n");
    }
    // Insert right after the first Markdown `# Heading` line when present.
    if let Some(nl) = existing.find('\n') {
        if existing[..nl].trim_start().starts_with('#') {
            let mut out = String::with_capacity(existing.len() + PROJECT_RULE_BLOCK.len() + 4);
            out.push_str(&existing[..=nl]);
            out.push('\n');
            out.push_str(PROJECT_RULE_BLOCK);
            out.push_str("\n\n");
            out.push_str(existing[nl + 1..].trim_start_matches('\n'));
            return out;
        }
    }
    upsert_marked_block(existing, PROJECT_START, PROJECT_END, PROJECT_RULE_BLOCK)
}

/// Update global harness instruction files so agents always call `code-graph` MCP first
/// without wasting a turn reading lazy schema JSON files.
pub fn wire_global_rules() {
    if let Some(home) = home_dir() {
        wire_global_rules_in(&home);
    }
}

pub fn remove_global_rules() {
    if let Some(home) = home_dir() {
        remove_global_rules_in(&home);
    }
}

const GLOBAL_RULE_FILES: [(&str, &str); 4] = [
    (".gemini/config", ".gemini/config/GEMINI.md"),
    (".config/opencode", ".config/opencode/AGENTS.md"),
    (".claude", ".claude/CLAUDE.md"),
    (".codex", ".codex/AGENTS.md"),
];

pub fn remove_global_rules_in(home: &Path) {
    for (_, file_rel) in GLOBAL_RULE_FILES {
        let target = home.join(file_rel);
        if fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink() || !m.is_file()) {
            continue;
        }
        let Ok(prev) = fs::read_to_string(&target) else {
            continue;
        };
        let stripped = strip_marked_block(&prev, GLOBAL_START, GLOBAL_END);
        let next = strip_marked_block(&stripped, LEGACY_GLOBAL_START, LEGACY_GLOBAL_END);
        if next != prev {
            let _ = atomic_write_preserving_parent(&target, next.as_bytes(), 0o644);
        }
    }
}

pub fn wire_global_rules_in(home: &Path) {
    for (dir_rel, file_rel) in GLOBAL_RULE_FILES {
        let dir = home.join(dir_rel);
        if !dir.is_dir() {
            continue;
        }
        let target = home.join(file_rel);
        if fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
            continue;
        }
        let prev = fs::read_to_string(&target).unwrap_or_default();
        let next = if prev.contains(GLOBAL_START) {
            let updated = upsert_marked_block(&prev, GLOBAL_START, GLOBAL_END, GLOBAL_RULE_BLOCK);
            strip_marked_block(&updated, LEGACY_GLOBAL_START, LEGACY_GLOBAL_END)
        } else if prev.contains(LEGACY_GLOBAL_START) {
            upsert_marked_block(&prev, LEGACY_GLOBAL_START, LEGACY_GLOBAL_END, GLOBAL_RULE_BLOCK)
        } else {
            upsert_marked_block(&prev, GLOBAL_START, GLOBAL_END, GLOBAL_RULE_BLOCK)
        };
        if next != prev {
            let _ = atomic_write_preserving_parent(&target, next.as_bytes(), 0o644);
        }
    }
}

/// Automatically inject the inline `code-graph` MCP block into a project's `AGENTS.md`
/// (and non-symlink, non-`@AGENTS.md` `CLAUDE.md` if it already exists). Idempotent and
/// refuses to touch `/`, `$HOME`, or non-existent paths. Returns `true` if any file changed.
pub fn ensure_project_instructions(project_dir: &str) -> bool {
    let Some(home) = home_dir() else {
        return false;
    };
    ensure_project_instructions_with_home(project_dir, &home)
}

pub fn ensure_project_instructions_with_home(project_dir: &str, home: &Path) -> bool {
    let trimmed = project_dir.trim();
    if trimmed.is_empty() {
        return false;
    }
    let raw = Path::new(trimmed);
    if !raw.is_dir() {
        return false;
    }
    let git_root = super::workspaces::find_git_root(raw);
    let canon_home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    if git_root == Path::new("/")
        || git_root == home
        || git_root == canon_home
        || !git_root.is_dir()
    {
        return false;
    }
    let mut changed = false;

    // Create isolated per-repo `.codegraphtool/` and ensure `.gitignore` ignores it.
    let gi_before = fs::read_to_string(git_root.join(".gitignore")).unwrap_or_default();
    let _ = super::workspaces::ensure_repo_infrastructure_with_home(&git_root, home);
    let gi_after = fs::read_to_string(git_root.join(".gitignore")).unwrap_or_default();
    if gi_after != gi_before {
        changed = true;
    }

    let agents = git_root.join("AGENTS.md");
    if !fs::symlink_metadata(&agents).is_ok_and(|m| m.file_type().is_symlink()) {
        let prev = fs::read_to_string(&agents).unwrap_or_default();
        if prev.contains(PROJECT_START)
            || prev.contains(LEGACY_PROJECT_START)
            || !prev.contains("code_explore")
        {
            let next = insert_project_block(&prev);
            if next != prev && atomic_write_preserving_parent(&agents, next.as_bytes(), 0o644).is_ok() {
                changed = true;
            }
        }
    }

    let claude = git_root.join("CLAUDE.md");
    if let Ok(meta) = fs::symlink_metadata(&claude) {
        if meta.is_file() && !meta.file_type().is_symlink() {
            let prev = fs::read_to_string(&claude).unwrap_or_default();
            if prev.trim() != "@AGENTS.md"
                && (prev.contains(PROJECT_START)
                    || prev.contains(LEGACY_PROJECT_START)
                    || !prev.contains("code_explore"))
            {
                let next = insert_project_block(&prev);
                if next != prev && atomic_write_preserving_parent(&claude, next.as_bytes(), 0o644).is_ok() {
                    changed = true;
                }
            }
        }
    }
    changed
}

pub fn wire_harnesses(exe: &Path) -> Vec<HarnessWireResult> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    wire_global_rules_in(&home);
    let exe_str = exe.to_string_lossy().into_owned();
    let mut results = Vec::new();

    // Antigravity
    let agy_path = home.join(".gemini/config/mcp_config.json");
    results.push(wire_json_file(
        "antigravity",
        "Antigravity",
        &agy_path,
        "mcpServers",
        json!({ "command": exe_str, "args": ["code-mcp", "serve"] }),
        &exe_str,
        0o600,
    ));

    // OpenCode
    let oc_path = home.join(".config/opencode/opencode.json");
    results.push(wire_json_file(
        "opencode",
        "OpenCode",
        &oc_path,
        "mcp",
        json!({ "type": "local", "command": [exe_str, "code-mcp", "serve"], "enabled": true }),
        &exe_str,
        0o600,
    ));

    // Claude Code
    let cl_path = home.join(".claude.json");
    if cl_path.is_file() || home.join(".claude").is_dir() {
        results.push(wire_json_file(
            "claude",
            "Claude Code",
            &cl_path,
            "mcpServers",
            json!({ "type": "stdio", "command": exe_str, "args": ["code-mcp", "serve"], "env": {} }),
            &exe_str,
            0o600,
        ));
    } else {
        results.push(HarnessWireResult {
            id: "claude",
            label: "Claude Code",
            ok: false,
            message: "Config directory not found".into(),
        });
    }

    // Codex
    let cx_path = home.join(".codex/config.toml");
    if cx_path.is_file() || cx_path.parent().is_some_and(Path::is_dir) {
        let res = fs::read_to_string(&cx_path)
            .or_else(|e| {
                if e.kind() == io::ErrorKind::NotFound {
                    Ok(String::new())
                } else {
                    Err(e)
                }
            })
            .and_then(|text| {
                let updated = upsert_toml_code_graph(&text, &exe_str);
                atomic_write_preserving_parent(&cx_path, updated.as_bytes(), 0o600)
            });
        results.push(match res {
            Ok(()) => HarnessWireResult {
                id: "codex",
                label: "Codex",
                ok: true,
                message: format!("Updated {}", cx_path.display()),
            },
            Err(e) => HarnessWireResult {
                id: "codex",
                label: "Codex",
                ok: false,
                message: e.to_string(),
            },
        });
    } else {
        results.push(HarnessWireResult {
            id: "codex",
            label: "Codex",
            ok: false,
            message: "Config directory not found".into(),
        });
    }

    results
}

fn wire_json_file(
    id: &'static str,
    label: &'static str,
    path: &Path,
    top_key: &str,
    entry: Value,
    exe_str: &str,
    mode: u32,
) -> HarnessWireResult {
    let existed = path.is_file();
    if !existed && !path.parent().is_some_and(Path::is_dir) {
        return HarnessWireResult {
            id,
            label,
            ok: false,
            message: "Config directory not found".into(),
        };
    }
    let res = (|| -> io::Result<()> {
        let mut root: Value = if existed {
            let mut f = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(path)?;
            let mut s = String::new();
            f.read_to_string(&mut s)?;
            serde_json::from_str(&s).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
        } else {
            json!({})
        };
        let obj = root
            .as_object_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Root is not a JSON object"))?;
        let servers = obj
            .entry(top_key.to_string())
            .or_insert_with(|| json!({}));
        let servers_obj = servers
            .as_object_mut()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "MCP section is not an object"))?;
        if servers_obj
            .get(LEGACY_MCP_SERVER_KEY)
            .is_some_and(|legacy| is_sd_command_entry(legacy, exe_str))
        {
            servers_obj.remove(LEGACY_MCP_SERVER_KEY);
        }
        servers_obj.insert(MCP_SERVER_KEY.into(), entry);
        let serialized = serde_json::to_string_pretty(&root).unwrap() + "\n";
        atomic_write_preserving_parent(path, serialized.as_bytes(), mode)
    })();
    match res {
        Ok(()) => HarnessWireResult {
            id,
            label,
            ok: true,
            message: format!("Updated {}", path.display()),
        },
        Err(e) => HarnessWireResult {
            id,
            label,
            ok: false,
            message: e.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_ancestor_matching() {
        let tmp = std::env::temp_dir().join(format!("sd-cg-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("code-graph.json");
        assert!(!load_at(&file).unwrap().enabled);

        let mut s = CodeGraphSettings { enabled: true, ..Default::default() };
        s.set_project_auto("/home/user/projects/my_app", true);
        s.set_project_auto("/home/user/projects/my_app/private", false);
        save_at(&file, &s).unwrap();

        let loaded = load_at(&file).unwrap();
        assert!(loaded.enabled);
        assert!(loaded.is_project_auto_enabled("/home/user/projects/my_app"));
        assert!(loaded.is_project_auto_enabled("/home/user/projects/my_app/game"));
        assert!(!loaded.is_project_auto_enabled("/home/user/projects/my_app/private"));
        assert!(!loaded.is_project_auto_enabled("/home/user/projects/other"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn toml_upsert_preserves_existing_sections_and_migrates_legacy_key() {
        let orig = "model = \"gpt\"\n\n[mcp_servers.blender]\ncommand = \"uvx\"\n";
        let added = upsert_toml_code_graph(orig, "/usr/bin/super-desktop-client");
        assert!(added.contains("[mcp_servers.blender]"));
        assert!(added.contains("[mcp_servers.super-desktop-code]"));
        assert!(added.contains("command = \"/usr/bin/super-desktop-client\""));
        assert!(added.contains("args = [\"code-mcp\", \"serve\"]"));
        assert!(added.contains(
            "env_vars = [\"SD_CODE_GRAPH_SESSION\", \"SD_CODE_GRAPH_WORKSPACE\", \"SD_CODE_GRAPH_HARNESS\"]"
        ));

        let replaced = upsert_toml_code_graph(&added, "/home/u/.local/bin/super-desktop");
        assert_eq!(replaced.matches("[mcp_servers.super-desktop-code]").count(), 1);
        assert!(replaced.contains("/home/u/.local/bin/super-desktop"));
        assert!(replaced.contains("[mcp_servers.blender]"));

        // Legacy [mcp_servers."code-graph"] pointing to super-desktop auto-migrates to super-desktop-code
        // while preserving user-defined extra keys such as startup_timeout_sec.
        let legacy_quoted = "[mcp_servers.\"code-graph\"]\ncommand = \"/opt/sd/super-desktop\"\nargs = [\"code-graph\", \"serve\"]\nstartup_timeout_sec = 45\n\n[other]\nk = 1\n";
        let migrated = upsert_toml_code_graph(legacy_quoted, "/opt/sd/super-desktop-client");
        assert_eq!(migrated.matches("[mcp_servers.").count(), 1);
        assert!(!migrated.contains("code-graph"));
        assert!(migrated.contains("[mcp_servers.super-desktop-code]"));
        assert!(migrated.contains("command = \"/opt/sd/super-desktop-client\""));
        assert!(migrated.contains("args = [\"code-mcp\", \"serve\"]"));
        assert!(migrated.contains("startup_timeout_sec = 45"));
        assert!(migrated.contains("[other]"));

        // Quoted super-desktop-code header and user-defined extra keys are preserved.
        let quoted = "[mcp_servers.\"super-desktop-code\"]\ncommand = \"old\"\nstartup_timeout_sec = 45\n\n[other]\nk = 1\n";
        let updated = upsert_toml_code_graph(quoted, "/opt/sd/super-desktop-client");
        assert_eq!(updated.matches("[mcp_servers.").count(), 1);
        assert!(updated.contains("[mcp_servers.\"super-desktop-code\"]"));
        assert!(updated.contains("command = \"/opt/sd/super-desktop-client\""));
        assert!(updated.contains("startup_timeout_sec = 45"));
        assert!(updated.contains("[other]"));
    }

    #[test]
    fn remove_global_rules_strips_only_managed_block() {
        let tmp = std::env::temp_dir().join(format!("sd-cg-rm-rules-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let dir = tmp.join(".codex");
        fs::create_dir_all(&dir).unwrap();
        wire_global_rules_in(&tmp);
        let agents = dir.join("AGENTS.md");
        let with_custom = format!("# Header\n\n{}\n\n# Footer\n", fs::read_to_string(&agents).unwrap());
        fs::write(&agents, with_custom).unwrap();
        remove_global_rules_in(&tmp);
        let cleaned = fs::read_to_string(&agents).unwrap();
        assert!(!cleaned.contains(GLOBAL_START));
        assert!(cleaned.contains("# Header"));
        assert!(cleaned.contains("# Footer"));
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ensure_project_instructions_is_idempotent_and_skips_home_and_symlinks() {
        let tmp = std::env::temp_dir().join(format!("sd-cg-proj-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let fake_home = tmp.join("home");
        let repo = fake_home.join("GitHub/my_game");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(fake_home.join(".gemini/config")).unwrap();

        // Refuses $HOME
        assert!(!ensure_project_instructions_with_home(fake_home.to_str().unwrap(), &fake_home));
        assert!(!fake_home.join("AGENTS.md").exists());

        // Injects into existing AGENTS.md after heading and leaves @AGENTS.md CLAUDE.md alone
        fs::write(repo.join("AGENTS.md"), "# My Game\n\nRules here.\n").unwrap();
        fs::write(repo.join("CLAUDE.md"), "@AGENTS.md\n").unwrap();
        assert!(ensure_project_instructions_with_home(repo.to_str().unwrap(), &fake_home));
        let agents_txt = fs::read_to_string(repo.join("AGENTS.md")).unwrap();
        assert!(agents_txt.contains("code_explore"));
        assert!(agents_txt.starts_with("# My Game\n"));
        assert_eq!(fs::read_to_string(repo.join("CLAUDE.md")).unwrap(), "@AGENTS.md\n");

        // Idempotent on second call
        assert!(!ensure_project_instructions_with_home(repo.to_str().unwrap(), &fake_home));

        // Legacy global rule block upgrades cleanly to super-desktop-code-mcp markers
        let gm = fake_home.join(".gemini/config/GEMINI.md");
        fs::write(&gm, "# Global\n<!-- code-graph-mcp:start -->\nold\n<!-- code-graph-mcp:end -->\n").unwrap();
        wire_global_rules_in(&fake_home);
        let gm_txt = fs::read_to_string(&gm).unwrap();
        assert!(gm_txt.contains("super-desktop-code"));
        assert!(gm_txt.contains(GLOBAL_START));
        assert!(!gm_txt.contains("<!-- code-graph-mcp:start -->"));
        assert!(gm_txt.contains("code_explore"));
        assert!(gm_txt.contains("not enabled for this terminal"));
        assert!(!gm_txt.contains("\nold\n"));

        // Stale legacy managed project blocks in AGENTS.md and non-@AGENTS.md CLAUDE.md upgrade in-place
        let stale_block = format!(
            "# Stale Repo\n\n{LEGACY_PROJECT_START}\nold `code_explore` only\n{LEGACY_PROJECT_END}\n\nKeep me.\n"
        );
        let stale_repo = fake_home.join("GitHub/stale_repo");
        fs::create_dir_all(stale_repo.join(".git")).unwrap();
        fs::write(stale_repo.join("AGENTS.md"), &stale_block).unwrap();
        fs::write(stale_repo.join("CLAUDE.md"), &stale_block).unwrap();
        assert!(ensure_project_instructions_with_home(stale_repo.to_str().unwrap(), &fake_home));
        for fname in ["AGENTS.md", "CLAUDE.md"] {
            let txt = fs::read_to_string(stale_repo.join(fname)).unwrap();
            assert!(txt.contains("code_search"), "{fname} missing code_search");
            assert!(txt.contains("code_outline"), "{fname} missing code_outline");
            assert!(txt.contains("code_diff_context"), "{fname} missing code_diff_context");
            assert!(txt.contains("Keep me."), "{fname} dropped surrounding text");
            assert!(!txt.contains("old `code_explore` only"), "{fname} kept stale block");
        }
        assert!(!ensure_project_instructions_with_home(stale_repo.to_str().unwrap(), &fake_home));

        // Manually written AGENTS.md mentioning code_explore without markers is untouched
        let manual_repo = fake_home.join("GitHub/manual_repo");
        fs::create_dir_all(manual_repo.join(".git")).unwrap();
        let manual_txt = "# Manual Repo\n\nUse `code_explore` here.\n";
        fs::write(manual_repo.join("AGENTS.md"), manual_txt).unwrap();
        assert!(ensure_project_instructions_with_home(manual_repo.to_str().unwrap(), &fake_home)); // .gitignore created
        assert_eq!(fs::read_to_string(manual_repo.join("AGENTS.md")).unwrap(), manual_txt);
        assert!(!ensure_project_instructions_with_home(manual_repo.to_str().unwrap(), &fake_home));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn settings_and_atomic_write_fail_closed_on_symlinks_and_loose_perms() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = std::env::temp_dir().join(format!("sd-cg-sec-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700)).unwrap();

        let file = tmp.join("code-graph.json");
        let s = CodeGraphSettings { enabled: true, ..Default::default() };
        save_at(&file, &s).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);

        // Loose file permissions fail closed.
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_at(&file).is_err());

        // World-writable parent dir fails closed on load and save.
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(load_at(&file).is_err());
        assert!(save_at(&file, &s).is_err());
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700)).unwrap();

        // Symlink target fails closed on load, save, and atomic_write_preserving_parent.
        let target = tmp.join("victim.json");
        fs::write(&target, "KEEP_ME").unwrap();
        let link = tmp.join("link.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(load_at(&link).is_err());
        assert!(save_at(&link, &s).is_err());
        assert!(atomic_write_preserving_parent(&link, b"OVERWRITE", 0o600).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "KEEP_ME");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn wire_json_file_migrates_legacy_code_graph_and_preserves_third_party() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = std::env::temp_dir().join(format!("sd-cg-json-wire-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700)).unwrap();

        // 1. Legacy super-desktop `code-graph` entry is removed and replaced by `super-desktop-code`
        let agy = tmp.join("mcp_config.json");
        fs::write(
            &agy,
            serde_json::to_string_pretty(&json!({
                "mcpServers": {
                    "code-graph": {
                        "command": "/home/u/.local/bin/super-desktop",
                        "args": ["code-graph", "serve"]
                    },
                    "sdsh": {
                        "command": "/home/u/.local/bin/sdsh"
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let exe = "/home/u/.local/bin/super-desktop-client";
        let res = wire_json_file(
            "antigravity",
            "Antigravity",
            &agy,
            "mcpServers",
            json!({ "command": exe, "args": ["code-mcp", "serve"] }),
            exe,
            0o600,
        );
        assert!(res.ok, "{}", res.message);
        let parsed: Value = serde_json::from_str(&fs::read_to_string(&agy).unwrap()).unwrap();
        assert!(parsed.pointer("/mcpServers/code-graph").is_none());
        assert_eq!(
            parsed.pointer("/mcpServers/super-desktop-code/args"),
            Some(&json!(["code-mcp", "serve"]))
        );
        assert!(parsed.pointer("/mcpServers/sdsh").is_some());

        // 2. Unrelated third-party `code-graph` entry is preserved alongside `super-desktop-code`
        let third_party = tmp.join("third_party.json");
        fs::write(
            &third_party,
            serde_json::to_string_pretty(&json!({
                "mcpServers": {
                    "code-graph": {
                        "command": "/usr/local/bin/other-tool",
                        "args": ["serve"]
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let res2 = wire_json_file(
            "claude",
            "Claude Code",
            &third_party,
            "mcpServers",
            json!({ "type": "stdio", "command": exe, "args": ["code-mcp", "serve"], "env": {} }),
            exe,
            0o600,
        );
        assert!(res2.ok, "{}", res2.message);
        let parsed2: Value =
            serde_json::from_str(&fs::read_to_string(&third_party).unwrap()).unwrap();
        assert_eq!(
            parsed2.pointer("/mcpServers/code-graph/command"),
            Some(&json!("/usr/local/bin/other-tool"))
        );
        assert!(parsed2.pointer("/mcpServers/super-desktop-code").is_some());

        let _ = fs::remove_dir_all(&tmp);
    }
}
