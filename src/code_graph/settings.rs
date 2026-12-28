//! Persistent owner-only Code Graph settings and harness MCP wiring helpers.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

impl Default for CodeGraphSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_projects: BTreeMap::new(),
            harness_input_cost_per_million: BTreeMap::new(),
        }
    }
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
            if target == ck
                || (target.starts_with(&ck)
                    && (ck.ends_with('/') || target.as_bytes().get(ck.len()) == Some(&b'/')))
            {
                if ck.len() > best_len {
                    best_len = ck.len();
                    best_val = v;
                }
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
        home_dir().to_string_lossy().into_owned()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home_dir().join(rest).to_string_lossy().into_owned()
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

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn config_root() -> io::Result<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(home_dir().join(".config")))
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

pub fn connection_config(exe: &Path) -> String {
    serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "code-graph": {
                "command": exe,
                "args": ["code-graph", "serve"]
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

fn atomic_write_text(path: &Path, content: &str, mode: u32) -> io::Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Refusing to write to symlink or non-regular file",
            ));
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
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
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&temp);
    }
    res
}

fn check_json_entry(val: Option<&Value>, exe_str: &str) -> (bool, bool) {
    let Some(entry) = val else {
        return (false, false);
    };
    let is_sd = if let Some(cmd) = entry.get("command").and_then(Value::as_str) {
        let args = entry.get("args").and_then(Value::as_array);
        cmd == exe_str
            || (cmd.contains("super-desktop")
                && args.is_some_and(|a| {
                    a.first().and_then(Value::as_str) == Some("code-graph")
                        && a.get(1).and_then(Value::as_str) == Some("serve")
                }))
    } else if let Some(arr) = entry.get("command").and_then(Value::as_array) {
        let first = arr.first().and_then(Value::as_str).unwrap_or("");
        (first == exe_str || first.contains("super-desktop"))
            && arr.get(1).and_then(Value::as_str) == Some("code-graph")
            && arr.get(2).and_then(Value::as_str) == Some("serve")
    } else {
        false
    };
    (is_sd, !is_sd)
}

pub fn detect_harness_wiring(exe: &Path) -> Vec<HarnessWireStatus> {
    let home = home_dir();
    let exe_str = exe.to_string_lossy();
    let mut out = Vec::new();

    // Antigravity
    let agy_path = home.join(".gemini/config/mcp_config.json");
    let (wired_to_sd, wired_other) = agy_path
        .is_file()
        .then(|| fs::read_to_string(&agy_path).ok())
        .flatten()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .map(|v| check_json_entry(v.pointer("/mcpServers/code-graph"), &exe_str))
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
        .map(|v| check_json_entry(v.pointer("/mcp/code-graph"), &exe_str))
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
        .map(|v| check_json_entry(v.pointer("/mcpServers/code-graph"), &exe_str))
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
        if let Some(block) = extract_toml_section(&text, "mcp_servers.code-graph") {
            let has_cmd = block.contains("super-desktop") && block.contains("\"code-graph\"");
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

fn extract_toml_section<'a>(text: &'a str, section: &str) -> Option<&'a str> {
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
    let new_block = format!(
        "[mcp_servers.code-graph]\ncommand = \"{escaped_exe}\"\nargs = [\"code-graph\", \"serve\"]\nenv_vars = [\"SD_CODE_GRAPH_SESSION\", \"SD_CODE_GRAPH_WORKSPACE\", \"SD_CODE_GRAPH_HARNESS\"]\n"
    );
    let header = "[mcp_servers.code-graph]";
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
        let mut out = String::with_capacity(text.len() + 64);
        out.push_str(&text[..start]);
        out.push_str(&new_block);
        if next_sec < text.len() {
            out.push('\n');
            out.push_str(&text[next_sec..]);
        }
        return out;
    }
    let mut out = text.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(&new_block);
    out
}

const GLOBAL_START: &str = "<!-- code-graph-mcp:start -->";
const GLOBAL_END: &str = "<!-- code-graph-mcp:end -->";
const GLOBAL_RULE_BLOCK: &str = r#"<!-- code-graph-mcp:start -->
## Native Code Graph MCP (Use First When Enabled)

When `code-graph` MCP is enabled for the current repository (opted-in repos have `.codegraphtool/` or a `code-graph` section in their project `AGENTS.md`/`CLAUDE.md`, or `code-graph` tools are active in this terminal), call `code-graph` MCP **before** reading source files with `read_file` or running broad `grep`/`rg` scans. Skip `code-graph` in non-opted-in folders, and if any `code-graph` tool reports that it is disabled or not enabled for this terminal window, do **not** retry it or run the CLI fallback — use normal file/search tools instead.

