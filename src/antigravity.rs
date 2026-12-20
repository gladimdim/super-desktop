//! Launch options, hook registration, and conversation inspection for the Antigravity CLI.

use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const INLINE_SETTINGS: &str = r#"{"altScreenMode":"never","clearScrollbackOnResize":false}"#;
const TRANSCRIPT_TAIL: u64 = 16 * 1024 * 1024;
const PID_CACHE_HIT_TTL: Duration = Duration::from_secs(2);
const PID_CACHE_MISS_TTL: Duration = Duration::from_secs(1);
const MAX_CACHE_ENTRIES: usize = 128;

type FileStamp = (u64, u64, u64, i64, i64);
type PidCache = HashMap<u32, (Instant, Option<String>, Option<String>)>;
type PromptMemo = HashMap<PathBuf, (FileStamp, Option<String>)>;

static PID_CONV_CACHE: OnceLock<Mutex<PidCache>> = OnceLock::new();
static LATEST_PROMPT_CACHE: OnceLock<Mutex<PromptMemo>> = OnceLock::new();

pub fn is_launcher(agent: &str) -> bool {
    matches!(agent, "agy" | "antigravity")
}

/// Recognize a direct interactive CLI invocation without changing shell wrappers.
pub fn interactive_args(command: &str) -> Option<Vec<String>> {
    if command.contains(['$', '`', '\n', ';', '|', '&', '<', '>', '#', '\\']) {
        return None;
    }
    let args = shlex::split(command)?;
    let executable = Path::new(args.first()?).file_name()?.to_str()?;
    if !is_launcher(executable)
        || args.get(1).is_some_and(|arg| !arg.starts_with('-'))
        || args.iter().skip(1).any(|arg| {
            matches!(
                arg.split('=').next().unwrap_or_default(),
                "-p" | "--print" | "--prompt" | "--version" | "-v" | "--help" | "-h" | "--"
            )
        })
    {
        return None;
    }
    Some(args)
}

/// Apply inline rendering to this launch, when the CLI supports session
/// overrides. A user's explicit settings and older CLIs keep their own mode.
pub fn launch_command(agent: &str, command: &str) -> String {
    with_inline_rendering(agent, command, supports_settings)
}

fn with_inline_rendering(
    agent: &str,
    command: &str,
    supports_settings: impl FnOnce(&str) -> bool,
) -> String {
    if !is_launcher(agent) && !agent.starts_with("custom-") {
        return command.into();
    }
    let Some(args) = interactive_args(command) else {
        return command.into();
    };
    if args
        .iter()
        .any(|arg| arg == "--settings" || arg.starts_with("--settings="))
        || !supports_settings(&args[0])
    {
        return command.into();
    }
    format!("{command} --settings '{INLINE_SETTINGS}'")
}

fn supports_settings(executable: &str) -> bool {
    // agy writes --help to stderr. Merging it this way lets the bounded
    // subprocess reader keep older or misidentified executables from blocking.
    let mut probe = Command::new("sh");
    probe
        .args([
            "-c",
            "exec \"$1\" --help 2>&1",
            "super-desktop-agy",
            executable,
        ])
        .stdin(Stdio::null());
    let Some(output) = crate::workspace_model::bounded_output(probe) else {
        return false;
    };
    let help = String::from_utf8_lossy(&output);
    let has_flag = |flag| {
        help.lines()
            .any(|line| line.split_whitespace().next() == Some(flag))
    };
    has_flag("--settings") && has_flag("--conversation")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HookStatus {
    Connected,
    Missing(&'static str),
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("AGY_DIR")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".gemini/antigravity-cli")))
}

pub fn gemini_config_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".gemini/config"))
}

enum FdLookup {
    Unique(String),
    Ambiguous,
    None,
}

fn is_under_agy_root(path: &Path, home: Option<&Path>) -> bool {
    if let Some(h) = home {
        if path.starts_with(h) {
            return true;
        }
    }
    path.parent()
        .and_then(|parent| parent.parent())
        .and_then(|grandparent| grandparent.file_name())
        .is_some_and(|name| name == "antigravity-cli")
}

fn strip_conversation_suffix(name: &str) -> Option<&str> {
    name.strip_suffix(".db-wal")
        .or_else(|| name.strip_suffix(".db-shm"))
        .or_else(|| name.strip_suffix(".db"))
        .or_else(|| name.strip_suffix(".pb"))
}

