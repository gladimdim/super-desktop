//! Native harness lifecycle recording in the shared, GTK-free library.
//! Hooks (`harness-event`) run once per agent tool call, so this module and
//! its platform services must stay std/serde/sha2/libc only.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    os::unix::{fs::OpenOptionsExt, io::AsRawFd},
    path::{Path, PathBuf},
};

pub const LIMIT: u64 = 65536;

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Metadata {
    pub version: u32,
    pub agent: String,
    pub launcher: String,
    pub native_session: String,
    pub title: String,
    pub prompt: String,
    pub status: String,
    pub model: String,
    pub pid: u32,
    pub process_start: String,
    pub emitter: u32,
    pub observed_at_ms: u64,
    pub completion_supported: bool,
    pub completion_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attention_id: Option<String>,
    pub claude_turn: u64,
    pub claude_turn_active: bool,
    /// Claude Code's transcript for `native_session`, from its hooks. Read
    /// only for the terminal's prompt history (`claude_prompts`).
    pub transcript: String,
}

impl Metadata {
    /// Whether this launch's native adapter has reported anything yet.
    ///
    /// `prepare` writes the file and `harness-event init` only stamps the
    /// process identity. Every adapter event after that names a native session
    /// (Claude hooks, the OpenClaw gateway plugin, Pi) or carries the JS
    /// reporter's emitter (OpenCode's load-time idle). A silent adapter — for
    /// example an OpenClaw gateway without the SUPER DESKTOP plugin, or hooks
    /// that never ran — describes nothing, so readers fall back to the typed
    /// prompt and the screen status instead of a blank title and UNKNOWN. Once
    /// the adapter reports, it is authoritative again.
    pub fn adapter_reported(&self) -> bool {
        !self.native_session.is_empty()
            || self.emitter != 0
            || !self.title.is_empty()
            || !self.prompt.is_empty()
    }
}

pub fn root() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state/super-desktop/harness"))
}

/// Claude Code's configuration folder: `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
pub fn claude_config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".claude")))
}