Replace `rg`/`grep` with `code_search` (grouped by enclosing symbol) and replace full-file `read_file` with `code_outline` + batched `code_slice`. Each enabled repository is strictly isolated in its own gitignored `.codegraphtool/index.sqlite`. Do NOT read schema JSON files first — call these exact signatures directly:
- `code_explore`: `{"query": "<keywords/symbol/path/route>", "mode": "outline|full", "budget_lines": 160, "max_tokens": 2500}`
- `code_search`: `{"pattern": "<regex|literal>", "path": "<subdir/>", "expand": false, "max_tokens": 2500}`
- `code_slice`: `{"targets": ["Type::method", "file:L1-L40"], "max_lines": 220, "max_tokens": 2500}`
- `code_outline`: `{"file": "<path>", "max_symbols": 120}`
- `code_impact`: `{"symbol": "<symbol|file|/api/v1/...>", "depth": 2}`
- `code_trace`: `{"source": "<from>", "target": "<to>", "max_hops": 5}`
- `code_diff_context`: `{"base": "HEAD", "staged": false, "max_tokens": 2500}`
- CLI fallback (only when Code Graph is enabled for this project): `super-desktop code-graph explore "<query>"`

Supports Rust, Godot (`.gd`, `.tscn`, `.gdshader`, `.cs`), Unity (`.cs`, `.prefab`, `.unity`, `.asmdef`, HLSL), Unreal (C++, `UCLASS`/`UFUNCTION`, `.uproject`), TS/JS, Vue/Svelte/Astro, HTML/CSS/SCSS, Python, Go, Java, Kotlin, Scala, Swift, Dart, Zig, Elixir, PHP, Ruby, Lua, SQL, Protobuf, GraphQL, Shell, Terraform, Dockerfile, QML, WGSL/GLSL, and Markdown. The SQLite FTS5 index auto-syncs by `(mtime_ns, size)` — never ask to re-index it.
<!-- code-graph-mcp:end -->"#;

const PROJECT_START: &str = "<!-- super-desktop-code-graph:start -->";
const PROJECT_END: &str = "<!-- super-desktop-code-graph:end -->";
const PROJECT_RULE_BLOCK: &str = r#"<!-- super-desktop-code-graph:start -->
## Codebase Navigation (SUPER DESKTOP Code Graph MCP)

When `code-graph` MCP is enabled in this terminal, query it **before** calling `read_file`, `grep`, or `rg` on source files (if it reports disabled or not enabled for this terminal, skip it and use normal tools without retrying or running the CLI fallback). Replace `rg`/`grep` with `code_search` (grouped by enclosing symbol) and replace full-file `read_file` with `code_outline` + batched `code_slice`. This repository's index is strictly isolated in `.codegraphtool/index.sqlite`. Call these exact signatures directly (no need to read schema JSON files first):
- `code_explore`: `{"query": "<keywords/symbol/path/route>", "mode": "outline|full", "budget_lines": 160, "max_tokens": 2500}`
- `code_search`: `{"pattern": "<regex|literal>", "path": "<subdir/>", "expand": false, "max_tokens": 2500}`
- `code_slice`: `{"targets": ["Type::method", "file:L1-L40"], "max_lines": 220, "max_tokens": 2500}`
- `code_outline`: `{"file": "<path>", "max_symbols": 120}`
- `code_impact`: `{"symbol": "<symbol|file|/api/v1/...>", "depth": 2}`
- `code_trace`: `{"source": "<from>", "target": "<to>", "max_hops": 5}`
- `code_diff_context`: `{"base": "HEAD", "staged": false, "max_tokens": 2500}`
- CLI fallback (only when enabled): `super-desktop code-graph explore "<query>"`
<!-- super-desktop-code-graph:end -->"#;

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
    wire_global_rules_in(&home_dir());
}

pub fn wire_global_rules_in(home: &Path) {
    for (dir_rel, file_rel) in [
        (".gemini/config", ".gemini/config/GEMINI.md"),
        (".config/opencode", ".config/opencode/AGENTS.md"),
        (".claude", ".claude/CLAUDE.md"),
        (".codex", ".codex/AGENTS.md"),
    ] {
        let dir = home.join(dir_rel);
        if !dir.is_dir() {
            continue;
        }
        let target = home.join(file_rel);
        if fs::symlink_metadata(&target).is_ok_and(|m| m.file_type().is_symlink()) {
            continue;
        }
        let prev = fs::read_to_string(&target).unwrap_or_default();
        let next = upsert_marked_block(&prev, GLOBAL_START, GLOBAL_END, GLOBAL_RULE_BLOCK);
        if next != prev {
            let _ = atomic_write_text(&target, &next, 0o644);
        }
    }
}

