//! Pending text belongs to one live pane. A bridge restart discards the queue
//! rather than replaying input whose delivery cannot be established.
use super::*;
use crate::completion::Completion;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Instant;

const MAX_ITEMS: usize = 20;
const MAX_QUEUES: usize = 64;

#[derive(PartialEq, Eq, Clone)]
struct Target {
    pid: u32,
    start: String,
    agent: String,
}

impl Target {
    fn current(id: &str) -> Option<Self> {
        let pid = crate::completion::pane_pid(id)?;
        let start = crate::platform::process::start_time(pid)?;
        let agent = session_meta(id).0;
        Some(Self { pid, start, agent })
    }
    fn live(&self) -> bool {
        crate::platform::process::start_time(self.pid).as_ref() == Some(&self.start)
    }
}

struct Queue {
    target: Target,
    revision: String,
    items: Vec<String>,
    owner: Option<String>,
    worker: bool,
    last_submission: Option<String>,
    reason: &'static str,
    // Completion consumed by the preceding submission. Never reuse it,
    // including after pause/resume or when adding to a drained queue.
    consumed: Option<(String, Instant)>,
}

#[derive(Debug, PartialEq)]
enum Step<'a> {
    Wait,
    Pause(&'static str),
    Submit(&'a str),
}

fn step<'a>(event: &'a Completion, consumed: Option<(&str, Duration)>) -> Step<'a> {
    if let Some(kind) = &event.attention {
        return Step::Pause(if kind == "waiting" {
            "needs_input"
        } else {
            "agent_error"
        });
    }
    if !event.supported {
        return Step::Pause("unsupported_completion");
    }
    if event.state == "working" {
        return Step::Wait;
    }
    let Some(id) = event
        .completion_id
        .as_deref()
        .filter(|s| !s.is_empty() && event.state == "completed")
    else {
        return Step::Pause("unknown_turn");
    };
    if let Some((last, elapsed)) = consumed {
        if last == id {
            return if elapsed > Duration::from_secs(30) {
                Step::Pause("completion_unchanged")
            } else {
                Step::Wait
            };
        }
    }
    Step::Submit(id)
}

impl Queue {
    fn new(target: Target) -> Self {
        Self {
            target,
            revision: random_hex(16),
            items: vec![],
            worker: false,
            last_submission: None,
            owner: None,
            reason: "",
            consumed: None,
        }
    }
    fn view(&self) -> Value {
        json!({"revision":self.revision,"items":self.items,"running":self.owner.is_some(),"reason":self.reason})
    }
    fn pause(&mut self, reason: &'static str) {
        self.owner = None;
        self.last_submission = None;
        self.reason = reason;
        self.revision = random_hex(16);
    }
    fn change(&mut self, body: &Value, caller: &str) -> Result<(), &'static str> {
        if body["revision"].as_str() != Some(self.revision.as_str()) {
            return Err("queue_changed");
        }
        let action = body["action"].as_str().ok_or("invalid_action")?;
        if self.owner.as_deref().is_some_and(|o| o != caller) && action != "pause" {
            return Err("pause_first");
        }
        let index = |name: &str| {
            body[name]
                .as_u64()
                .filter(|i| *i < self.items.len() as u64)
                .map(|i| i as usize)
                .ok_or("invalid_index")
        };
        match action {
            "add" | "edit" => {
                let text = body["text"].as_str().ok_or("invalid_prompt")?.trim();
                if text.len() > 4096
                    || text.chars().any(char::is_control)
                    || text.starts_with(['/', '!'])
                    || !crate::harness_record::is_user_prompt(text)
                {
                    return Err("invalid_prompt");
                }
                if action == "add" {
                    if self.items.len() >= MAX_ITEMS {
                        return Err("queue_full");
                    }
                    if self.items.is_empty() && self.reason == "sent" {
                        self.reason = "";
                    }
                    self.items.push(text.into());
                } else {
                    let i = index("index")?;
                    self.items[i] = text.into();
                }
            }
            "remove" => {
                let i = index("index")?;
                self.items.remove(i);
                if self.items.is_empty() {
                    self.pause("");
                }
            }
            "move" => {
                let (i, to) = (index("index")?, index("to")?);
                let item = self.items.remove(i);
                self.items.insert(to, item);
            }
            "start" if !self.items.is_empty() && self.owner.is_none() => {
                self.owner = Some(caller.into());
                self.reason = "";
            }
            "pause" => self.pause("paused"),
            _ => return Err("invalid_action"),
        }
        self.revision = random_hex(16);
        Ok(())
    }
}

type Shared = Arc<Mutex<Queue>>;
type Registry = HashMap<String, Shared>;
static QUEUES: OnceLock<Mutex<Registry>> = OnceLock::new();