pub fn clean(value: &str) -> String {
    crate::terminal_text::strip_terminal_escapes(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(500)
        .collect()
}

/// Messages a harness injects into the conversation as if the user typed them.
/// Claude Code writes background-task results (`<task-notification>`), slash
/// command echoes, `!` shell input/output, reminders and messages from another
/// Claude Code session (`<cross-session-message>`, and its delivery and idle
/// notices) as "user" turns, and also passes them to the `UserPromptSubmit`
/// hook. None of them is a prompt.
const SYNTHETIC_PROMPT_PREFIXES: &[&str] = &[
    "<task-notification",
    "<system-reminder",
    "<local-command-",
    "<command-name",
    "<command-message",
    "<command-args",
    "<bash-input",
    "<bash-stdout",
    "<bash-stderr",
    "<user-prompt-submit-hook",
    "caveat: the messages below were generated",
    // The hook gets the bare message; the transcript prefaces it.
    "<cross-session-message",
    "another claude session sent a message",
    "[cross-session ",
];

/// True only for text a person submitted as a prompt.
///
/// CARD TITLE INVARIANT (regressed three times): every prompt stored in or
/// read from harness metadata goes through this check, so the card and phone
/// title only ever shows what the user typed. See the "Card titles" section of
/// AGENTS.md before changing it or adding a new prompt source.
pub fn is_user_prompt(text: &str) -> bool {
    let text = text.trim_start();
    if text.is_empty() {
        return false;
    }
    let head: String = text.chars().take(64).collect::<String>().to_lowercase();
    !SYNTHETIC_PROMPT_PREFIXES.iter().any(|prefix| head.starts_with(prefix))
}

/// OpenCode names a session "New session - <ISO timestamp>" ("Child session -
/// …" for subagents) until it generates a real title, and keeps that
/// placeholder when title generation is unavailable. It names nothing the user
/// did, so it is treated as no title: the card falls back to the submitted
/// prompt (see the "Card titles" rules in AGENTS.md).
pub fn is_placeholder_title(agent: &str, title: &str) -> bool {
    if agent != "opencode" {
        return false;
    }
    let title = title.trim();
    if title == "Untitled session" {
        return true;
    }
    let Some(stamp) = ["New session - ", "Child session - "]
        .iter()
        .find_map(|prefix| title.strip_prefix(prefix))
    else {
        return false;
    };
    // Exactly `YYYY-MM-DDTHH:MM:SS.mmmZ`, as OpenCode's own `isDefaultTitle`.
    let shape = "dddd-dd-ddTdd:dd:dd.dddZ";
    stamp.len() == shape.len()
        && stamp.bytes().zip(shape.bytes()).all(|(c, s)| match s {
            b'd' => c.is_ascii_digit(),
            _ => c == s,
        })
}

/// A native title worth showing: never an auto-generated placeholder.
pub fn native_title(agent: &str, title: &str) -> String {
    let title = clean(title);
    if is_placeholder_title(agent, &title) {
        String::new()
    } else {
        title
    }
}

pub fn start_time(pid: u32) -> Option<String> {
    crate::platform::process::start_time(pid)
}

pub fn open_owned_regular(path: &Path) -> Option<(fs::File, fs::Metadata)> {
    use std::os::unix::fs::MetadataExt;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    (meta.is_file() && meta.uid() == unsafe { libc::geteuid() }).then_some((file, meta))
}

pub fn read(path: &Path) -> Option<Metadata> {
    let (file, _) = open_owned_regular(path)?;
    serde_json::from_reader(file.take(LIMIT)).ok()
}
pub fn atomic_write(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    atomic_bytes(path, &serde_json::to_vec(value)?)
}
pub fn atomic_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let rand = crate::control::random_hex(6)
        .unwrap_or_else(|_| format!("{serial}"));
    let temp = path.with_extension(format!("{}-{serial}-{rand}.tmp", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&temp)?;
    if let Err(err) = file.write_all(bytes).and_then(|()| fs::rename(&temp, path)) {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    Ok(())
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn status(value: &str) -> Option<(&'static str, &'static str)> {
    Some(match value {
        "working" => ("WORKING", "● WORKING"),
        "completed" => ("FINISHED", "✓ FINISHED"),
        "idle" => ("IDLE", "● IDLE"),
        "waiting" => ("WAITING", "◌ WAITING"),
        "error" => ("ERROR", "⚠ ERROR"),
        "unknown" => ("UNKNOWN", "? UNKNOWN"),
        _ => return None,
    })
}

/// Hooks only observe. Never return blocking decisions or print prompt data.
pub fn record(kind: &str) {
    if let Err(error) = record_inner(kind) {
        eprintln!("Harness metadata: {error}");
    }
    if matches!(kind, "antigravity" | "codex") {
        println!("{{}}");
    }
}
pub fn record_inner(kind: &str) -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::fs::MetadataExt;
    let Some(raw_path) = std::env::var_os("SD_HARNESS_FILE") else {
        return Ok(());
    };
    let path = PathBuf::from(raw_path);
    let parent = path.parent().ok_or("missing parent")?;
    if Some(parent) != root().as_deref() {
        return Err("invalid metadata path".into());
    }
    let _ = crate::control::private_dir(parent);
    let input: Value = serde_json::from_reader(std::io::stdin().take(LIMIT))?;
    let lock_path = path.with_extension("lock");
    let lock = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(&lock_path)?;
    if !lock.metadata().is_ok_and(|m| m.is_file() && m.uid() == unsafe { libc::geteuid() }) {
        return Err("unsafe metadata lock".into());
    }
    // flock is released when this descriptor closes, including on early return.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut data = read(&path).ok_or("metadata unavailable")?;
    let pid = std::env::var("SD_HARNESS_PID")?.parse::<u32>()?;
    let start = start_time(pid).ok_or("harness exited")?;
    if data.pid != 0 && (data.pid != pid || data.process_start != start) {
        return Err("wrong launch".into());
    }
    data.pid = pid;
    data.process_start = start;
    data.observed_at_ms = now_ms();
    if kind == "init" {
        return Ok(atomic_write(&path, &data)?);
    }
    if kind == "claude" {
        if data.agent != "claude" {
            return Err("wrong adapter".into());
        }
        apply_claude(&mut data, &input);
    } else if kind == "antigravity" {
        if data.agent != "antigravity" {
            return Err("wrong adapter".into());
        }
        apply_antigravity(&mut data, &input);
    } else if kind == "hermes" {
        if data.agent != "hermes" {
            return Err("wrong adapter".into());
        }
        apply_hermes(&mut data, &input);
    } else if kind == "codex" {
        if data.agent != "codex" {
            return Err("wrong adapter".into());
        }
        apply_codex(&mut data, &input);
    } else {
        if kind != data.agent {
            return Err("wrong adapter".into());
        }
        let emitter = input["emitter"].as_u64().unwrap_or(0) as u32;
        if emitter == 0 || (kind != "openclaw" && data.emitter != 0 && data.emitter != emitter) {
            return Ok(());
        }
        data.emitter = emitter;
        apply(&mut data, &input);
    }
    atomic_write(&path, &data)?;
    Ok(())
}

static ATTENTION_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn sync_attention_id(data: &mut Metadata, prev_status: &str) {
    if !matches!(data.status.as_str(), "waiting" | "error") {
        data.attention_id = None;
        return;
    }
    if data.status == prev_status && data.attention_id.is_some() {
        return;
    }
    use sha2::{Digest, Sha256};
    let seq = ATTENTION_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    data.attention_id = Some(format!(
        "{:x}",
        Sha256::digest(format!(
            "attention\0{}\0{}\0{}\0{}\0{}\0{}\0{seq}",
            data.agent,
            data.pid,
            data.process_start,
            data.native_session,
            data.status,
            data.observed_at_ms
        ))
    ));
}

pub fn apply(data: &mut Metadata, event: &Value) {
    let prev_status = data.status.clone();
    if let Some(session) = event["session"].as_str() {
        if !session.is_empty() && data.native_session != session {
            data.native_session = session.into();
            data.transcript.clear();
            data.title.clear();
            data.prompt.clear();
            data.model.clear();
            data.status = "unknown".into();
            data.completion_id = None;
            data.attention_id = None;
            data.completion_supported = false;
            data.claude_turn_active = false;
        }
    }
    if data.agent == "pi" {
        if let Some(path) = event["transcript"]
            .as_str()
            .filter(|p| is_pi_transcript(Path::new(p)))
        {
            data.transcript = path.into();
        }
    }
    if let Some(title) = event["title"].as_str() {
        data.title = native_title(&data.agent, title);
    }
    if let Some(prompt) = event["prompt"].as_str().filter(|p| is_user_prompt(p)) {
        data.prompt = clean(prompt);
    }
    if let Some(model) = event["model"].as_str() {
        data.model = clean(model);
    }
    if let Some(state) = event["status"].as_str().filter(|s| status(s).is_some()) {
        data.completion_id = None;
        if state == "completed" {
            use sha2::{Digest, Sha256};
            if reports_completion(&data.agent)
                && data.completion_supported
                && !data.native_session.is_empty()
            {
                if let Some(turn) = event["completionTurn"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 128)
                {
                    data.completion_id = Some(format!(
                        "{:x}",
                        Sha256::digest(format!(
                            "{}\0{}\0{}\0{}\0{turn}",
                            data.agent, data.pid, data.process_start, data.native_session
                        ))
                    ));
                }
            }
            data.status = if data.completion_id.is_some() {
                "completed"
            } else {
                "unknown"
            }
            .into();
        } else {
            data.status = state.into();
        }
    }
    if reports_completion(&data.agent) && event["completionSupported"] == true {
        data.completion_supported = true;
    }
    sync_attention_id(data, &prev_status);
}

/// Native adapters that report explicit turn completions.
pub fn reports_completion(agent: &str) -> bool {
    matches!(agent, "pi" | "opencode" | "claude" | "codex")
}

pub fn apply_antigravity(data: &mut Metadata, input: &Value) {
    let prev_status = data.status.clone();
    let session = input["conversationId"]
        .as_str()
        .or_else(|| input["session_id"].as_str())
        .unwrap_or("");
    if !session.is_empty() && data.native_session != session {
        data.native_session = session.into();
        data.transcript.clear();
        data.title.clear();
        data.prompt.clear();
        data.model.clear();
        data.status = "unknown".into();
        data.completion_id = None;
        data.attention_id = None;
        data.completion_supported = false;
        data.claude_turn_active = false;
    }
    if let Some(tp) = input["transcriptPath"]
        .as_str()
        .or_else(|| input["transcript"].as_str())
        .filter(|p| is_antigravity_transcript(Path::new(p)))
    {
        data.transcript = tp.into();
    }
    let hook_prompt = input["lastUserInput"]
        .as_str()
        .or_else(|| input["prompt"].as_str())
        .and_then(extract_antigravity_user_request)
        .filter(|p| is_user_prompt(p));
    if let Some(prompt) = hook_prompt {
        data.prompt = clean(&prompt);
    } else if !data.transcript.is_empty() {
        if let Some((prompts, _)) = antigravity_prompts(Path::new(&data.transcript), 1024 * 1024) {
            if let Some(last) = prompts.into_iter().last() {
                data.prompt = clean(&last.text);
            }
        }
    }
    if let Some(model) = input["modelName"]
        .as_str()
        .or_else(|| input["model"].as_str())
        .map(clean)
        .filter(|s| !s.is_empty())
    {
        data.model = model;
    }
    sync_attention_id(data, &prev_status);
}

pub fn apply_hermes(data: &mut Metadata, input: &Value) {
    let prev_status = data.status.clone();
    let hook = input["hook"].as_str().unwrap_or("");
    if let Some(session) = input["session_id"]
        .as_str()
        .or_else(|| input["session"].as_str())
        .filter(|s| !s.is_empty())
    {
        if data.native_session != session {
            data.native_session = session.into();
            data.transcript.clear();
            data.title.clear();
            data.prompt.clear();
            data.model.clear();
            data.status = "unknown".into();
            data.completion_id = None;
            data.attention_id = None;
            data.completion_supported = false;
            data.claude_turn_active = false;
        }
    }
    if let Some(model) = input["model"].as_str().map(clean).filter(|s| !s.is_empty()) {
        data.model = model;
    }
    if let Some(title) = input["title"].as_str() {
        let cleaned = native_title("hermes", title);
        if !cleaned.is_empty() {
            data.title = cleaned;
        }
    }
    match hook {
        "session_start" => {
            data.status = "idle".into();
        }
        "session_reset" => {
            data.prompt.clear();
            data.title.clear();
            data.status = "idle".into();
        }
        "pre_llm" => {
            data.status = "working".into();
            if let Some(prompt) = input["prompt"].as_str().filter(|p| is_user_prompt(p)) {
                data.prompt = clean(prompt);
            }
        }
        "pre_tool" | "post_tool" | "approval_response" => {
            data.status = "working".into();
        }
        "approval_request" => {
            data.status = "waiting".into();
        }
        "post_llm" => {
            data.status = "idle".into();
        }
        "api_error" => {
            data.status = "error".into();
        }
        "session_end" => {
            data.status = "unknown".into();
        }
        _ => {}
    }
    sync_attention_id(data, &prev_status);
}

pub fn apply_claude(data: &mut Metadata, input: &Value) {
    let event = input["hook_event_name"].as_str().unwrap_or("");
    let session = input["session_id"].as_str().unwrap_or("");
    if session.is_empty() || input["agent_id"].as_str().is_some_and(|id| !id.is_empty()) {
        return;
    }
    if !data.native_session.is_empty() && data.native_session != session && event != "SessionStart"
    {
        return;
    }
    if event == "PostModelSwitch" {
        if let Some(model) = input["to_model"].as_str() {
            apply(data, &json!({"session":session,"model":model}));
        }
        return;
    }
    let state = match event {
        "SessionStart" => "idle",
        "Stop" => {
            if data.status == "error" {
                "error"
            } else {
                "idle"
            }
        }
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" | "PostToolUseFailure" | "PreCompact"
        | "PostCompact" => "working",
        "PermissionRequest" => "waiting",
        "StopFailure" => "error",
        "SessionEnd" => "unknown",
        "Notification"
            if input["notification_type"] == "permission_prompt"
                || input["notification_type"] == "elicitation_dialog" =>
        {
            "waiting"
        }
        _ => return,
    };
    let mut patch = json!({"session":session,"status":state});
    // A task notification or other injected turn still starts a turn (status and
    // completion tracking below), but it must never replace the user's prompt.
    // The hook input has no origin field, so the transcript (below) also vetoes
    // text it records as injected, e.g. the usage-limit auto-continuation.
    let submitted = input["prompt"].as_str().filter(|p| event == "UserPromptSubmit" && is_user_prompt(p));
    if let Some(model) = input["model"].as_str() {
        patch["model"] = json!(model);
    }
    if let Some(title) = input["session_name"].as_str() {
        patch["title"] = json!(title);
    }
    if matches!(event, "SessionStart" | "Stop" | "UserPromptSubmit") {
        let scan = input["transcript_path"]
            .as_str()
            .and_then(|path| claude_transcript(Path::new(path), session));
        if let Some(scan) = &scan {
            if let Some(title) = &scan.title {
                patch["title"] = json!(title);
            }
        }
        let injected = |text: &str| scan.as_ref().is_some_and(|scan| scan.injected.contains(&clean(text)));
        if let Some(prompt) = submitted.filter(|p| !injected(p)) {
            patch["prompt"] = json!(prompt);
        } else if event == "SessionStart" || !is_user_prompt(&data.prompt) || injected(&data.prompt) {
            // Resume, or repair a stored prompt that was injected (the transcript
            // record can land after the hook ran, or predates the filter).
            if let Some(prompt) = scan.as_ref().and_then(|scan| scan.prompt.clone()) {
                patch["prompt"] = json!(prompt);
            }
        }
    }
    // Register capability before completion, but never turn resumed history into an alert.
    patch["completionSupported"] = json!(true);
    if event == "Stop" && matches!(data.status.as_str(), "working" | "completed") && data.claude_turn_active
        && input["stop_hook_active"] == false
        && input["last_assistant_message"].as_str().is_some_and(|text| !text.trim().is_empty())
    {
        patch["status"] = json!("completed");
        patch["completionTurn"] = json!(format!("prompt-{}", data.claude_turn));
    }
    apply(data, &patch);
    if let Some(path) = input["transcript_path"].as_str() {
        if data.native_session == session && is_claude_transcript(Path::new(path), session) {
            data.transcript = path.into();
        }
    }
    match event {
        "SessionStart" | "SessionEnd" | "StopFailure" => data.claude_turn_active = false,
        "UserPromptSubmit" => {
            data.claude_turn = data.claude_turn.saturating_add(1);
            data.claude_turn_active = data.claude_turn < u64::MAX;
        }
        _ => {}
    }
}

pub fn apply_codex(data: &mut Metadata, input: &Value) {
    let event = input["hook_event_name"].as_str().unwrap_or("");
    let session = input["session_id"].as_str().unwrap_or("");
    if session.is_empty() || input["agent_id"].as_str().is_some_and(|id| !id.is_empty()) {
        return;
    }
    if !data.native_session.is_empty() && data.native_session != session && event != "SessionStart"
    {
        return;
    }
    let state = match event {
        "SessionStart" | "SessionEnd" => "idle",
        "Stop" => {
            if data.status == "error" {
                "error"
            } else {
                "idle"
            }
        }
        "UserPromptSubmit" | "PreToolUse" | "PostToolUse" => "working",
        "PermissionRequest" => "waiting",
        _ => return,
    };
    let mut patch = json!({"session":session,"status":state,"completionSupported":true});
    if let Some(model) = input["model"].as_str() {
        patch["model"] = json!(model);
    }
    if event == "UserPromptSubmit" {
        if let Some(prompt) = input["prompt"].as_str().filter(|p| is_user_prompt(p)) {
            patch["prompt"] = json!(prompt);
        }
    }
    if event == "Stop"
        && matches!(data.status.as_str(), "working" | "completed" | "waiting")
        && data.claude_turn_active
        && input["stop_hook_active"] != true
        && input["last_assistant_message"]
            .as_str()
            .is_some_and(|text| !text.trim().is_empty())
    {
        let turn = input["turn_id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .map(str::to_owned)
            .unwrap_or_else(|| format!("prompt-{}", data.claude_turn));
        patch["status"] = json!("completed");
        patch["completionTurn"] = json!(turn);
    }
    apply(data, &patch);
    if let Some(path) = input["transcript_path"].as_str() {
        if data.native_session == session && is_antigravity_transcript(Path::new(path)) {
            data.transcript = path.into();
        }
    }
    match event {
        "SessionStart" | "SessionEnd" | "Stop" => data.claude_turn_active = false,
        "UserPromptSubmit" => {
            data.claude_turn = data.claude_turn.saturating_add(1);
            data.claude_turn_active = data.claude_turn < u64::MAX;
        }
        _ => {}
    }
}

/// What the tail of a Claude transcript says about the card's own session.
#[derive(Debug, Default)]
pub struct TranscriptScan {
    pub title: Option<String>,
    /// Last prompt a person submitted.
    pub prompt: Option<String>,
    /// Cleaned text of user turns Claude Code injected itself.
    pub injected: Vec<String>,
}

pub fn claude_transcript(path: &Path, session: &str) -> Option<TranscriptScan> {
    let (mut file, metadata) = open_owned_regular(path)?;
    let (bytes, _) = read_jsonl_tail(&mut file, &metadata, 256 * 1024)?;
    Some(claude_transcript_scan(&bytes, session))
}

/// The last `limit` bytes of a JSON-lines file, from a line start: a read
/// that starts mid-file drops its partial first line. The `bool` is true when
/// older bytes were left unread. `None` when the file cannot be read, or a
/// cut read holds no line break.
pub fn read_jsonl_tail(file: &mut fs::File, meta: &fs::Metadata, limit: u64) -> Option<(Vec<u8>, bool)> {
    let offset = meta.len().saturating_sub(limit);
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut bytes = Vec::new();
    file.take(meta.len() - offset).read_to_end(&mut bytes).ok()?;
    if offset > 0 {
        let start = bytes.iter().position(|b| *b == b'\n')? + 1;
        bytes.drain(..start);
    }
    Some((bytes, offset > 0))
}

/// Each complete line of JSON-lines `bytes` that parses as JSON. An
/// unfinished final line (still being written) and malformed lines are
/// skipped.
pub fn json_lines(bytes: &[u8]) -> impl DoubleEndedIterator<Item = Value> + '_ {
    bytes
        .split_inclusive(|b| *b == b'\n')
        .filter(|line| line.ends_with(b"\n"))
        .filter_map(|line| serde_json::from_slice(line).ok())
}

/// The records of `session`'s own conversation in a Claude transcript: never
/// a sidechain (subagent) record or another session's.
fn claude_session_records<'a>(bytes: &'a [u8], session: &'a str) -> impl Iterator<Item = Value> + 'a {
    json_lines(bytes).filter(move |record| {
        record["isSidechain"] != true && !record["sessionId"].as_str().is_some_and(|id| id != session)
    })
}

#[cfg(test)]
pub fn claude_transcript_records(bytes: &[u8], session: &str) -> (Option<String>, Option<String>) {
    let scan = claude_transcript_scan(bytes, session);
    (scan.title, scan.prompt)
}

pub fn claude_transcript_scan(bytes: &[u8], session: &str) -> TranscriptScan {
    let mut scan = TranscriptScan::default();
    for record in claude_session_records(bytes, session) {
        let text = || claude_record_text(&record);
        if claude_injected(&record) {
            if record["type"] == "user" {
                if let Some(value) = text().filter(|v| !v.trim().is_empty()) {
                    scan.injected.push(clean(&value));
                }
            }
            continue;
        }
        match record["type"].as_str() {
            Some("custom-title") => {
                if let Some(value) = record["customTitle"].as_str() {
                    scan.title = Some(clean(value));
                }
            }
            Some("user") => {
                if let Some(value) = text().filter(|v| is_user_prompt(v)) {
                    scan.prompt = Some(clean(&value));
                }
            }
            _ => {}
        }
    }
    scan
}

/// The text of a transcript record's message (its text parts, joined).
fn claude_record_text(record: &Value) -> Option<String> {
    message_content_text(&record["message"])
}

fn message_content_text(message: &Value) -> Option<String> {
    let content = &message["content"];
    content.as_str().map(str::to_owned).or_else(|| {
        content.as_array().map(|parts| {
            parts
                .iter()
                .filter(|p| p["type"] == "text")
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
    })
}

fn has_parent_component(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
}

fn is_pi_transcript(path: &Path) -> bool {
    path.is_absolute()
        && !has_parent_component(path)
        && path.extension().is_some_and(|ext| ext == "jsonl")
}

fn is_antigravity_transcript(path: &Path) -> bool {
    path.is_absolute()
        && !has_parent_component(path)
        && path.extension().is_some_and(|ext| ext == "jsonl")
}

/// Extract plain user request text from an Antigravity `transcript.jsonl` content field,
/// unwrapping `<USER_REQUEST>...</USER_REQUEST>` when present and dropping context wrappers.
pub fn extract_antigravity_user_request(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(start) = trimmed.find("<USER_REQUEST>") {
        let after = &trimmed[start + "<USER_REQUEST>".len()..];
        let body = after
            .find("</USER_REQUEST>")
            .map(|end| &after[..end])
            .unwrap_or(after);
        let cleaned = body.trim();
        return (!cleaned.is_empty()).then(|| cleaned.to_string());
    }
    if trimmed.contains("<CONTEXT_SUMMARY>") || trimmed.contains("<system-reminder>") {
        return None;
    }
    Some(trimmed.to_string())
}

/// Newer transcripts label turns Claude Code produced itself; a compaction
/// summary is written as a user turn too.
fn claude_injected(record: &Value) -> bool {
    record["isMeta"] == true
        || record["isCompactSummary"] == true
        || record["promptSource"] == "system"
        || matches!(
            record["origin"]["kind"].as_str(),
            Some("task-notification" | "auto-continuation" | "peer")
        )
}

/// A hook's `transcript_path` is kept only when it names this session's own
/// transcript file.
fn is_claude_transcript(path: &Path, session: &str) -> bool {
    path.is_absolute()
        && !has_parent_component(path)
        && !session.is_empty()
        && !session.contains(['/', '\\', '\0'])
        && path.extension().is_some_and(|ext| ext == "jsonl")
        && path.file_stem().is_some_and(|stem| stem == session)
}

/// One prompt a person submitted, with the transcript's own time.
#[derive(Clone, Debug, PartialEq)]
pub struct PromptRecord {
    pub text: String,
    pub at: Option<String>,
}

/// Every prompt of `session` in the last `limit` bytes of its transcript,
/// oldest first; `bool` is true when older records were left unread. Same
/// filters as the card title (`claude_transcript_scan`): sidechains, other
/// sessions, injected turns and anything `is_user_prompt` rejects never count.
pub fn claude_prompts(path: &Path, session: &str, limit: u64) -> Option<(Vec<PromptRecord>, bool)> {
    if !is_claude_transcript(path, session) {
        return None;
    }
    let (mut file, metadata) = open_owned_regular(path)?;
    let (bytes, cut) = read_jsonl_tail(&mut file, &metadata, limit)?;
    Some((claude_prompt_records(&bytes, session), cut))
}

pub fn claude_prompt_records(bytes: &[u8], session: &str) -> Vec<PromptRecord> {
    let mut prompts = Vec::new();
    for record in claude_session_records(bytes, session) {
        if record["type"] != "user" {
            continue;
        }
        if claude_injected(&record) {
            continue;
        }
        let Some(text) = claude_record_text(&record) else {
            continue;
        };
        if is_user_prompt(&text) {
            prompts.push(PromptRecord {
                text: text.trim().to_owned(),
                at: record["timestamp"].as_str().map(str::to_owned),
            });
        }
    }
    prompts
}

fn assistant_message_text(message: &Value) -> Option<String> {
    let content = &message["content"];
    let raw = if let Some(s) = content.as_str() {
        s.to_owned()
    } else if let Some(parts) = content.as_array() {
        parts
            .iter()
            .filter(|p| p["type"] == "text")
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    } else {
        return None;
    };
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Latest non-empty assistant text reply for `session` from the last `limit`
/// bytes of its Claude Code transcript, ignoring sidechains, other sessions,
/// thinking/tool_use blocks, and resetting on a new user turn.
pub fn claude_last_assistant_message(
    path: &Path,
    session: &str,
    limit: u64,
) -> Option<String> {
    if !is_claude_transcript(path, session) {
        return None;
    }
    let (mut file, metadata) = open_owned_regular(path)?;
    let (bytes, _) = read_jsonl_tail(&mut file, &metadata, limit)?;
    claude_last_assistant_message_from_bytes(&bytes, session)
}

pub fn claude_last_assistant_message_from_bytes(bytes: &[u8], session: &str) -> Option<String> {
    let mut last_reply = None;
    for record in claude_session_records(bytes, session) {
        if claude_injected(&record) {
            continue;
        }
        match record["type"].as_str() {
            Some("user") => {
                if claude_record_text(&record).is_some_and(|t| is_user_prompt(&t)) {
                    last_reply = None;
                }
            }
            Some("assistant") => {
                if let Some(reply) = assistant_message_text(&record["message"]) {
                    last_reply = Some(reply);
                }
            }
            _ => {}
        }
    }
    last_reply
}

/// Latest non-empty assistant text reply from the last `limit` bytes of a Pi
/// session transcript JSONL file.
pub fn pi_last_assistant_message(path: &Path, limit: u64) -> Option<String> {
    if !is_pi_transcript(path) {
        return None;
    }
    let (mut file, metadata) = open_owned_regular(path)?;
    let (bytes, _) = read_jsonl_tail(&mut file, &metadata, limit)?;
    pi_last_assistant_message_from_bytes(&bytes)
}

pub fn pi_last_assistant_message_from_bytes(bytes: &[u8]) -> Option<String> {
    let mut last_reply = None;
    for record in json_lines(bytes) {
        if record["type"] != "message" {
            continue;
        }
        match record["message"]["role"].as_str() {
            Some("user") => {
                if message_content_text(&record["message"]).is_some_and(|t| is_user_prompt(&t)) {
                    last_reply = None;
                }
            }
            Some("assistant") => {
                if let Some(reply) = assistant_message_text(&record["message"]) {
                    last_reply = Some(reply);
                }
            }
            _ => {}
        }
    }
    last_reply
}

/// Every user prompt in the last `limit` bytes of a Pi session JSONL file,
/// oldest first, vetted by `is_user_prompt`.
pub fn pi_prompts(path: &Path, limit: u64) -> Option<(Vec<PromptRecord>, bool)> {
    if !is_pi_transcript(path) {
        return None;
    }
    let (mut file, metadata) = open_owned_regular(path)?;
    let (bytes, cut) = read_jsonl_tail(&mut file, &metadata, limit)?;
    Some((pi_prompt_records(&bytes), cut))
}

pub fn pi_prompt_records(bytes: &[u8]) -> Vec<PromptRecord> {
    let mut prompts = Vec::new();
    for record in json_lines(bytes) {
        if record["type"] != "message" || record["message"]["role"] != "user" {
            continue;
        }
        let Some(text) = message_content_text(&record["message"]) else {
            continue;
        };
        if is_user_prompt(&text) {
            prompts.push(PromptRecord {
                text: text.trim().to_owned(),
                at: record["timestamp"].as_str().map(str::to_owned),
            });
        }
    }
    prompts
}

/// Every explicit user prompt in the last `limit` bytes of an Antigravity `transcript.jsonl`
/// file, oldest first, vetted by `is_user_prompt`.
pub fn antigravity_prompts(path: &Path, limit: u64) -> Option<(Vec<PromptRecord>, bool)> {
    if !is_antigravity_transcript(path) {
        return None;
    }
    let (mut file, metadata) = open_owned_regular(path)?;
    let (bytes, cut) = read_jsonl_tail(&mut file, &metadata, limit)?;
    Some((antigravity_prompt_records(&bytes), cut))
}

pub fn antigravity_prompt_records(bytes: &[u8]) -> Vec<PromptRecord> {
    let mut prompts = Vec::new();
    for record in json_lines(bytes) {
        if record["type"] != "USER_INPUT" || record["source"] != "USER_EXPLICIT" {
            continue;
        }
        let raw = record["content"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| record["text"].as_str().map(str::to_owned))
            .or_else(|| message_content_text(&record["message"]));
        let Some(raw) = raw else {
            continue;
        };
        let Some(text) = extract_antigravity_user_request(&raw) else {
            continue;
        };
        if is_user_prompt(&text) {
            prompts.push(PromptRecord {
                text: text.trim().to_owned(),
                at: record["created_at"]
                    .as_str()
                    .or_else(|| record["timestamp"].as_str())
                    .map(str::to_owned),
            });
        }
    }
    prompts
}

#[cfg(test)]
mod tests {
    use super::*;

    const TASK_NOTIFICATION: &str = "<task-notification>\n<task-id>b1bqtqonl</task-id>\n<tool-use-id>toolu_01</tool-use-id>\n<status>completed</status>\n</task-notification>";
    /// A message from another Claude Code session, as the UserPromptSubmit hook
    /// received it (seen in the wild replacing a card's title).
    const PEER_MESSAGE: &str = "<cross-session-message from=\"uds:/run/user/1000/cc-socks/26806.sock\" from-name=\"super-desktop-73\" from-mode=\"bypass\">\nAck. I verified f6141dc on origin/main.\n</cross-session-message>";
    /// The same message as Claude Code's transcript records it.
    const PEER_TRANSCRIPT: &str = "Another Claude session sent a message:\n<cross-session-message from=\"uds:/run/user/1000/cc-socks/26806.sock\" from-name=\"super-desktop-73\" from-mode=\"bypass\">\nAck. I verified f6141dc on origin/main.\n</cross-session-message>";

    #[test]
    fn card_title_ignores_injected_prompt_submissions() {
        let mut metadata = Metadata::default();
        let mut event = |name: &str, extra: Value| {
            let mut value = json!({"hook_event_name":name,"session_id":"own"});
            value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            apply_claude(&mut metadata, &value);
            metadata.clone()
        };
        event("SessionStart", json!({}));
        assert_eq!(event("UserPromptSubmit", json!({"prompt":"Fix the login bug"})).prompt, "Fix the login bug");
        let turn = metadata_turn(&event("Stop", json!({})));
        for injected in [
            TASK_NOTIFICATION,
            "  <task-notification> <task-id>x</task-id>",
            "<system-reminder>Background task finished</system-reminder>",
            "<local-command-stdout>ok</local-command-stdout>",
            "<command-name>/model</command-name>",
            "<bash-input>seq 1 3</bash-input>",
            "<bash-stdout>1 2 3</bash-stdout>",
            "Caveat: The messages below were generated by the user while running local commands.",
            PEER_MESSAGE,
            PEER_TRANSCRIPT,
            "[Cross-session idle notice] super-desktop-73 is idle",
            "[Cross-session delivery notice] held for approval",
            "   ",
        ] {
            let state = event("UserPromptSubmit", json!({"prompt":injected}));
            assert_eq!(state.prompt, "Fix the login bug", "{injected:?} replaced the prompt");
            // The injected turn is still a real turn for status and completion.
            assert_eq!(state.status, "working");
        }
        assert!(metadata_turn(&metadata) > turn);
        // Ordinary prompts that merely contain or start with markup still count.
        for typed in ["<div> is not centered", "Explain <task-notification> tags"] {
            let mut data = Metadata::default();
            apply_claude(&mut data, &json!({"hook_event_name":"UserPromptSubmit","session_id":"own","prompt":typed}));
            assert_eq!(data.prompt, typed);
        }
    }

    fn metadata_turn(metadata: &Metadata) -> u64 {
        metadata.claude_turn
    }

    #[test]
    fn card_title_generic_adapters_drop_injected_prompts() {
        let mut data = Metadata::default();
        apply(&mut data, &json!({"session":"s","prompt":"Real request"}));
        apply(&mut data, &json!({"session":"s","prompt":TASK_NOTIFICATION}));
        assert_eq!(data.prompt, "Real request");
    }

    #[test]
    fn card_title_transcript_skips_injected_user_turns() {
        let records = [
            json!({"type":"user","sessionId":"own","origin":{"kind":"human"},"promptSource":"typed","message":{"content":"My request"}}),
            // Claude Code 2.1.281 shape of a background-task result.
            json!({"type":"user","sessionId":"own","origin":{"kind":"task-notification"},"promptSource":"system","turnOrigin":"task_notification","message":{"content":TASK_NOTIFICATION}}),
            json!({"type":"user","sessionId":"own","origin":{"kind":"auto-continuation"},"promptSource":"system","message":{"content":"Continue"}}),
            // A message from another session (Claude Code 2.1.3xx shape), and the
            // same text without the labels.
            json!({"type":"user","sessionId":"own","isMeta":true,"origin":{"kind":"peer","name":"super-desktop-73"},"promptSource":"system","message":{"content":PEER_TRANSCRIPT}}),
            json!({"type":"user","sessionId":"own","origin":{"kind":"peer"},"message":{"content":"Ack from a peer"}}),
            json!({"type":"user","sessionId":"own","message":{"content":PEER_TRANSCRIPT}}),
            // Older transcripts without origin fields.
            json!({"type":"user","sessionId":"own","message":{"content":TASK_NOTIFICATION}}),
            json!({"type":"user","sessionId":"own","message":{"content":"<local-command-stdout>done</local-command-stdout>"}}),
            json!({"type":"user","sessionId":"own","message":{"content":[{"type":"text","text":"<bash-input>ls</bash-input>"}]}}),
            json!({"type":"user","sessionId":"own","message":{"content":[{"type":"tool_result","content":"noise"}]}}),
            // A compaction summary is written as a plain user turn.
            json!({"type":"user","sessionId":"own","isCompactSummary":true,"message":{"content":"This session is being continued from a previous conversation that ran out of context."}}),
        ];
        let bytes = records.iter().map(|r| format!("{r}\n")).collect::<String>();
        let (_, prompt) = claude_transcript_records(bytes.as_bytes(), "own");
        assert_eq!(prompt.as_deref(), Some("My request"));
        // The prompt history uses the same filters.
        let history = claude_prompt_records(bytes.as_bytes(), "own");
        assert_eq!(history, vec![PromptRecord { text: "My request".into(), at: None }]);
    }

    #[test]
    fn card_title_prompt_history_lists_every_own_prompt_in_full() {
        let records = [
            json!({"type":"user","sessionId":"own","timestamp":"2026-10-07T09:00:00.000Z","message":{"content":"first\n  with two lines"}}),
            json!({"type":"assistant","sessionId":"own","message":{"content":[{"type":"text","text":"answer"}]}}),
            json!({"type":"user","sessionId":"other","message":{"content":"another conversation"}}),
            json!({"type":"user","sessionId":"own","isSidechain":true,"message":{"content":"subagent task"}}),
            json!({"type":"user","sessionId":"own","origin":{"kind":"task-notification"},"message":{"content":"Background done"}}),
            json!({"type":"user","sessionId":"own","timestamp":"2026-10-07T09:05:00.000Z","message":{"content":[{"type":"text","text":"second"},{"type":"image","source":{}}]}}),
        ];
        let bytes = records.iter().map(|r| format!("{r}\n")).collect::<String>() + "{\"type\":\"user\",\"partial";
        let history = claude_prompt_records(bytes.as_bytes(), "own");
        assert_eq!(
            history,
            vec![
                PromptRecord { text: "first\n  with two lines".into(), at: Some("2026-10-07T09:00:00.000Z".into()) },
                PromptRecord { text: "second".into(), at: Some("2026-10-07T09:05:00.000Z".into()) },
            ]
        );
        assert!(is_claude_transcript(Path::new("/h/.claude/projects/x/own.jsonl"), "own"));
        assert!(!is_claude_transcript(Path::new("/h/.claude/projects/x/other.jsonl"), "own"));
        assert!(!is_claude_transcript(Path::new("own.jsonl"), "own"));
    }

    #[test]
    fn card_title_stop_repairs_a_stored_injected_prompt() {
        let dir = std::env::temp_dir().join(format!("sd-title-repair-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let transcript = dir.join("t.jsonl");
        let records = [
            json!({"type":"user","sessionId":"own","origin":{"kind":"human"},"promptSource":"typed","message":{"content":"Rewrite the quest texts"}}),
            json!({"type":"user","sessionId":"own","origin":{"kind":"task-notification"},"promptSource":"system","message":{"content":TASK_NOTIFICATION}}),
        ];
        fs::write(&transcript, records.iter().map(|r| format!("{r}\n")).collect::<String>()).unwrap();
        // Metadata written by an older build that stored the notification, or a
        // message from another session (the prompt a card showed in the wild).
        for stored in [TASK_NOTIFICATION, PEER_MESSAGE] {
            let mut data = Metadata { native_session: "own".into(), prompt: crate::harness_record::clean(stored), ..Default::default() };
            apply_claude(&mut data, &json!({"hook_event_name":"Stop","session_id":"own","transcript_path":transcript}));
            assert_eq!(data.prompt, "Rewrite the quest texts", "{stored:?} was not repaired");
        }
        let mut data = Metadata { native_session: "own".into(), prompt: crate::harness_record::clean(TASK_NOTIFICATION), ..Default::default() };
        apply_claude(&mut data, &json!({"hook_event_name":"Stop","session_id":"own","transcript_path":transcript}));
        // A valid stored prompt is not replaced by the transcript on Stop.
        data.prompt = "Newer typed prompt".into();
        apply_claude(&mut data, &json!({"hook_event_name":"Stop","session_id":"own","transcript_path":transcript}));
        assert_eq!(data.prompt, "Newer typed prompt");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn card_title_hook_defers_to_transcript_for_untagged_injected_text() {
        // Claude Code's auto-continuation after a usage-limit reset reaches the
        // UserPromptSubmit hook as plain text; only the transcript marks it.
        let continuation = "Your claude.ai usage limit has reset. Continue the task you were working on when the limit was reached; do not repeat work.";
        let dir = std::env::temp_dir().join(format!("sd-title-cont-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let transcript = dir.join("t.jsonl");
        let write = |records: &[Value]| {
            fs::write(&transcript, records.iter().map(|r| format!("{r}\n")).collect::<String>()).unwrap();
        };
        let human = json!({"type":"user","sessionId":"own","origin":{"kind":"human"},"promptSource":"typed","message":{"content":"Push the PR"}});
        let auto = json!({"type":"user","sessionId":"own","isMeta":true,"origin":{"kind":"auto-continuation"},"promptSource":"system","message":{"content":continuation}});
        let submit = |data: &mut Metadata, prompt: &str| {
            apply_claude(data, &json!({"hook_event_name":"UserPromptSubmit","session_id":"own","prompt":prompt,"transcript_path":transcript}));
        };
        let mut data = Metadata::default();
        write(&[human.clone()]);
        submit(&mut data, "Push the PR");
        assert_eq!(data.prompt, "Push the PR");
        // Record already written when the hook runs: vetoed immediately.
        write(&[human.clone(), auto.clone()]);
        submit(&mut data, continuation);
        assert_eq!(data.prompt, "Push the PR");
        assert_eq!(data.status, "working");
        // Record written after the hook: Stop repairs it from the transcript.
        let mut late = Metadata::default();
        write(&[human.clone()]);
        submit(&mut late, "Push the PR");
        submit(&mut late, continuation);
        write(&[human, auto]);
        apply_claude(&mut late, &json!({"hook_event_name":"Stop","session_id":"own","transcript_path":transcript}));
        assert_eq!(late.prompt, "Push the PR");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn card_title_pi_and_antigravity_transcript_filtering() {
        let pi_bytes = [
            json!({"type":"session","id":"pi-1"}),
            json!({"type":"message","timestamp":"2026-10-07T09:00:00Z","message":{"role":"user","content":"<task-notification>ignored</task-notification>"}}),
            json!({"type":"message","timestamp":"2026-10-07T09:01:00Z","message":{"role":"user","content":[{"type":"text","text":"Fix Pi session parser"}]}}),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect::<String>();
        assert_eq!(
            pi_prompt_records(pi_bytes.as_bytes()),
            vec![PromptRecord {
                text: "Fix Pi session parser".into(),
                at: Some("2026-10-07T09:01:00Z".into()),
            }]
        );

        let agy_bytes = [
            json!({"type":"USER_INPUT","source":"SYSTEM","content":"<USER_REQUEST>ignore non-explicit</USER_REQUEST>","created_at":"2026-10-07T09:00:00Z"}),
            json!({"type":"USER_INPUT","source":"USER_EXPLICIT","content":"<CONTEXT_SUMMARY>summary</CONTEXT_SUMMARY>","created_at":"2026-10-07T09:01:00Z"}),
            json!({"type":"USER_INPUT","source":"USER_EXPLICIT","content":"wrapper\n<USER_REQUEST>Refactor widget layout</USER_REQUEST>","created_at":"2026-10-07T09:02:00Z"}),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect::<String>();
        assert_eq!(
            antigravity_prompt_records(agy_bytes.as_bytes()),
            vec![PromptRecord {
                text: "Refactor widget layout".into(),
                at: Some("2026-10-07T09:02:00Z".into()),
            }]
        );
    }

    #[test]
    fn apply_hermes_and_antigravity_set_expected_metadata() {
        let mut hermes = Metadata {
            agent: "hermes".into(),
            ..Default::default()
        };
        apply_hermes(&mut hermes, &json!({"hook":"pre_llm","session_id":"h-1","model":"gpt-5","title":"Optimize SQL","prompt":"Tune indexes"}));
        assert_eq!(hermes.native_session, "h-1");
        assert_eq!(hermes.status, "working");
        assert_eq!(hermes.model, "gpt-5");
        assert_eq!(hermes.title, "Optimize SQL");
        assert_eq!(hermes.prompt, "Tune indexes");
        apply_hermes(&mut hermes, &json!({"hook":"approval_request","session_id":"h-1"}));
        assert_eq!(hermes.status, "waiting");
        let first_wait_id = hermes.attention_id.clone().expect("waiting needs attention_id");
        assert_eq!(first_wait_id.len(), 64);
        assert!(first_wait_id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        // Repeated waiting event keeps the same attention_id instead of re-alerting.
        apply_hermes(&mut hermes, &json!({"hook":"approval_request","session_id":"h-1"}));
        assert_eq!(hermes.attention_id.as_deref(), Some(first_wait_id.as_str()));
        apply_hermes(&mut hermes, &json!({"hook":"post_llm","session_id":"h-1"}));
        assert_eq!(hermes.status, "idle");
        assert!(hermes.attention_id.is_none());
        apply_hermes(&mut hermes, &json!({"hook":"api_error","session_id":"h-1"}));
        assert_eq!(hermes.status, "error");
        let error_id = hermes.attention_id.clone().expect("error needs attention_id");
        assert_eq!(error_id.len(), 64);
        assert_ne!(error_id, first_wait_id);

        let mut agy = Metadata {
            agent: "antigravity".into(),
            ..Default::default()
        };
        apply_antigravity(&mut agy, &json!({"conversationId":"conv-1","prompt":"Inspect hooks"}));
        assert_eq!(agy.native_session, "conv-1");
        assert_eq!(agy.status, "unknown");
        assert_eq!(agy.prompt, "Inspect hooks");

        apply_antigravity(
            &mut agy,
            &json!({
                "conversationId": "conv-1",
                "lastUserInput": "wrapper\n<USER_REQUEST>\nFix prompt history\n</USER_REQUEST>",
                "modelName": "gemini-4-neon-high"
            }),
        );
        assert_eq!(agy.prompt, "Fix prompt history");
        assert_eq!(agy.model, "gemini-4-neon-high");

        for injected in [
            TASK_NOTIFICATION,
            "<CONTEXT_SUMMARY>summary</CONTEXT_SUMMARY>",
            "<system-reminder>reminder</system-reminder>",
        ] {
            apply_antigravity(
                &mut agy,
                &json!({"conversationId": "conv-1", "lastUserInput": injected}),
            );
            assert_eq!(agy.prompt, "Fix prompt history", "{injected:?} replaced agy prompt");
        }
    }

    #[test]
    fn claude_and_pi_last_assistant_message_extract_final_text_and_skip_noise() {
        let claude_bytes = [
            json!({"type":"user","sessionId":"own","message":{"content":"First prompt"}}),
            json!({"type":"assistant","sessionId":"own","message":{"content":[{"type":"thinking","thinking":"secret"},{"type":"tool_use","name":"Read"},{"type":"text","text":"First answer"}]}}),
            json!({"type":"user","sessionId":"own","message":{"content":"Second prompt"}}),
            json!({"type":"assistant","sessionId":"other","message":{"content":[{"type":"text","text":"Wrong session"}]}}),
            json!({"type":"assistant","sessionId":"own","isSidechain":true,"message":{"content":[{"type":"text","text":"Sidechain subagent"}]}}),
            json!({"type":"assistant","sessionId":"own","message":{"content":[{"type":"thinking","thinking":"hmm"}]}}),
            json!({"type":"assistant","sessionId":"own","message":{"content":[{"type":"text","text":"Step 1 done."},{"type":"text","text":"All checks pass."}]}}),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect::<String>();
        assert_eq!(
            claude_last_assistant_message_from_bytes(claude_bytes.as_bytes(), "own").as_deref(),
            Some("Step 1 done.\n\nAll checks pass.")
        );

        let reset = format!(
            "{claude_bytes}{}\n",
            json!({"type":"user","sessionId":"own","message":{"content":"Third prompt"}})
        );
        assert_eq!(
            claude_last_assistant_message_from_bytes(reset.as_bytes(), "own"),
            None
        );

        let pi_bytes = [
            json!({"type":"message","message":{"role":"user","content":"Check Pi"}}),
            json!({"type":"message","message":{"role":"assistant","content":[{"type":"thinking","thinking":"x"},{"type":"text","text":"Pi reply ready."}]}}),
        ]
        .iter()
        .map(|v| format!("{v}\n"))
        .collect::<String>();
        assert_eq!(
            pi_last_assistant_message_from_bytes(pi_bytes.as_bytes()).as_deref(),
            Some("Pi reply ready.")
        );
    }

    #[test]
    fn card_title_codex_hook_filters_injected_prompts_and_tracks_completion() {
        let mut data = Metadata {
            version: 1,
            agent: "codex".into(),
            launcher: "codex".into(),
            pid: 42,
            process_start: "100".into(),
            ..Default::default()
        };
        apply_codex(
            &mut data,
            &json!({
                "hook_event_name": "SessionStart",
                "session_id": "codex-sess-1",
                "model": "gpt-5.4",
                "transcript_path": "/home/u/.codex/sessions/2026/12/rollout-1.jsonl"
            }),
        );
        assert_eq!(data.status, "idle");
        assert_eq!(data.model, "gpt-5.4");
        assert!(data.completion_supported);

        apply_codex(
            &mut data,
            &json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "codex-sess-1",
                "prompt": "Fix the failing queue test"
            }),
        );
        assert_eq!(data.status, "working");
        assert_eq!(data.prompt, "Fix the failing queue test");

        // Subagent and injected turns must not overwrite the user's prompt.
        apply_codex(
            &mut data,
            &json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "codex-sess-1",
                "agent_id": "sub-1",
                "prompt": "subagent task"
            }),
        );
        assert_eq!(data.prompt, "Fix the failing queue test");
        apply_codex(
            &mut data,
            &json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "codex-sess-1",
                "prompt": "<task-notification>background done"
            }),
        );
        assert_eq!(data.prompt, "Fix the failing queue test");

        apply_codex(
            &mut data,
            &json!({
                "hook_event_name": "PermissionRequest",
                "session_id": "codex-sess-1"
            }),
        );
        assert_eq!(data.status, "waiting");
        assert!(data.attention_id.is_some());

        apply_codex(
            &mut data,
            &json!({
                "hook_event_name": "Stop",
                "session_id": "codex-sess-1",
                "turn_id": "turn-7",
                "stop_hook_active": false,
                "last_assistant_message": "Fixed and verified."
            }),
        );
        assert_eq!(data.status, "completed");
        assert!(data.completion_id.is_some());
        assert!(data.attention_id.is_none());

        apply_codex(
            &mut data,
            &json!({
                "hook_event_name": "SessionEnd",
                "session_id": "codex-sess-1"
            }),
        );
        assert_eq!(data.status, "idle");
        assert!(data.completion_id.is_none());
    }
}