/// Automatically inject the inline `code-graph` MCP block into a project's `AGENTS.md`
/// (and non-symlink, non-`@AGENTS.md` `CLAUDE.md` if it already exists). Idempotent and
/// refuses to touch `/`, `$HOME`, or non-existent paths. Returns `true` if any file changed.
pub fn ensure_project_instructions(project_dir: &str) -> bool {
    ensure_project_instructions_with_home(project_dir, &home_dir())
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
    if git_root == Path::new("/") || git_root == home || !git_root.is_dir() {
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
        if prev.contains(PROJECT_START) || !prev.contains("code_explore") {
            let next = insert_project_block(&prev);
            if next != prev && atomic_write_text(&agents, &next, 0o644).is_ok() {
                changed = true;
            }
        }
    }

    let claude = git_root.join("CLAUDE.md");
    if let Ok(meta) = fs::symlink_metadata(&claude) {
        if meta.is_file() && !meta.file_type().is_symlink() {
            let prev = fs::read_to_string(&claude).unwrap_or_default();
            if prev.trim() != "@AGENTS.md"
                && (prev.contains(PROJECT_START) || !prev.contains("code_explore"))
            {
                let next = insert_project_block(&prev);
                if next != prev && atomic_write_text(&claude, &next, 0o644).is_ok() {
                    changed = true;
                }
            }
        }
    }
    changed
}

pub fn wire_harnesses(exe: &Path) -> Vec<HarnessWireResult> {
    wire_global_rules();
    let home = home_dir();
    let exe_str = exe.to_string_lossy().into_owned();
    let mut results = Vec::new();

    // Antigravity
    let agy_path = home.join(".gemini/config/mcp_config.json");
    results.push(wire_json_file(
        "antigravity",
        "Antigravity",
        &agy_path,
        "mcpServers",
        json!({ "command": exe_str, "args": ["code-graph", "serve"] }),
        0o600,
    ));

    // OpenCode
    let oc_path = home.join(".config/opencode/opencode.json");
    results.push(wire_json_file(
        "opencode",
        "OpenCode",
        &oc_path,
        "mcp",
        json!({ "type": "local", "command": [exe_str, "code-graph", "serve"], "enabled": true }),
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
            json!({ "type": "stdio", "command": exe_str, "args": ["code-graph", "serve"], "env": {} }),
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
                atomic_write_text(&cx_path, &updated, 0o600)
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
            let s = fs::read_to_string(path)?;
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
        servers_obj.insert("code-graph".into(), entry);
        let serialized = serde_json::to_string_pretty(&root).unwrap() + "\n";
        atomic_write_text(path, &serialized, mode)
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

        let mut s = CodeGraphSettings::default();
        s.enabled = true;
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
    fn toml_upsert_preserves_existing_sections() {
        let orig = "model = \"gpt\"\n\n[mcp_servers.blender]\ncommand = \"uvx\"\n";
        let added = upsert_toml_code_graph(orig, "/usr/bin/super-desktop-client");
        assert!(added.contains("[mcp_servers.blender]"));
        assert!(added.contains("[mcp_servers.code-graph]"));
        assert!(added.contains("command = \"/usr/bin/super-desktop-client\""));
        assert!(added.contains(
            "env_vars = [\"SD_CODE_GRAPH_SESSION\", \"SD_CODE_GRAPH_WORKSPACE\", \"SD_CODE_GRAPH_HARNESS\"]"
        ));

        let replaced = upsert_toml_code_graph(&added, "/home/u/.local/bin/super-desktop");
        assert_eq!(replaced.matches("[mcp_servers.code-graph]").count(), 1);
        assert!(replaced.contains("/home/u/.local/bin/super-desktop"));
        assert!(replaced.contains(
            "env_vars = [\"SD_CODE_GRAPH_SESSION\", \"SD_CODE_GRAPH_WORKSPACE\", \"SD_CODE_GRAPH_HARNESS\"]"
        ));
        assert!(replaced.contains("[mcp_servers.blender]"));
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

        // Global rule block updates cleanly with conditional wording
        let gm = fake_home.join(".gemini/config/GEMINI.md");
        fs::write(&gm, "# Global\n<!-- code-graph-mcp:start -->\nold\n<!-- code-graph-mcp:end -->\n").unwrap();
        wire_global_rules_in(&fake_home);
        let gm_txt = fs::read_to_string(&gm).unwrap();
        assert!(gm_txt.contains("code_explore"));
        assert!(gm_txt.contains("not enabled for this terminal"));
        assert!(!gm_txt.contains("On **every** code"));
        assert!(!gm_txt.contains("\nold\n"));

        // Stale managed project blocks in AGENTS.md and non-@AGENTS.md CLAUDE.md upgrade in-place
        let stale_block = format!(
            "# Stale Repo\n\n{PROJECT_START}\nold `code_explore` only\n{PROJECT_END}\n\nKeep me.\n"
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

        // Symlink target fails closed on load, save, and atomic_write_text.
        let target = tmp.join("victim.json");
        fs::write(&target, "KEEP_ME").unwrap();
        let link = tmp.join("link.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(load_at(&link).is_err());
        assert!(save_at(&link, &s).is_err());
        assert!(atomic_write_text(&link, "OVERWRITE", 0o600).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "KEEP_ME");

        let _ = fs::remove_dir_all(&tmp);
    }
}