fn queue_for(id: &str, target: Target) -> Option<Shared> {
    let mut queues = QUEUES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(q) = queues.get(id) {
        if q.lock().unwrap_or_else(|e| e.into_inner()).target == target {
            return Some(q.clone());
        }
    }
    queues.retain(|_, q| q.lock().unwrap_or_else(|e| e.into_inner()).target.live());
    if queues.len() >= MAX_QUEUES {
        return None;
    }
    let queue = Arc::new(Mutex::new(Queue::new(target)));
    queues.insert(id.into(), queue.clone());
    Some(queue)
}

fn authorized(hash: &str) -> bool {
    pair_state()
        .lock()
        .map(|mut p| {
            p.refresh();
            p.cfg
                .devices
                .iter()
                .any(|d| d.expires > now_epoch() && security::equal(hash, &d.token_hash))
        })
        .unwrap_or(false)
}

fn submit(id: &str, q: &mut Queue, completion: &str, owner: &str) -> Result<(), &'static str> {
    let _guard = crate::prompt_image::input_guard(id).map_err(|_| "input_busy")?;
    let agent = &q.target.agent;
    let status = inspect_status(id, agent).status;
    if !matches!(status, "IDLE" | "FINISHED") {
        return Err("terminal_busy");
    }
    let mut control = crate::tmux_control::Control::open(id).map_err(|_| "terminal_unavailable")?;
    let pane = control
        .pane_format("#{pane_pid}:#{pane_dead}:#{pane_in_mode}")
        .map_err(|_| "terminal_unavailable")?;
    if pane.trim() != format!("{}:0:0", q.target.pid) || !q.target.live() {
        return Err("session_changed");
    }
    let before = crate::tmux::capture_visible_screen(id).ok_or("terminal_unavailable")?;
    if extract_composer_draft(&before).is_some_and(|s| !s.trim().is_empty()) {
        return Err("draft_present");
    }
    if crate::prompt_history::last(id) != q.last_submission {
        return Err("other_input");
    }
    // A manual prompt or permission request could have arrived while opening
    // the control connection. Check again under the phone input guard.
    let (latest, _) = crate::completion::collect_watched(&[id.to_owned()]);
    if latest.first().map(|event| step(event, None)) != Some(Step::Submit(completion)) {
        return Err("turn_changed");
    }
    if !authorized(owner) {
        return Err("device_revoked");
    }
    // From the first write onward, an error is ambiguous. Never automatically
    // retry this item, even when the next request explicitly resumes the queue.
    let text = q.items.remove(0);
    q.consumed = Some((completion.to_owned(), Instant::now()));
    control.send(&text, false).map_err(|_| "check_delivery")?;
    if crate::tmux::settles_before_enter(agent) {
        crate::tmux::settle_before_enter(Some(&before), || crate::tmux::capture_visible_screen(id));
    }
    if !q.target.live() || !authorized(owner) {
        return Err("check_delivery");
    }
    control.send("", true).map_err(|_| "check_delivery")?;
    crate::prompt_history::record(id, &text);
    q.last_submission = crate::prompt_history::last(id);
    wake_terminal_streams(id);
    Ok(())
}

fn run(id: String, queue: Shared) {
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
        let Some(owner) = q.owner.clone() else {
            q.worker = false;
            return;
        };
        if !authorized(&owner) {
            q.pause("device_revoked");
            continue;
        }
        if Target::current(&id).as_ref() != Some(&q.target) {
            q.pause("session_changed");
            continue;
        }
        let (events, _) = crate::completion::collect_watched(std::slice::from_ref(&id));
        let Some(event) = events.first() else {
            q.pause("unknown_turn");
            continue;
        };
        match step(
            event,
            q.consumed
                .as_ref()
                .map(|(key, t)| (key.as_str(), t.elapsed())),
        ) {
            Step::Wait => (),
            Step::Pause(reason) => q.pause(reason),
            Step::Submit(key) => match submit(&id, &mut q, key, &owner) {
                Err(reason) => q.pause(reason),
                Ok(()) if q.items.is_empty() => q.pause("sent"),
                Ok(()) => q.revision = random_hex(16),
            },
        }
    }
}

