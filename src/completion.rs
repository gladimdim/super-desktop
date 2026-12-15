//! Explicit agent completion metadata; never infer completion from terminal silence.
//! Codex rollouts are an internal format: unknown versions fail closed.
use crate::harness_record::{json_lines, read_jsonl_tail};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Completion {
    pub id: String,
    pub supported: bool,
    pub state: String,
    pub completion_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attention: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attention_id: Option<String>,
}

#[derive(Clone, Default)]
struct ParsedTail {
    state: String,
    completion_id: Option<String>,
    attention: Option<String>,
    attention_id: Option<String>,
}

fn unknown(id: &str) -> Completion {
    Completion {
        id: id.into(),
        state: "unknown".into(),
        ..Default::default()
    }
}

fn parse_tail_detail(bytes: &[u8], identity: &str) -> ParsedTail {
    // A partially written newer event could be a new turn or cancellation.
    if !bytes.is_empty() && !bytes.ends_with(b"\n") {
        return ParsedTail {
            state: "unknown".into(),
            ..Default::default()
        };
    }
    let mut state = "unknown";
    let mut completed = None;
    let mut attention: Option<&'static str> = None;
    let mut attention_id: Option<String> = None;
    // Ignore an unfinished final JSON line. Never scan text inside response bodies.
    for (index, record) in json_lines(bytes).enumerate() {
        if record["type"] != "event_msg" {
            continue;
        }
        let event = &record["payload"];
        match event["type"].as_str() {
            Some("task_started" | "turn_started" | "user_message") => {
                state = "working";
                completed = None;
                attention = None;
                attention_id = None;
            }
            // An interrupted turn says nothing about the next state.
            Some("turn_aborted") => {
                state = "unknown";
                completed = None;
                attention = None;
                attention_id = None;
            }
            Some("approval_requested" | "request_user_input") => {
                attention = Some("waiting");
                let turn = event["turn_id"].as_str().unwrap_or("");
                let call = event["call_id"].as_str().unwrap_or("");
                attention_id = Some(format!(
                    "{:x}",
                    Sha256::digest(format!("{identity}\0waiting\0{turn}\0{call}\0{index}"))
                ));
            }
            // Explicit turn failures (Codex >= 0.1xx reports a usage limit as
            // `task_complete` with an `error` object and no final message).
            Some(kind @ ("task_failed" | "error")) => {
                state = "error";
                completed = None;
                attention = Some("error");
                let turn = event["turn_id"].as_str().unwrap_or("");
                attention_id = Some(format!(
                    "{:x}",
                    Sha256::digest(format!("{identity}\0error\0{kind}\0{turn}\0{index}"))
                ));
            }
            Some("task_complete") if event["error"].is_object() => {
                state = "error";
                completed = None;
                attention = Some("error");
                let turn = event["turn_id"].as_str().unwrap_or("");
                attention_id = Some(format!(
                    "{:x}",
                    Sha256::digest(format!("{identity}\0error\0task_complete\0{turn}\0{index}"))
                ));
            }
            Some("task_complete") => {
                state = "unknown";
                completed = None;
                attention = None;
                attention_id = None;
                if let (Some(turn), Some(message)) = (
                    event["turn_id"].as_str(),
                    event["last_agent_message"].as_str(),
                ) {
                    if !turn.is_empty() && turn.len() <= 256 && !message.trim().is_empty() {
                        state = "completed";
                        completed = Some(format!(
                            "{:x}",
                            Sha256::digest(format!("{identity}\0{turn}"))
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    ParsedTail {
        state: state.into(),
        completion_id: completed,
        attention: attention.map(str::to_string),
        attention_id,
    }
}

fn agent_message_item_text(event: &Value) -> Option<String> {
    if event["type"] != "item_completed" || event["item"]["type"] != "AgentMessage" {
        return None;
    }
    let text = event["item"]["content"]
        .as_array()?
        .iter()
        .filter(|part| part["type"] == "text")
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub(crate) fn last_agent_message_for_pid(pid: u32) -> Option<String> {
    let (fd, _) = rollout(pid)?;
    let (mut file, meta) = open_owned(&fd)?;
    let (tail, _) = read_jsonl_tail(&mut file, &meta, 512 * 1024)?;
    last_agent_message_from_tail(&tail)
}

fn last_agent_message_from_tail(bytes: &[u8]) -> Option<String> {
    if !bytes.is_empty() && !bytes.ends_with(b"\n") {
        return None;
    }
    let mut last_message: Option<String> = None;
    let mut fallback_agent_msg: Option<String> = None;
    for record in json_lines(bytes) {
        if record["type"] != "event_msg" {
            continue;
        }
        let event = &record["payload"];
        match event["type"].as_str() {
            Some(
                "task_started" | "turn_started" | "user_message" | "turn_aborted" | "task_failed"
                | "error",
            ) => {
                last_message = None;
                fallback_agent_msg = None;
            }
            Some("item_completed") => {
                if let Some(msg) = agent_message_item_text(event) {
                    fallback_agent_msg = Some(msg);
                }
            }
            Some("task_complete") if event["error"].is_object() => {
                last_message = None;
                fallback_agent_msg = None;
            }
            Some("task_complete") => {
                let explicit = event["last_agent_message"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                last_message = explicit.or_else(|| fallback_agent_msg.take());
            }
            _ => {}
        }
    }
    last_message
}

#[cfg(test)]
fn parse_tail(bytes: &[u8], identity: &str) -> (String, Option<String>) {
    let parsed = parse_tail_detail(bytes, identity);
    (parsed.state, parsed.completion_id)
}

/// Cached `rollout` answers: `(found_at, pane start time, answer)`.
type RolloutEntry = (std::time::Instant, Option<String>, Option<(PathBuf, String)>);
static ROLLOUTS: OnceLock<Mutex<HashMap<u32, RolloutEntry>>> = OnceLock::new();
/// A validated rollout is re-discovered at most this often.
const ROLLOUT_REWALK: std::time::Duration = std::time::Duration::from_secs(5);
/// A pane without a Codex rollout is re-checked at most this often (one
/// card refresh asks up to three times: status, title and prompt).
const ROLLOUT_NEGATIVE: std::time::Duration = std::time::Duration::from_secs(1);

/// Find only the nearest CLI's own open rollout, never "latest file in cwd".
///
/// Cached per pane process: a hit is only reused while the pane process is the
/// same (start time) and the Codex descriptor still links to that rollout,
/// and it is re-walked every few seconds regardless.
fn rollout(pane_pid: u32) -> Option<(PathBuf, String)> {
    let cache = ROLLOUTS.get_or_init(Mutex::default);
    let start = crate::harness_record::start_time(pane_pid);
    if let Some((at, cached_start, answer)) = cache.lock().unwrap().get(&pane_pid) {
        if *cached_start == start {
            match answer {
                Some((fd, identity))
                    if at.elapsed() < ROLLOUT_REWALK
                        && std::fs::read_link(fd)
                            .is_ok_and(|link| link.as_os_str() == identity.as_str()) =>
                {
                    return answer.clone();
                }
                None if at.elapsed() < ROLLOUT_NEGATIVE => return None,
                _ => {}
            }
        }
    }
    let answer = rollout_walk(pane_pid);
    let mut cache = cache.lock().unwrap();
    if cache.len() >= 128 {
        cache.clear();
    }
    cache.insert(pane_pid, (std::time::Instant::now(), start, answer.clone()));
    answer
}

#[cfg(test)]
thread_local! {
    /// `/proc` walks made by this test thread.
    static ROLLOUT_WALKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Don't descend into a Codex process: its tool children may run other agents.
fn rollout_walk(pane_pid: u32) -> Option<(PathBuf, String)> {
    #[cfg(test)]
    ROLLOUT_WALKS.with(|walks| walks.set(walks.get() + 1));
    let mut queue = VecDeque::from([(pane_pid, 0)]);
    let mut visited = HashSet::new();
    while let Some((pid, depth)) = queue.pop_front() {
        if !visited.insert(pid) || visited.len() > 32 {
            return None;
        }
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
        if comm.trim() == "codex" {
            let mut found = HashMap::new();
            for fd in std::fs::read_dir(format!("/proc/{pid}/fd"))
                .ok()?
                .take(512)
                .flatten()
            {
                let Ok(path) = std::fs::read_link(fd.path()) else {
                    continue;
                };
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if name.starts_with("rollout-") && name.ends_with(".jsonl") {
                    found.insert(path.to_string_lossy().into_owned(), fd.path());
                }
            }
            if found.len() != 1 {
                return None;
            }
            return found
                .into_iter()
                .next()
                .map(|(identity, fd)| (fd, identity));
        }
        if depth < 4 {
            let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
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

/// Codex's generated/renamed conversation name, attributed through the live
/// CLI's open rollout. Never guess by cwd, timestamps, or the latest session.
pub(crate) fn session_title(pane_pid: u32) -> Option<String> {
    let (fd, identity) = rollout(pane_pid)?;
    title_for_rollout(&fd, Path::new(&identity))
}

/// `(dev, inode, length, mtime s, mtime ns)`: changes whenever a file does.
type Stamp = (u64, u64, u64, i64, i64);

fn stamp(meta: &std::fs::Metadata) -> Stamp {
    (meta.dev(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec())
}

fn is_proc_fd_path(path: &Path) -> bool {
    let mut comps = path.components();
    matches!(
        (comps.next(), comps.next(), comps.next(), comps.next(), comps.next(), comps.next()),
        (
            Some(std::path::Component::RootDir),
            Some(std::path::Component::Normal(p)),
            Some(std::path::Component::Normal(pid)),
            Some(std::path::Component::Normal(fd_dir)),
            Some(std::path::Component::Normal(fd_num)),
            None,
        ) if p == "proc"
            && fd_dir == "fd"
            && pid.to_str().is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            && fd_num.to_str().is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    )
}

/// A regular file this user owns, opened with its metadata.
fn open_owned(path: &Path) -> Option<(File, std::fs::Metadata)> {
    use std::os::unix::fs::OpenOptionsExt;
    let flags = if is_proc_fd_path(path) {
        libc::O_NONBLOCK | libc::O_CLOEXEC
    } else {
        libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    (meta.is_file() && meta.uid() == unsafe { libc::geteuid() }).then_some((file, meta))
}

/// Memo of a value derived from a file's content, reused while the file's
/// stamp is unchanged. Refreshes re-ask every second; files change rarely.
fn memo<T: Clone>(
    cache: &'static OnceLock<Mutex<HashMap<String, (Stamp, T)>>>,
    key: String,
    stamp: Stamp,
    compute: impl FnOnce() -> T,
) -> T {
    let cache = cache.get_or_init(Mutex::default);
    if let Some((_, value)) = cache.lock().unwrap().get(&key).filter(|(s, _)| *s == stamp) {
        return value.clone();
    }
    let value = compute();
    let mut cache = cache.lock().unwrap();
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(key, (stamp, value.clone()));
    value
}

static SESSION_IDS: OnceLock<Mutex<HashMap<String, (Stamp, Option<String>)>>> = OnceLock::new();
static TITLES: OnceLock<Mutex<HashMap<String, (Stamp, Option<String>)>>> = OnceLock::new();
static PROMPTS: OnceLock<Mutex<HashMap<String, (Stamp, Option<String>)>>> = OnceLock::new();

/// The id of the Codex conversation open in this pane, attributed like
/// `session_title` (the CLI's own rollout, never the latest in a folder).
/// A card stores it so a reboot resumes this exact conversation.
pub(crate) fn session_id(pane_pid: u32) -> Option<String> {
    let (fd, identity) = rollout(pane_pid)?;
    session_id_for_rollout(&fd, Path::new(&identity))
}

/// The `session_meta` id of an interactive rollout.
fn session_id_for_rollout(fd: &Path, identity: &Path) -> Option<String> {
    let (file, meta) = open_owned(fd)?;
    // Keyed on the whole stamp: a rewritten file may carry another header.
    memo(&SESSION_IDS, identity.to_string_lossy().into_owned(), stamp(&meta), || {
        let mut header = Vec::new();
        BufReader::new(file.take(64 * 1024)).read_until(b'\n', &mut header).ok()?;
        if !header.ends_with(b"\n") { return None; }
        let record: Value = serde_json::from_slice(&header).ok()?;
        if record["type"] != "session_meta" || record["payload"]["source"] != "cli" {
            return None;
        }
        record["payload"]["id"].as_str().filter(|id| !id.is_empty()).map(str::to_owned)
    })
}

fn title_for_rollout(fd: &Path, identity: &Path) -> Option<String> {
    let id = session_id_for_rollout(fd, identity)?;
    // Derive CODEX_HOME from this rollout, including nondefault installations.
    let home = identity.ancestors().find(|path| {
        path.file_name().is_some_and(|name| name == "sessions" || name == "archived_sessions")
    })?.parent()?;
    let index_path = home.join("session_index.jsonl");
    let (mut index, meta) = open_owned(&index_path)?;
    let key = format!("{}\0{id}", index_path.display());
    // The append-only index records names separately from raw first prompts.
    // Bound work per refresh, and never interpret an incomplete JSON record.
    memo(&TITLES, key, stamp(&meta), move || {
        let (tail, _) = read_jsonl_tail(&mut index, &meta, 4 * 1024 * 1024)?;
        title_from_index(&tail, &id)
    })
}

fn title_from_index(bytes: &[u8], id: &str) -> Option<String> {
    let record = json_lines(bytes).rev().find(|record| record["id"].as_str() == Some(id))?;
    let clean = crate::harness_record::clean(record["thread_name"].as_str()?);
    (!clean.is_empty()).then(|| clean.chars().take(240).collect())
}

/// The process running in `session`'s pane. The exact `={session}:` target
/// never falls back to tmux's prefix match on another session's name.
pub(crate) fn pane_pid(session: &str) -> Option<u32> {
    let out = std::process::Command::new(crate::tmux::tmux_bin())
        .args(["display-message", "-p", "-t", &format!("={session}:"), "#{pane_pid}"])
        .output()
        .ok()?;
    out.status.success().then_some(())?;
    String::from_utf8(out.stdout).ok()?.trim().parse().ok()
}

/// Read explicit user-message records from the rollout owned by this pane.
/// This is a fallback for sessions opened before input tracking was attached.
pub fn last_user_prompt(session: &str) -> Option<String> {
    last_user_prompt_for_pid(pane_pid(session)?)
}

/// `last_user_prompt` for a pane process the caller already knows.
pub fn last_user_prompt_for_pid(pid: u32) -> Option<String> {
    let (fd, identity) = rollout(pid)?;
    let (mut file, meta) = open_owned(&fd)?;
    // Bounded tail read; incomplete records and all response/tool records are ignored.
    memo(&PROMPTS, identity, stamp(&meta), move || {
        let (tail, _) = read_jsonl_tail(&mut file, &meta, 1024 * 1024)?;
        prompt_from_records(&tail)
    })
}

/// The text a person submitted, from either rollout shape: older Codex logs
/// an `event_msg` of type `user_message`; Codex 0.160 logs only a completed
/// `UserMessage` item. Instructions and environment context Codex adds as
/// `response_item` user messages are neither.
fn user_message_text(record: &Value) -> Option<String> {
    if record["type"] != "event_msg" {
        return None;
    }
    let payload = &record["payload"];
    match payload["type"].as_str()? {
        "user_message" => payload["message"].as_str().map(str::to_owned),
        "item_completed" if payload["item"]["type"] == "UserMessage" => {
            let text = payload["item"]["content"]
                .as_array()?
                .iter()
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            Some(text)
        }
        _ => None,
    }
}

fn prompt_from_records(bytes: &[u8]) -> Option<String> {
    json_lines(bytes).rev().find_map(|record| {
        let text = user_message_text(&record)?;
        (!text.trim().is_empty()).then(|| crate::tmux::truncate_prompt_title(&text))
    })
}

/// Every user message in the last `limit` bytes of the rollout this pane's
/// own Codex CLI holds open, oldest first, with each record's timestamp; the
/// `bool` is true when older records were left unread.
pub(crate) fn user_prompts_for_pid(
    pid: u32,
    limit: u64,
) -> Option<(Vec<crate::harness_record::PromptRecord>, bool)> {
    let (fd, _) = rollout(pid)?;
    let (mut file, meta) = open_owned(&fd)?;
    let (tail, cut) = read_jsonl_tail(&mut file, &meta, limit)?;
    Some((prompt_records(&tail), cut))
}

fn prompt_records(bytes: &[u8]) -> Vec<crate::harness_record::PromptRecord> {
    json_lines(bytes).filter_map(|record| {
        let text = user_message_text(&record)?;
        crate::harness_record::is_user_prompt(&text).then(|| crate::harness_record::PromptRecord {
            text: text.trim().to_owned(),
            at: record["timestamp"].as_str().map(str::to_owned),
        })
    }).collect()
}

/// A rollout's parsed tail, or `None` when it is not an interactive CLI rollout.
type Inspected = Option<ParsedTail>;
static CACHE: OnceLock<Mutex<HashMap<String, (Stamp, Inspected)>>> = OnceLock::new();

pub(crate) fn inspect(id: &str, pid: u32) -> Completion {
    inspect_rollout(id, rollout(pid))
}

/// `inspect` for the rollout `rollout(pane_pid)` already found.
fn inspect_rollout(id: &str, found: Option<(PathBuf, String)>) -> Completion {
    let mut result = unknown(id);
    let Some((fd, identity)) = found else {
        return result;
    };
    let Some((mut file, meta)) = open_owned(&fd) else {
        return result;
    };
    let before = stamp(&meta);
    let parsed = memo(&CACHE, identity.clone(), before, || {
        let mut header = String::new();
        BufReader::new((&mut file).take(64 * 1024))
            .read_line(&mut header)
            .ok()?;
        let header = serde_json::from_str::<Value>(&header).ok()?;
        if header["type"] != "session_meta" || header["payload"]["source"] != "cli" {
            return None;
        }
        let (tail, _) = read_jsonl_tail(&mut file, &meta, 512 * 1024)?;
        // A rollout that changed while it was read is read again next time.
        if file.metadata().ok().map(|after| stamp(&after)) != Some(before) {
            return None;
        }
        Some(parse_tail_detail(&tail, &identity))
    });
    if let Some(parsed) = parsed {
        result.supported = true;
        result.state = parsed.state;
        result.completion_id = parsed.completion_id;
        result.attention = parsed.attention;
        result.attention_id = parsed.attention_id;
    }
    result
}

/// What a `collect_watched` answer depends on besides the tmux inventory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Watched {
    /// `state.json`, each native metadata file (hooks replace it by rename),
    /// and for Codex the rollout, its directory and the CLI's descriptor
    /// (`/proc/<pid>/fd/<n>`), which stops resolving when Codex closes it.
    pub files: Vec<PathBuf>,
    /// Each pane process and native agent process: one exiting, or its PID
    /// being reused, changes the answer.
    pub processes: Vec<u32>,
    /// Sessions whose metadata files (`<session>-<stamp>.json` in
    /// `launch_dir`) are listed: a relaunch in the session adds one.
    pub sessions: Vec<String>,
    pub launch_dir: Option<PathBuf>,
}

/// Completion state of each terminal in `ids`, plus what the answer was read
/// from. While no watched file changes, every watched process lives on and no
/// watched session gains a metadata file, only the tmux inventory can change
/// the answer (for example a pane appearing). The harness directory's own
/// stamp is not watched: every working agent's hooks write there. The bridge's
/// long poll relies on this to avoid running `tmux` every second.
pub fn collect_watched(ids: &[String]) -> (Vec<Completion>, Watched) {
    let mut watch = Watched {
        files: vec![crate::state::get_state_path()],
        launch_dir: crate::harness_record::root(),
        ..Default::default()
    };
    let state = crate::state::load_state();
    // One inventory call, no capture-pane, prompt inspection, or terminal stream changes.
    // The metadata option comes from the same listing: a per-session
    // `show-options -t =<session>` names a pane target, which tmux rejects
    // ("no such session"), so native adapters were never reported.
    let output = std::process::Command::new(crate::tmux::tmux_bin())
        .args(["list-panes", "-a", "-F", PANE_LISTING])
        .output();
    let panes = output
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let terminals = ids
        .iter()
        .map(|id| {
            let Some(terminal) = state.terminals.iter().find(|t| &t.session_name == id) else {
                return unknown(id);
            };
            if !matches!(terminal.agent_type.as_str(), "codex" | "grok") {
                watch.sessions.push(id.clone());
            }
            if let [(pid, option)] = session_panes(&panes, id)[..] {
                watch.processes.push(pid);
                if terminal.agent_type == "codex" {
                    let found = rollout(pid);
                    if let Some((fd, identity)) = &found {
                        let path = PathBuf::from(identity);
                        watch.files.extend(path.parent().map(Path::to_path_buf));
                        watch.files.push(path);
                        watch.files.push(fd.clone());
                        api_state(inspect_rollout(id, found))
                    } else {
                        if !option.is_empty() {
                            watch.files.push(PathBuf::from(option));
                        }
                        let owned = crate::harness_metadata::inspect_option("codex", option)
                            .filter(|metadata| {
                                crate::harness_metadata::owns_pane(metadata, pid)
                                    && metadata.adapter_reported()
                            });
                        if let Some(metadata) = owned {
                            watch.processes.push(metadata.pid);
                            native_completion(id, &metadata)
                        } else {
                            unknown(id)
                        }
                    }
                } else if terminal.agent_type == "grok" {
                    if let Some(found) =
                        crate::grok_session::inspect_completion(pid, terminal.workspace_dir.as_deref())
                    {
                        watch.files.push(found.dir);
                        watch.files.push(found.events_path);
                        api_state(Completion {
                            id: id.clone(),
                            supported: true,
                            state: found.state.into(),
                            completion_id: found.completion_id,
                            attention: found.attention.map(str::to_string),
                            attention_id: found.attention_id,
                        })
                    } else {
                        unknown(id)
                    }
                } else {
                    if !option.is_empty() {
                        watch.files.push(PathBuf::from(option));
                    }
                    let owned = crate::harness_metadata::inspect_option(&terminal.agent_type, option)
                        .filter(|metadata| crate::harness_metadata::owns_pane(metadata, pid));
                    if let Some(metadata) = owned.as_ref().filter(|m| {
                        terminal.agent_type != "opencode" || m.adapter_reported()
                    }) {
                        watch.processes.push(metadata.pid);
                        native_completion(id, metadata)
                    } else if terminal.agent_type == "opencode" {
                        if let Some(db) = crate::tmux::opencode_db_path() {
                            if let Some(wal) = db.to_str().map(|p| PathBuf::from(format!("{p}-wal"))) {
                                watch.files.push(wal);
                            }
                            watch.files.push(db);
                        }
                        api_state(crate::tmux::opencode_v2_completion(
                            id,
                            terminal.agent_session_id.as_deref(),
                        ))
                    } else {
                        unknown(id)
                    }
                }
            } else {
                unknown(id)
            }
        })
        .collect();
    watch.files.sort();
    watch.files.dedup();
    watch.processes.sort_unstable();
    watch.processes.dedup();
    (terminals, watch)
}

/// The completions API only reports `working`, `completed` or `unknown`; a
/// failed turn (shown as ERROR on cards) is not a completion.
fn api_state(mut completion: Completion) -> Completion {
    if completion.state == "error" {
        completion.state = "unknown".into();
    }
    completion
}

/// `list-panes -a` format: session, pane PID and the launch's metadata option,
/// separated by US (absent from session names, PIDs and our metadata paths).
const PANE_LISTING: &str = "#{session_name}\u{1f}#{pane_pid}\u{1f}#{@super_desktop_metadata}";

/// Every pane of `id` in a `PANE_LISTING` listing: (pane PID, metadata option).
/// More than one pane means the session is ambiguous; callers require exactly one.
fn session_panes<'a>(listing: &'a str, id: &str) -> Vec<(u32, &'a str)> {
    listing
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\u{1f}');
            if fields.next()? != id {
                return None;
            }
            Some((fields.next()?.trim().parse().ok()?, fields.next().unwrap_or("").trim()))
        })
        .collect()
}

pub(crate) fn native_completion(id: &str, metadata: &crate::harness_metadata::Metadata) -> Completion {
    let (attention, attention_id) = if matches!(metadata.status.as_str(), "waiting" | "error") {
        (Some(metadata.status.clone()), metadata.attention_id.clone())
    } else {
        (None, None)
    };
    if !crate::harness_record::reports_completion(&metadata.agent) || !metadata.completion_supported {
        return Completion {
            id: id.into(),
            supported: false,
            state: "unknown".into(),
            completion_id: None,
            attention,
            attention_id,
        };
    }
    let state = match metadata.status.as_str() {
        "working" => "working",
        "completed" if metadata.completion_id.is_some() => "completed",
        _ => "unknown",
    };
    Completion {
        id: id.into(),
        supported: true,
        state: state.into(),
        completion_id: if state == "completed" {
            metadata.completion_id.clone()
        } else {
            None
        },
        attention,
        attention_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pane_listing_carries_each_sessions_metadata_option() {
        let listing = "sd_term_a\u{1f}101\u{1f}/state/harness/sd_term_a-1.json\n\
                       sd_term_ab\u{1f}102\u{1f}/state/harness/sd_term_ab-1.json\n\
                       sd_term_split\u{1f}103\u{1f}\n\
                       sd_term_split\u{1f}104\u{1f}\n\
                       sd_term_plain\u{1f}105\u{1f}\n";
        assert_eq!(session_panes(listing, "sd_term_a"), vec![(101, "/state/harness/sd_term_a-1.json")]);
        // Exact names only, and a session without the option has an empty one.
        assert_eq!(session_panes(listing, "sd_term_plain"), vec![(105, "")]);
        // Split panes stay ambiguous for the caller, missing sessions are empty.
        assert_eq!(session_panes(listing, "sd_term_split").len(), 2);
        assert!(session_panes(listing, "sd_term_missing").is_empty());
        assert!(PANE_LISTING.contains("#{@super_desktop_metadata}"));
    }

    #[test]
    fn native_completion_never_promotes_idle_waits_or_errors_to_completed() {
        let mut metadata = crate::harness_metadata::Metadata {
            agent: "pi".into(),
            completion_supported: true,
            completion_id: Some("a".repeat(64)),
            ..Default::default()
        };
        for status in ["idle", "waiting", "error", "unknown"] {
            metadata.status = status.into();
            let event = native_completion("session", &metadata);
            assert!(event.supported);
            assert_eq!(event.state, "unknown");
            assert!(event.completion_id.is_none());
        }
        metadata.status = "completed".into();
        assert_eq!(native_completion("session", &metadata).state, "completed");
        metadata.agent = "opencode".into();
        assert_eq!(native_completion("session", &metadata).state, "completed");
        metadata.agent = "claude".into();
        assert_eq!(native_completion("session", &metadata).state, "completed");
        metadata.agent = "openclaw".into();
        assert!(!native_completion("session", &metadata).supported);
    }
    fn event(kind: &str) -> String {
        format!("{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"{kind}\"}}}}\n")
    }
    /// Codex 0.14x usage-limit turn, as written to the rollout (sanitized).
    const USAGE_LIMIT: &str = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\",\"turn_id\":\"turn-2\",\"last_agent_message\":null,\"error\":{\"message\":\"You\\u2019ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage to purchase more credits or try again at Sep 30th, 2026 11:36 AM.\",\"codex_error_info\":\"usage_limit_exceeded\"},\"started_at\":1790269332,\"completed_at\":1790269333,\"duration_ms\":358}}\n";

    #[test]
    fn codex_failed_turns_are_errors_and_never_completions() {
        let started = event("task_started");
        let (state, id) = parse_tail(format!("{DONE}{started}{USAGE_LIMIT}").as_bytes(), "a");
        assert_eq!((state.as_str(), id), ("error", None));
        for kind in ["error", "task_failed"] {
            assert_eq!(parse_tail(format!("{started}{}", event(kind)).as_bytes(), "a").0, "error");
        }
        // A new prompt after the failure is ordinary work again.
        assert_eq!(parse_tail(format!("{USAGE_LIMIT}{}", event("user_message")).as_bytes(), "a").0, "working");
        // Response text that merely mentions a limit is not an error.
        let talk = DONE.replace("\"Done\"", "\"You hit the usage limit of the rate limit API\"");
        assert_eq!(parse_tail(talk.as_bytes(), "a").0, "completed");
        let message = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"agent_message\",\"message\":\"usage limit error\"}}\n";
        assert_eq!(parse_tail(format!("{started}{message}").as_bytes(), "a").0, "working");
        // An interrupt still reports UNKNOWN, and the phone API keeps its three states.
        assert_eq!(parse_tail(format!("{started}{}", event("turn_aborted")).as_bytes(), "a").0, "unknown");
        let failed = Completion {
            id: "t".into(),
            supported: true,
            state: "error".into(),
            completion_id: None,
            attention: Some("error".into()),
            attention_id: Some("b".repeat(64)),
        };
        let mapped = api_state(failed);
        assert_eq!(mapped.state, "unknown");
        assert_eq!(mapped.attention.as_deref(), Some("error"));

        let wait_log = format!("{started}{}", event("approval_requested"));
        let wait_parsed = parse_tail_detail(wait_log.as_bytes(), "a");
        assert_eq!(wait_parsed.state, "working");
        assert_eq!(wait_parsed.completion_id, None);
        assert_eq!(wait_parsed.attention.as_deref(), Some("waiting"));
        assert!(wait_parsed.attention_id.as_deref().is_some_and(|id| id.len() == 64));

        let err_parsed = parse_tail_detail(format!("{DONE}{started}{USAGE_LIMIT}").as_bytes(), "a");
        assert_eq!(err_parsed.state, "error");
        assert_eq!(err_parsed.attention.as_deref(), Some("error"));
        assert!(err_parsed.attention_id.as_deref().is_some_and(|id| id.len() == 64));
        // A new turn clears attention cleanly.
        let cleared = parse_tail_detail(format!("{wait_log}{}", event("task_started")).as_bytes(), "a");
        assert_eq!(cleared.attention, None);
        assert_eq!(cleared.attention_id, None);
    }

    const DONE: &str = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\",\"turn_id\":\"turn-1\",\"last_agent_message\":\"Done\"}}\n";
    #[test]
    fn only_complete_responses_notify() {
        for kind in [
            "task_started",
            "item_completed",
            "agent_message",
            "turn_aborted",
            "approval_requested",
            "token_count",
        ] {
            assert!(parse_tail(event(kind).as_bytes(), "a").1.is_none());
        }
        assert_eq!(parse_tail(DONE.as_bytes(), "a").0, "completed");
        assert!(parse_tail(DONE.trim_end().as_bytes(), "a").1.is_none());
        assert!(parse_tail(DONE.replace("Done", "").as_bytes(), "a")
            .1
            .is_none());
    }
    #[test]
    fn new_turn_or_abort_clears_completion_and_ids_are_stable() {
        let id = parse_tail(DONE.as_bytes(), "a").1.unwrap();
        assert_eq!(
            parse_tail(DONE.as_bytes(), "a").1.as_deref(),
            Some(id.as_str())
        );
        assert_ne!(
            parse_tail(DONE.as_bytes(), "b").1.as_deref(),
            Some(id.as_str())
        );
        for kind in ["task_started", "user_message", "turn_aborted", "error"] {
            assert!(parse_tail(format!("{DONE}{}", event(kind)).as_bytes(), "a")
                .1
                .is_none());
        }
        assert!(parse_tail(format!("{DONE}{{\"type\":").as_bytes(), "a")
            .1
            .is_none());
    }

    #[test]
    fn live_rollout_child() {
        let Some(path) = std::env::var_os("SD_COMPLETION_TEST_ROLLOUT") else {
            return;
        };
        let _file = File::open(path).unwrap();
        // Rust's test runs on a worker thread; name the process leader, not that thread.
        std::fs::write("/proc/self/comm", "codex").unwrap();
        println!("ROLLOUT_READY");
        let mut byte = [0];
        let _ = std::io::stdin().read(&mut byte);
    }

    #[test]
    fn attributes_real_open_fd_and_refreshes_cached_rollout() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let directory = std::env::temp_dir().join(format!(
            "sd-completion-{}",
            crate::tmux::unique_session_name()
        ));
        let sessions = directory.join("sessions/2026/09/23");
        std::fs::create_dir_all(&sessions).unwrap();
        let path = sessions.join("rollout-fixture.jsonl");
        let header = "{\"type\":\"session_meta\",\"payload\":{\"source\":\"cli\",\"id\":\"own-thread\"}}\n";
        std::fs::write(&path, format!("{header}{DONE}")).unwrap();
        let index = directory.join("session_index.jsonl");
        std::fs::write(&index, concat!(
            "{\"id\":\"own-thread\",\"thread_name\":\"Fix toolbar sizing\"}\n",
            "{\"id\":\"another-thread\",\"thread_name\":\"Wrong conversation\"}\n",
        )).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "completion::tests::live_rollout_child",
                "--nocapture",
            ])
            .env("SD_COMPLETION_TEST_ROLLOUT", &path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        loop {
            assert!(stdout.read_line(&mut line).unwrap() > 0);
            if line.contains("ROLLOUT_READY") {
                break;
            }
            line.clear();
        }
        let walks = || ROLLOUT_WALKS.with(|walks| walks.get());
        let before = walks();
        let first = inspect("test", child.id());
        assert!(first.supported);
        assert_eq!(first.state, "completed");
        assert_eq!(session_title(child.id()).as_deref(), Some("Fix toolbar sizing"));
        let _ = last_user_prompt_for_pid(child.id());
        // Status, title and prompt of one refresh share one /proc walk while
        // the descriptor still links to the same rollout.
        assert_eq!(walks() - before, 1);
        std::fs::OpenOptions::new().append(true).open(&index).unwrap()
            .write_all(b"{\"id\":\"own-thread\",\"thread_name\":\"Renamed conversation\"}\n").unwrap();
        assert_eq!(session_title(child.id()).as_deref(), Some("Renamed conversation"));
        assert_eq!(
            inspect("test", child.id()).completion_id,
            first.completion_id
        );
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(event("task_started").as_bytes())
            .unwrap();
        assert_eq!(inspect("test", child.id()).state, "working");
        std::fs::write(
            &path,
            format!("{}{}", header.replace("cli", "subagent"), DONE),
        )
        .unwrap();
        assert!(!inspect("test", child.id()).supported);
        assert!(session_title(child.id()).is_none(), "subagent metadata must not name the parent terminal");
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn session_titles_require_exact_identity_and_complete_name_records() {
        let records = concat!(
            "{\"id\":\"own\",\"thread_name\":\" First name \"}\n",
            "{\"id\":\"other\",\"thread_name\":\"Do not use this\"}\n",
            "invalid json\n",
            "{\"id\":\"own\",\"thread_name\":\"  Fix\\n toolbar 🛠  \"}\n",
            "{\"id\":\"own\",\"thread_name\":\"Incomplete",
        );
        assert_eq!(title_from_index(records.as_bytes(), "own").as_deref(), Some("Fix toolbar 🛠"));
        assert!(title_from_index(records.as_bytes(), "missing").is_none());
        for newest in [
            "{\"id\":\"own\",\"thread_name\":\" \"}\n",
            "{\"id\":\"own\",\"thread_name\":null}\n",
        ] {
            assert!(title_from_index(format!("{records}\n{newest}").as_bytes(), "own").is_none());
        }
        assert!(title_from_index(b"{\"id\":\"own\",\"title\":\"Raw first prompt\"}\n", "own").is_none());
        let long = serde_json::json!({"id": "own", "thread_name": "🙂".repeat(300)}).to_string() + "\n";
        assert_eq!(title_from_index(long.as_bytes(), "own").unwrap().chars().count(), 240);
    }
}

#[cfg(test)]
mod prompt_tests {
    #[test]
    fn user_messages_win_over_response_text_and_partial_records() {
        let records = concat!(
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"Fix the layout\"}}\n",
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"agent_message\",\"message\":\"# Here is the final response\"}}\n",
            "{\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"partial",
        );
        assert_eq!(super::prompt_from_records(records.as_bytes()).as_deref(), Some("Fix the layout"));
        assert_eq!(super::prompt_from_records(b"# response\n$ tool output\n"), None);
    }

    /// Codex 0.160 rollouts: no `user_message` events, a completed
    /// `UserMessage` item per prompt, and injected instructions as
    /// `response_item` user messages that are never prompts.
    #[test]
    fn current_rollouts_list_every_user_message_item_with_its_time() {
        let records = concat!(
            "{\"timestamp\":\"2026-10-07T06:06:43.008Z\",\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"type\":\"input_text\",\"text\":\"# AGENTS.md instructions\"}]}}\n",
            "{\"timestamp\":\"2026-10-07T06:06:43.339Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"UserMessage\",\"id\":\"a\",\"content\":[{\"type\":\"text\",\"text\":\"check the art\",\"text_elements\":[]}]}}}\n",
            "{\"timestamp\":\"2026-10-07T06:07:00.000Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"AgentMessage\",\"content\":[{\"type\":\"text\",\"text\":\"Done\"}]}}}\n",
            "{\"timestamp\":\"2026-10-07T06:13:25.867Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"UserMessage\",\"id\":\"b\",\"content\":[{\"type\":\"text\",\"text\":\"what about\\nquest step\"}]}}}\n",
            "{\"timestamp\":\"2026-10-07T06:14:00.000Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"older shape\"}}\n",
        );
        let prompts = super::prompt_records(records.as_bytes());
        let texts: Vec<_> = prompts.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, ["check the art", "what about\nquest step", "older shape"]);
        assert_eq!(prompts[0].at.as_deref(), Some("2026-10-07T06:06:43.339Z"));
        assert_eq!(super::prompt_from_records(records.as_bytes()).as_deref(), Some("older shape"));
        let current = records.rsplit_once("{\"timestamp\":\"2026-10-07T06:14").unwrap().0;
        assert_eq!(super::prompt_from_records(current.as_bytes()).as_deref(), Some("what about quest step"));
    }

    #[test]
    fn last_agent_message_reads_completed_turn_and_clears_on_new_or_failed_turn() {
        let started = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_started\"}}\n";
        let item = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"item_completed\",\"item\":{\"type\":\"AgentMessage\",\"content\":[{\"type\":\"text\",\"text\":\"Drafted release notes.\"}]}}}\n";
        let done_explicit = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\",\"turn_id\":\"turn-1\",\"last_agent_message\":\"  Committed and pushed both repos.  \"}}\n";
        let done_no_msg = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\",\"turn_id\":\"turn-2\",\"last_agent_message\":\"\"}}\n";
        let failed = "{\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\",\"turn_id\":\"turn-3\",\"last_agent_message\":null,\"error\":{\"message\":\"limit\"}}}\n";

        assert_eq!(
            super::last_agent_message_from_tail(format!("{started}{item}{done_explicit}").as_bytes())
                .as_deref(),
            Some("Committed and pushed both repos.")
        );
        assert_eq!(
            super::last_agent_message_from_tail(format!("{started}{item}{done_no_msg}").as_bytes())
                .as_deref(),
            Some("Drafted release notes.")
        );
        assert_eq!(
            super::last_agent_message_from_tail(
                format!("{started}{item}{done_explicit}{started}").as_bytes()
            ),
            None
        );
        assert_eq!(
            super::last_agent_message_from_tail(format!("{started}{failed}").as_bytes()),
            None
        );
        // Mid-turn AgentMessage without task_complete must not report early.
        assert_eq!(
            super::last_agent_message_from_tail(format!("{started}{item}").as_bytes()),
            None
        );
    }
}