fn lookup_conversation_id_from_fd_paths<'a>(
    paths: impl IntoIterator<Item = &'a Path>,
    home: Option<&Path>,
) -> FdLookup {
    let mut presence_ids = HashSet::new();
    let mut conversation_ids = HashSet::new();
    for path in paths {
        if !is_under_agy_root(path, home) {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.ends_with(" (deleted)") {
            continue;
        }
        let Some(parent_name) = path
            .parent()
            .and_then(|parent| parent.file_name())
            .and_then(|s| s.to_str())
        else {
            continue;
        };
        match parent_name {
            "presence" => {
                if let Some(id) = name.strip_suffix(".lock") {
                    if crate::tmux::is_resumable_id(id) {
                        presence_ids.insert(id.to_owned());
                    }
                }
            }
            "conversations" => {
                if let Some(id) = strip_conversation_suffix(name) {
                    if crate::tmux::is_resumable_id(id) {
                        conversation_ids.insert(id.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    if !presence_ids.is_empty() {
        return if presence_ids.len() == 1 {
            FdLookup::Unique(presence_ids.into_iter().next().unwrap())
        } else {
            FdLookup::Ambiguous
        };
    }
    if !conversation_ids.is_empty() {
        return if conversation_ids.len() == 1 {
            FdLookup::Unique(conversation_ids.into_iter().next().unwrap())
        } else {
            FdLookup::Ambiguous
        };
    }
    FdLookup::None
}

#[cfg(test)]
pub fn extract_conversation_id_from_fd_paths<'a>(
    paths: impl IntoIterator<Item = &'a Path>,
    home: Option<&Path>,
) -> Option<String> {
    match lookup_conversation_id_from_fd_paths(paths, home) {
        FdLookup::Unique(id) => Some(id),
        FdLookup::Ambiguous | FdLookup::None => None,
    }
}

pub fn extract_conversation_id_from_args(args: &[String]) -> Option<String> {
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        if let Some(val) = arg
            .strip_prefix("--conversation=")
            .or_else(|| arg.strip_prefix("--resume="))
            .or_else(|| arg.strip_prefix("-r="))
        {
            if crate::tmux::is_resumable_id(val) {
                return Some(val.to_owned());
            }
        } else if matches!(arg.as_str(), "--conversation" | "--resume" | "-r") {
            if let Some(val) = iter.next() {
                if crate::tmux::is_resumable_id(val) {
                    return Some(val.to_owned());
                }
            }
        }
    }
    None
}

fn is_antigravity_process(pid: u32) -> bool {
    if let Ok(comm) = fs::read_to_string(format!("/proc/{pid}/comm")) {
        if is_launcher(comm.trim()) {
            return true;
        }
    }
    if let Ok(exe) = fs::read_link(format!("/proc/{pid}/exe")) {
        if let Some(name) = exe.file_name().and_then(|s| s.to_str()) {
            if is_launcher(name) {
                return true;
            }
        }
    }
    false
}

fn find_antigravity_pid(pane_pid: u32) -> Option<u32> {
    if pane_pid == 0 {
        return None;
    }
    let mut queue = VecDeque::from([(pane_pid, 0usize)]);
    let mut visited = HashSet::new();
    while let Some((pid, depth)) = queue.pop_front() {
        if !visited.insert(pid) || visited.len() > 32 {
            return None;
        }
        if is_antigravity_process(pid) {
            return Some(pid);
        }
        if depth < 4 {
            let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
                .unwrap_or_default();
            for child in children
                .split_whitespace()
                .take(32)
                .filter_map(|s| s.parse().ok())
            {
                queue.push_back((child, depth + 1));
            }
        }
    }
    None
}

pub fn has_live_process_for_pid(pane_pid: u32) -> bool {
    find_antigravity_pid(pane_pid).is_some()
}

fn read_cmdline_args(pid: u32) -> Option<Vec<String>> {
    let bytes = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args: Vec<String> = bytes
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    (!args.is_empty()).then_some(args)
}

fn cache_pid_conversation(pane_pid: u32, start: Option<String>, result: Option<String>) {
    let mut cache = PID_CONV_CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if cache.len() >= MAX_CACHE_ENTRIES {
        cache.clear();
    }
    cache.insert(pane_pid, (Instant::now(), start, result));
}

pub fn find_conversation_id_for_pid_live(pane_pid: u32) -> Option<String> {
    if pane_pid == 0 {
        return None;
    }
    let start = crate::harness_record::start_time(pane_pid);
    let result = find_antigravity_pid(pane_pid).and_then(|agy_pid| {
        let mut paths = Vec::new();
        if let Ok(entries) = fs::read_dir(format!("/proc/{agy_pid}/fd")) {
            for entry in entries.take(512).flatten() {
                if let Ok(target) = fs::read_link(entry.path()) {
                    paths.push(target);
                }
            }
        }
        let home = home_dir();
        match lookup_conversation_id_from_fd_paths(paths.iter().map(PathBuf::as_path), home.as_deref()) {
            FdLookup::Unique(id) => Some(id),
            FdLookup::Ambiguous => None,
            FdLookup::None => read_cmdline_args(agy_pid)
                .and_then(|args| extract_conversation_id_from_args(&args)),
        }
    });
    cache_pid_conversation(pane_pid, start, result.clone());
    result
}

pub fn find_conversation_id_for_pid(pane_pid: u32) -> Option<String> {
    if pane_pid == 0 {
        return None;
    }
    let start = crate::harness_record::start_time(pane_pid);
    {
        let cache = PID_CONV_CACHE
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((at, cached_start, answer)) = cache.get(&pane_pid) {
            if *cached_start == start {
                let ttl = if answer.is_some() {
                    PID_CACHE_HIT_TTL
                } else {
                    PID_CACHE_MISS_TTL
                };
                if at.elapsed() < ttl {
                    return answer.clone();
                }
            }
        }
    }
    find_conversation_id_for_pid_live(pane_pid)
}

pub fn transcript_for_conversation(id: &str) -> Option<PathBuf> {
    let home = home_dir()?;
    transcript_for_conversation_in(&home, id)
}

pub fn transcript_for_conversation_in(home: &Path, id: &str) -> Option<PathBuf> {
    if !crate::tmux::is_resumable_id(id) {
        return None;
    }
    let path = home
        .join("brain")
        .join(id)
        .join(".system_generated/logs/transcript.jsonl");
    path.is_file().then_some(path)
}

pub fn conversation_exists(id: &str) -> bool {
    home_dir().is_some_and(|h| conversation_exists_in(&h, id))
}

pub fn conversation_exists_in(home: &Path, id: &str) -> bool {
    if !crate::tmux::is_resumable_id(id) {
        return false;
    }
    if transcript_for_conversation_in(home, id).is_some()
        || home.join("conversations").join(format!("{id}.db")).is_file()
        || home.join("conversations").join(format!("{id}.pb")).is_file()
    {
        return true;
    }
    let db = home.join("conversation_summaries.db");
    if !db.is_file() {
        return false;
    }
    let esc = crate::tmux::sql_escape(id);
    let sql = format!(
        "SELECT 1 FROM conversation_summaries WHERE conversation_id = '{esc}' LIMIT 1;"
    );
    crate::tmux::sqlite_query(&db, &sql).is_some_and(|out| out.trim() == "1")
}

pub fn summary_title(id: &str) -> Option<String> {
    let db = home_dir()?.join("conversation_summaries.db");
    summary_title_in(&db, id)
}

pub fn summary_title_in(db: &Path, id: &str) -> Option<String> {
    if !crate::tmux::is_resumable_id(id) || !db.is_file() {
        return None;
    }
    let esc = crate::tmux::sql_escape(id);
    let sql = format!(
        "SELECT COALESCE(title, '') FROM conversation_summaries WHERE conversation_id = '{esc}' LIMIT 1;"
    );
    let raw = crate::tmux::sqlite_query(db, &sql)?;
    let title = raw.trim();
    (!title.is_empty() && !crate::harness_record::is_placeholder_title("antigravity", title))
        .then(|| title.to_string())
}

#[cfg(test)]
pub fn prompt_history_in(home: &Path, id: &str, limit: usize) -> Vec<(String, Option<u64>)> {
    let Some(path) = transcript_for_conversation_in(home, id) else {
        return Vec::new();
    };
    prompt_history_at(&path, limit)
}

fn prompt_history_at(path: &Path, limit: usize) -> Vec<(String, Option<u64>)> {
    let Some((records, _)) = crate::harness_record::antigravity_prompts(path, TRANSCRIPT_TAIL) else {
        return Vec::new();
    };
    let mut out: Vec<(String, Option<u64>)> = records
        .into_iter()
        .map(|rec| {
            let ms = rec
                .at
                .as_deref()
                .and_then(crate::prompt_log::parse_iso)
                .and_then(|ms| u64::try_from(ms).ok());
            (rec.text, ms)
        })
        .collect();
    if limit > 0 && out.len() > limit {
        out.drain(..out.len() - limit);
    }
    out
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = fs::metadata(path).ok()?;
    Some((meta.dev(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
}

pub fn latest_prompt(id: &str) -> Option<String> {
    let path = transcript_for_conversation(id)?;
    let stamp = file_stamp(&path)?;
    {
        let cache = LATEST_PROMPT_CACHE
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some((cached_stamp, prompt)) = cache.get(&path) {
            if *cached_stamp == stamp {
                return prompt.clone();
            }
        }
    }
    let prompt = prompt_history_at(&path, 1).pop().map(|(p, _)| p);
    let mut cache = LATEST_PROMPT_CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if cache.len() >= MAX_CACHE_ENTRIES {
        cache.clear();
    }
    cache.insert(path, (stamp, prompt.clone()));
    prompt
}

pub fn hook_status() -> HookStatus {
    let Some(dir) = gemini_config_dir() else {
        return HookStatus::Missing("HOME directory is not set");
    };
    hook_status_in(&dir)
}

pub fn hook_status_in(config_dir: &Path) -> HookStatus {
    let path = config_dir.join("hooks.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return HookStatus::Missing("Prompts & session tracking need the Antigravity hook");
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return HookStatus::Missing("Could not read ~/.gemini/config/hooks.json");
    };
    let installed = val
        .get("super-desktop")
        .and_then(|g| g.get("PreInvocation"))
        .and_then(Value::as_array)
        .is_some_and(|arr| {
            arr.iter().any(|entry| {
                entry
                    .get("command")
                    .and_then(Value::as_str)
                    .is_some_and(|cmd| cmd.contains("harness-event antigravity"))
            })
        });
    if installed {
        HookStatus::Connected
    } else {
        HookStatus::Missing("Prompts & session tracking need the Antigravity hook")
    }
}

pub fn connect_hooks() -> Result<(), String> {
    let config_dir = gemini_config_dir().ok_or_else(|| "HOME directory is not set".to_string())?;
    let exe = std::env::current_exe()
        .map(crate::harness_metadata::event_exe)
        .map_err(|e| format!("locate binary: {e}"))?;
    connect_hooks_in(&config_dir, &exe)
}

pub fn connect_hooks_in(config_dir: &Path, exe: &Path) -> Result<(), String> {
    fs::create_dir_all(config_dir)
        .map_err(|e| format!("create {}: {e}", config_dir.display()))?;
    let hooks_path = config_dir.join("hooks.json");
    let mut root = if hooks_path.exists() {
        let raw = fs::read_to_string(&hooks_path)
            .map_err(|e| format!("read {}: {e}", hooks_path.display()))?;
        if raw.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str::<Value>(&raw)
                .map_err(|e| format!("parse {}: {e}", hooks_path.display()))?
        }
    } else {
        json!({})
    };
    let Some(obj) = root.as_object_mut() else {
        return Err(format!("{} must contain a JSON object", hooks_path.display()));
    };
    let cmd = format!(
        "{} harness-event antigravity",
        crate::harness_metadata::shell_quote(&exe.to_string_lossy())
    );
    obj.insert(
        "super-desktop".into(),
        json!({
            "PreInvocation": [
                {
                    "type": "command",
                    "command": cmd,
                    "timeout": 5
                }
            ]
        }),
    );
    let mut formatted = serde_json::to_string_pretty(&root)
        .map_err(|e| format!("serialize hooks.json: {e}"))?;
    formatted.push('\n');
    crate::harness_record::atomic_bytes(&hooks_path, formatted.as_bytes())
        .map_err(|e| format!("write {}: {e}", hooks_path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn antigravity_inline_rendering_is_launch_scoped_and_capability_gated() {
        let command = "'/path with spaces/agy' --conversation=123";
        let result = with_inline_rendering("antigravity", command, |exe| {
            assert_eq!(exe, "/path with spaces/agy");
            true
        });
        assert_eq!(
            shlex::split(&result).unwrap(),
            [
                "/path with spaces/agy",
                "--conversation=123",
                "--settings",
                r#"{"altScreenMode":"never","clearScrollbackOnResize":false}"#
            ]
        );
        assert_eq!(
            with_inline_rendering("antigravity", command, |_| false),
            command
        );
        assert!(
            with_inline_rendering("custom-test", "antigravity", |_| true).contains("--settings")
        );
    }

    #[test]
    fn antigravity_leaves_custom_settings_and_noninteractive_commands_alone() {
        for command in [
            "agy --settings custom.json",
            "agy --settings=custom.json",
            "agy --print='one shot'",
            "agy --prompt='alias'",
            "agy acp",
            "agy --help",
            "agy; echo done",
            "wrapper agy",
        ] {
            assert_eq!(
                with_inline_rendering("antigravity", command, |_| panic!("unexpected probe")),
                command
            );
        }
    }

    #[test]
    fn antigravity_hooks_connect_preserves_existing_keys_and_summary_title_reads_db() {
        let root = std::env::temp_dir().join(format!(
            "agy-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let cfg = root.join("config");
        fs::create_dir_all(&cfg).unwrap();
        fs::write(
            cfg.join("hooks.json"),
            r#"{"herdr":{"PreInvocation":[{"command":"echo hi","timeout":10,"type":"command"}]}}"#,
        )
        .unwrap();

        assert!(matches!(hook_status_in(&cfg), HookStatus::Missing(_)));
        connect_hooks_in(&cfg, Path::new("/usr/bin/super-desktop-client")).unwrap();
        assert_eq!(hook_status_in(&cfg), HookStatus::Connected);

        let merged: Value =
            serde_json::from_str(&fs::read_to_string(cfg.join("hooks.json")).unwrap()).unwrap();
        assert!(merged.get("herdr").is_some(), "existing hooks must be kept");
        assert!(merged["super-desktop"]["PreInvocation"][0]["command"]
            .as_str()
            .unwrap()
            .contains("harness-event antigravity"));

        let db = root.join("conversation_summaries.db");
        let out = Command::new("sqlite3")
            .arg(&db)
            .arg("CREATE TABLE conversation_summaries (conversation_id TEXT PRIMARY KEY, title TEXT); INSERT INTO conversation_summaries VALUES ('conv-42', 'Refactor terminal layout');")
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(
            summary_title_in(&db, "conv-42").as_deref(),
            Some("Refactor terminal layout")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn extract_conversation_id_from_fd_paths_prefers_unique_presence_then_db() {
        let home = Path::new("/home/u/.gemini/antigravity-cli");
        let p = |s: &str| PathBuf::from(s);

        // Unique presence lock wins alongside other files and conversation_summaries.db.
        let paths = [
            p("/home/u/.gemini/antigravity-cli/conversation_summaries.db"),
            p("/home/u/.gemini/antigravity-cli/media_cas/cas"),
            p("/home/u/.gemini/antigravity-cli/presence/574231aa-fc13-4e63-b736-5728021f8b0e.lock"),
        ];
        assert_eq!(
            extract_conversation_id_from_fd_paths(paths.iter().map(PathBuf::as_path), Some(home))
                .as_deref(),
            Some("574231aa-fc13-4e63-b736-5728021f8b0e")
        );

        // Multiple presence locks fail closed.
        let multi_presence = [
            p("/home/u/.gemini/antigravity-cli/presence/conv-1.lock"),
            p("/home/u/.gemini/antigravity-cli/presence/conv-2.lock"),
        ];
        assert_eq!(
            extract_conversation_id_from_fd_paths(
                multi_presence.iter().map(PathBuf::as_path),
                Some(home)
            ),
            None
        );

        // Multiple presence locks fail closed even when one conversation db is open.
        let ambiguous_presence_with_db = [
            p("/home/u/.gemini/antigravity-cli/presence/conv-1.lock"),
            p("/home/u/.gemini/antigravity-cli/presence/conv-2.lock"),
            p("/home/u/.gemini/antigravity-cli/conversations/conv-1.db"),
        ];
        assert!(matches!(
            lookup_conversation_id_from_fd_paths(
                ambiguous_presence_with_db.iter().map(PathBuf::as_path),
                Some(home)
            ),
            FdLookup::Ambiguous
        ));

        // Single conversation db with wal/shm resolves cleanly.
        let single_db = [
            p("/home/u/.gemini/antigravity-cli/conversations/c1306329-783f-482e-97a9-4729ed9979d9.db"),
            p("/home/u/.gemini/antigravity-cli/conversations/c1306329-783f-482e-97a9-4729ed9979d9.db-wal"),
            p("/home/u/.gemini/antigravity-cli/conversations/c1306329-783f-482e-97a9-4729ed9979d9.db-shm"),
        ];
        assert_eq!(
            extract_conversation_id_from_fd_paths(single_db.iter().map(PathBuf::as_path), Some(home))
                .as_deref(),
            Some("c1306329-783f-482e-97a9-4729ed9979d9")
        );

        // Multiple conversation dbs fail closed.
        let multi_db = [
            p("/home/u/.gemini/antigravity-cli/conversations/conv-a.db"),
            p("/home/u/.gemini/antigravity-cli/conversations/conv-b.db-wal"),
        ];
        assert_eq!(
            extract_conversation_id_from_fd_paths(multi_db.iter().map(PathBuf::as_path), Some(home)),
            None
        );

        // Deleted locks and invalid/traversal IDs are ignored.
        let ignored = [
            p("/home/u/.gemini/antigravity-cli/presence/conv-old.lock (deleted)"),
            p("/home/u/.gemini/antigravity-cli/presence/..lock"),
            p("/home/u/.gemini/antigravity-cli/presence/-bad.lock"),
            p("/tmp/other/presence/conv-foreign.lock"),
        ];
        assert_eq!(
            extract_conversation_id_from_fd_paths(ignored.iter().map(PathBuf::as_path), Some(home)),
            None
        );

        // Falls back to antigravity-cli grandparent name when home is absent.
        let alt = [p("/custom/root/antigravity-cli/presence/conv-alt.lock")];
        assert_eq!(
            extract_conversation_id_from_fd_paths(alt.iter().map(PathBuf::as_path), None).as_deref(),
            Some("conv-alt")
        );
    }

    #[test]
    fn extract_conversation_id_from_args_parses_resume_flags() {
        let args = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            extract_conversation_id_from_args(&args(&["agy", "--conversation", "conv-1"]))
                .as_deref(),
            Some("conv-1")
        );
        assert_eq!(
            extract_conversation_id_from_args(&args(&["agy", "--conversation=conv-2"]))
                .as_deref(),
            Some("conv-2")
        );
        assert_eq!(
            extract_conversation_id_from_args(&args(&["agy", "--resume", "conv-3"])).as_deref(),
            Some("conv-3")
        );
        assert_eq!(
            extract_conversation_id_from_args(&args(&["agy", "--resume=conv-4"])).as_deref(),
            Some("conv-4")
        );
        assert_eq!(
            extract_conversation_id_from_args(&args(&["agy", "-r", "conv-5"])).as_deref(),
            Some("conv-5")
        );
        assert_eq!(
            extract_conversation_id_from_args(&args(&["agy", "-r=conv-6"])).as_deref(),
            Some("conv-6")
        );
        assert_eq!(
            extract_conversation_id_from_args(&args(&["agy", "--conversation", "../escape"])),
            None
        );
        assert_eq!(
            extract_conversation_id_from_args(&args(&["agy", "--conversation", "-flag"])),
            None
        );
        assert_eq!(
            extract_conversation_id_from_args(&args(&["agy", "--model", "gemini"])),
            None
        );
    }

    #[test]
    fn conversation_exists_and_prompt_history_cover_db_and_large_transcripts() {
        let root = std::env::temp_dir().join(format!(
            "agy-large-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        let conv_dir = root.join("conversations");
        fs::create_dir_all(&conv_dir).unwrap();
        fs::write(conv_dir.join("db-only-1.db"), b"").unwrap();
        assert!(conversation_exists_in(&root, "db-only-1"));
        assert!(!conversation_exists_in(&root, "missing-1"));

        let id = "large-conv-1";
        let log_dir = root.join("brain").join(id).join(".system_generated/logs");
        fs::create_dir_all(&log_dir).unwrap();
        let mut content = format!(
            "{}\n",
            json!({
                "type": "USER_INPUT",
                "source": "USER_EXPLICIT",
                "created_at": "2026-12-20T08:00:00Z",
                "content": "<USER_REQUEST>\nInitial prompt well past 256 KiB\n</USER_REQUEST>"
            })
        );
        let filler = format!(
            "{}\n",
            json!({"type": "GENERIC", "source": "MODEL", "content": "x".repeat(4000)})
        );
        for _ in 0..80 {
            content.push_str(&filler);
        }
        assert!(content.len() > 256 * 1024);
        fs::write(log_dir.join("transcript.jsonl"), content.as_bytes()).unwrap();

        let history = prompt_history_in(&root, id, 10);
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].0, "Initial prompt well past 256 KiB");
        assert!(history[0].1.is_some());

        let _ = fs::remove_dir_all(&root);
    }
}