pub(super) fn handle(stream: &mut Connection, req: &Request, id: &str) {
    if !require_live_session(stream, req, id, Envelope::Status) {
        return;
    }
    let Some(target) = Target::current(id) else {
        return reply_error(stream, 409, Envelope::Status, "terminal_unavailable");
    };
    if !matches!(
        target.agent.as_str(),
        "codex" | "claude" | "pi" | "opencode" | "grok"
    ) {
        return reply_error(stream, 409, Envelope::Status, "unsupported_agent");
    }
    let Some(queue) = queue_for(id, target) else {
        return reply_error(stream, 429, Envelope::Status, "queue_limit");
    };
    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
    let caller = security::digest(bearer(&req.headers).as_bytes());
    if !authorized(&caller) {
        drop(q);
        return reply_error(stream, 401, Envelope::Status, "not_paired");
    }
    if req.method == "POST" {
        let body = serde_json::from_str(&req.body).unwrap_or(Value::Null);
        if let Err(reason) = q.change(&body, &caller) {
            drop(q);
            let code = if matches!(reason, "queue_changed" | "pause_first") {
                409
            } else {
                400
            };
            return reply_error(stream, code, Envelope::Status, reason);
        }
        if body["action"] == "start" {
            q.last_submission = crate::prompt_history::last(id);
        }
        if q.owner.is_some() && !q.worker {
            let session = id.to_owned();
            let shared = queue.clone();
            q.worker = std::thread::Builder::new()
                .name("prompt-queue".into())
                .spawn(move || run(session, shared))
                .is_ok();
            if !q.worker {
                q.pause("worker_unavailable");
            }
        }
    }
    let view = q.view();
    drop(q);
    reply_json(stream, 200, &view)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn queue() -> Queue {
        Queue::new(Target {
            pid: 1,
            start: "start".into(),
            agent: "codex".into(),
        })
    }
    fn apply(q: &mut Queue, mut cmd: Value) -> Result<(), &'static str> {
        cmd["revision"] = json!(q.revision);
        q.change(&cmd, "phone")
    }
    #[test]
    fn prompt_queue_orders_edits_and_guards_replays() {
        let mut q = queue();
        let first = json!({"revision":q.revision,"action":"add","text":"one","future":true});
        q.change(&first, "phone").unwrap();
        assert_eq!(q.change(&first, "phone"), Err("queue_changed"));
        apply(&mut q, json!({"action":"add","text":"two"})).unwrap();
        apply(&mut q, json!({"action":"move","index":1,"to":0})).unwrap();
        apply(&mut q, json!({"action":"edit","index":1,"text":"three"})).unwrap();
        assert_eq!(q.items, ["two", "three"]);
        apply(&mut q, json!({"action":"remove","index":1})).unwrap();
        assert_eq!(q.items, ["two"]);
        assert!(q.owner.is_none());
        apply(&mut q, json!({"action":"start"})).unwrap();
        assert_eq!(
            q.change(
                &json!({"action":"add","text":"oops","revision":q.revision}),
                "other"
            ),
            Err("pause_first")
        );
        q.change(&json!({"action":"pause","revision":q.revision}), "other")
            .unwrap();
        assert!(q.owner.is_none());
        assert_eq!(q.items, ["two"]);
        assert!(apply(&mut q, json!({"action":"move","index":0,"to":2})).is_err());
    }
    #[test]
    fn prompt_queue_requires_fresh_completion_and_pauses_on_attention() {
        let mut e = Completion {
            supported: true,
            state: "completed".into(),
            completion_id: Some("one".into()),
            ..Default::default()
        };
        assert_eq!(step(&e, None), Step::Submit("one"));
        let last = Some(("one", Duration::from_secs(2)));
        assert_eq!(step(&e, last), Step::Wait);
        assert_eq!(
            step(&e, Some(("one", Duration::from_secs(32)))),
            Step::Pause("completion_unchanged")
        );
        e.state = "working".into();
        assert_eq!(step(&e, last), Step::Wait);
        e.state = "completed".into();
        e.completion_id = Some("two".into());
        assert_eq!(step(&e, last), Step::Submit("two"));
        e.attention = Some("waiting".into());
        assert_eq!(step(&e, last), Step::Pause("needs_input"));
        e.attention = Some("error".into());
        assert_eq!(step(&e, last), Step::Pause("agent_error"));
        e.attention = None;
        e.completion_id = None;
        assert_eq!(step(&e, last), Step::Pause("unknown_turn"));
        e.state = "idle".into();
        assert_eq!(step(&e, last), Step::Pause("unknown_turn"));
        e.supported = false;
        assert_eq!(step(&e, last), Step::Pause("unsupported_completion"));
    }
    #[test]
    fn prompt_queue_limits_and_text_validation() {
        let mut q = queue();
        for text in [
            " ",
            "/exit",
            "! command",
            "multi\nline",
            "ctrl\u{3}",
            "<task-notification>",
            "&".repeat(4097).as_str(),
        ] {
            assert_eq!(
                apply(&mut q, json!({"action":"add","text":text})),
                Err("invalid_prompt")
            );
        }
        for _ in 0..MAX_ITEMS {
            apply(&mut q, json!({"action":"add","text":"Перевір тести"})).unwrap();
        }
        assert_eq!(
            apply(&mut q, json!({"action":"add","text":"one more"})),
            Err("queue_full")
        );
    }
}
