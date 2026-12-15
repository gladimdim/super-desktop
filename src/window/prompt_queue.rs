//! Per-terminal prompt queue panel for local AI cards.
//!
//! Pending text lives in memory in the desktop process and is never written to
//! prompt history or card titles until actually submitted to the live pane.
use super::*;
use crate::completion::Completion;
use crate::tmux;
use gtk4::TextView;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

const MAX_ITEMS: usize = 20;
const MAX_QUEUES: usize = 64;
const MIN: (i32, i32) = (360, 320);

thread_local! {
    static PANELS: crate::floating_panel::CardPanels = crate::floating_panel::CardPanels::new((480, 540), MIN);
}

pub(crate) fn supported(agent: &str) -> bool {
    matches!(agent, "codex" | "claude" | "pi" | "opencode" | "grok")
}

#[derive(PartialEq, Eq, Clone, Debug)]
struct Target {
    pid: u32,
    start: String,
    agent: String,
    command: String,
}

impl Target {
    fn current(id: &str, agent: &str, command: &str) -> Option<Self> {
        let pid = crate::completion::pane_pid(id)?;
        let start = crate::platform::process::start_time(pid)?;
        Some(Self {
            pid,
            start,
            agent: agent.to_string(),
            command: command.to_string(),
        })
    }

    fn live(&self) -> bool {
        crate::platform::process::start_time(self.pid).as_deref() == Some(self.start.as_str())
    }
}

#[derive(Debug, PartialEq, Eq)]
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

fn validate_item(raw: &str) -> Result<String, &'static str> {
    let text = raw.trim();
    if text.is_empty()
        || text.len() > 4096
        || text.chars().any(char::is_control)
        || text.starts_with(['/', '!'])
        || !crate::harness_record::is_user_prompt(text)
    {
        return Err("Enter 1–4096 bytes of plain prompt text (no leading / or !, no control chars).");
    }
    Ok(text.to_string())
}

struct Queue {
    target: Target,
    items: Vec<String>,
    running: bool,
    worker: bool,
    last_submission: Option<String>,
    reason: &'static str,
    consumed: Option<(String, Instant)>,
}

impl Queue {
    fn new(target: Target) -> Self {
        Self {
            target,
            items: Vec::new(),
            running: false,
            worker: false,
            last_submission: None,
            reason: "",
            consumed: None,
        }
    }

    fn snapshot(&self) -> (Vec<String>, bool, &'static str) {
        (self.items.clone(), self.running, self.reason)
    }

    fn add(&mut self, raw: &str) -> Result<(), &'static str> {
        let text = validate_item(raw)?;
        if self.items.len() >= MAX_ITEMS {
            return Err("Queue is full (20 items max).");
        }
        if self.items.is_empty() && self.reason == "sent" {
            self.reason = "";
        }
        self.items.push(text);
        Ok(())
    }

    fn edit(&mut self, index: usize, raw: &str) -> Result<(), &'static str> {
        if index >= self.items.len() {
            return Err("Queued item no longer exists.");
        }
        let text = validate_item(raw)?;
        self.items[index] = text;
        Ok(())
    }

    fn remove(&mut self, index: usize) -> Result<(), &'static str> {
        if index >= self.items.len() {
            return Err("Queued item no longer exists.");
        }
        self.items.remove(index);
        if self.items.is_empty() {
            self.pause("");
        }
        Ok(())
    }

    fn move_item(&mut self, index: usize, to: usize) -> Result<(), &'static str> {
        if index >= self.items.len() || to >= self.items.len() {
            return Err("Invalid queue position.");
        }
        let item = self.items.remove(index);
        self.items.insert(to, item);
        Ok(())
    }

    fn clear(&mut self) {
        self.items.clear();
        self.pause("");
    }

    fn start(&mut self, session: &str) -> Result<(), &'static str> {
        if self.items.is_empty() {
            return Err("Add at least one prompt before starting.");
        }
        if !self.running {
            self.running = true;
            self.reason = "";
            self.last_submission = crate::prompt_history::last(session);
        }
        Ok(())
    }

    fn pause(&mut self, reason: &'static str) {
        self.running = false;
        self.last_submission = None;
        self.reason = reason;
    }
}

type Shared = Arc<Mutex<Queue>>;
type Registry = HashMap<String, Shared>;
static QUEUES: OnceLock<Mutex<Registry>> = OnceLock::new();

fn queues() -> &'static Mutex<Registry> {
    QUEUES.get_or_init(Default::default)
}

fn queue_for(id: &str, target: Target) -> Option<Shared> {
    let mut map = queues().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(q) = map.get(id) {
        if q.lock().unwrap_or_else(|e| e.into_inner()).target == target {
            return Some(q.clone());
        }
    }
    map.retain(|_, q| q.lock().unwrap_or_else(|e| e.into_inner()).target.live());
    if map.len() >= MAX_QUEUES {
        return None;
    }
    let queue = Arc::new(Mutex::new(Queue::new(target)));
    map.insert(id.to_owned(), queue.clone());
    Some(queue)
}

fn peek_queue(id: &str, target: &Target) -> Option<Shared> {
    let q = {
        let map = queues().lock().unwrap_or_else(|e| e.into_inner());
        map.get(id)?.clone()
    };
    let matches = q.lock().unwrap_or_else(|e| e.into_inner()).target == *target;
    matches.then_some(q)
}

fn submit(id: &str, q: &mut Queue, completion: &str) -> Result<(), &'static str> {
    let _guard = crate::prompt_image::input_guard(id).map_err(|_| "input_busy")?;
    let agent = q.target.agent.clone();
    let launch_cmd = q.target.command.clone();
    let status = tmux::inspect_status(id, &agent);
    if !matches!(status.status, "IDLE" | "FINISHED") {
        return Err("terminal_busy");
    }
    let mut control = crate::tmux_control::Control::open(id).map_err(|_| "terminal_unavailable")?;
    let pane = control
        .pane_format("#{pane_pid}:#{pane_dead}:#{pane_in_mode}")
        .map_err(|_| "terminal_unavailable")?;
    if pane.trim() != format!("{}:0:0", q.target.pid) || !q.target.live() {
        return Err("session_changed");
    }
    let screen = control.capture().map_err(|_| "terminal_unavailable")?;
    if crate::prompt_attachments::composer_has_draft_for(
        &agent,
        &status.cmd,
        &launch_cmd,
        &screen,
    ) == Some(true)
    {
        return Err("draft_present");
    }
    if crate::prompt_history::last(id) != q.last_submission {
        return Err("other_input");
    }
    let (latest, _) = crate::completion::collect_watched(&[id.to_owned()]);
    if latest.first().map(|event| step(event, None)) != Some(Step::Submit(completion)) {
        return Err("turn_changed");
    }
    if q.items.is_empty() {
        return Ok(());
    }
    // Consume both the item and this turn's completion ID before writing so a
    // partial or ambiguous write is never replayed automatically.
    let text = q.items.remove(0);
    q.consumed = Some((completion.to_owned(), Instant::now()));
    control.send(&text, false).map_err(|_| "check_delivery")?;
    if tmux::settles_before_enter(&agent) {
        tmux::settle_before_enter(Some(&screen), || tmux::capture_visible_screen(id));
    }
    if !q.target.live() {
        return Err("check_delivery");
    }
    control.send("", true).map_err(|_| "check_delivery")?;
    crate::prompt_history::record(id, &text);
    q.last_submission = crate::prompt_history::last(id);
    Ok(())
}

fn step_once(id: &str, queue: &Shared) -> bool {
    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
    if !q.running {
        q.worker = false;
        return false;
    }
    if Target::current(id, &q.target.agent, &q.target.command).as_ref() != Some(&q.target) {
        q.pause("session_changed");
        q.worker = false;
        return false;
    }
    if q.items.is_empty() {
        q.pause("");
        q.worker = false;
        return false;
    }
    let (events, _) = crate::completion::collect_watched(std::slice::from_ref(&id.to_owned()));
    let Some(event) = events.first() else {
        q.pause("unknown_turn");
        q.worker = false;
        return false;
    };
    match step(
        event,
        q.consumed
            .as_ref()
            .map(|(key, t)| (key.as_str(), t.elapsed())),
    ) {
        Step::Wait => true,
        Step::Pause(reason) => {
            q.pause(reason);
            q.worker = false;
            false
        }
        Step::Submit(key) => match submit(id, &mut q, key) {
            Err(reason) => {
                q.pause(reason);
                q.worker = false;
                false
            }
            Ok(()) if q.items.is_empty() => {
                q.pause("sent");
                q.worker = false;
                false
            }
            Ok(()) => true,
        },
    }
}

fn spawn_worker(id: &str, queue: &Shared) {
    let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
    if !q.running || q.worker {
        return;
    }
    q.worker = true;
    let session = id.to_owned();
    let shared = queue.clone();
    if std::thread::Builder::new()
        .name("sd-desktop-queue".into())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_secs(2));
            if !step_once(&session, &shared) {
                break;
            }
        })
        .is_err()
    {
        q.pause("unavailable");
        q.worker = false;
    }
}

fn reason_label(reason: &str, running: bool, count: usize) -> String {
    match reason {
        "needs_input" => "Paused: agent needs input".into(),
        "agent_error" => "Paused: agent reported an error".into(),
        "unsupported_completion" => "Paused: completion tracking unavailable".into(),
        "unknown_turn" => "Paused: complete a turn first or verify agent hooks".into(),
        "completion_unchanged" => "Paused: turn unchanged 30s after send".into(),
        "terminal_busy" => "Paused: terminal is busy".into(),
        "draft_present" => "Paused: unsent draft in terminal".into(),
        "other_input" => "Paused: manual input detected".into(),
        "session_changed" => "Paused: terminal session changed".into(),
        "input_busy" => "Paused: another input operation was active".into(),
        "terminal_unavailable" => "Paused: terminal unavailable".into(),
        "check_delivery" => "Paused: check the terminal before resuming".into(),
        "unavailable" => "Paused: could not start queue worker".into(),
        "sent" => "All queued prompts sent".into(),
        "paused" => format!("Paused · {count} queued"),
        _ if running => format!("Running · {count} queued (waiting for completed turn)"),
        _ if count == 0 => "Idle · queue empty".into(),
        _ => format!("Idle · {count} queued"),
    }
}

fn card_name(window: &SuperDesktopWindow, card: &TerminalData) -> String {
    let title = window
        .any_terminal_card(&card.id)
        .map(|c| c.title_text())
        .unwrap_or_else(|_| tmux::get_agent_config(&card.agent_type).name.to_string());
    let mut short: String = title.chars().take(36).collect();
    if short.len() < title.len() {
        short.push('…');
    }
    short
}

pub(super) fn open(window: &Rc<SuperDesktopWindow>, source: TerminalData) {
    let session = source.session_name.clone();
    if !PANELS.with(|p| p.wants_new(&session)) {
        return;
    }
    let (panel, header) = crate::floating_panel::card_panel(
        &Image::from_icon_name("view-list-symbolic"),
        "Prompt Queue",
        &format!("For {}", card_name(window, &source)),
        MIN,
    );
    panel.add_css_class("handoff");
    let close = header.close_button("Close prompt queue");
    let key = session.clone();
    close.connect_clicked(move |_| PANELS.with(|p| p.close(&key)));

    let body = gtk4::Box::new(Orientation::Vertical, 10);
    body.set_margin_start(14);
    body.set_margin_end(14);
    body.set_margin_bottom(14);
    body.set_margin_top(10);
    panel.append(&body);

    let controls = gtk4::Box::new(Orientation::Horizontal, 8);
    let state_label = Label::new(None);
    state_label.add_css_class("handoff-caption");
    state_label.set_xalign(0.0);
    state_label.set_hexpand(true);
    state_label.set_wrap(true);
    controls.append(&state_label);

    let toggle_btn = Button::with_label("Start");
    toggle_btn.add_css_class("suggested-action");
    let clear_btn = Button::with_label("Clear");
    controls.append(&toggle_btn);
    controls.append(&clear_btn);
    body.append(&controls);

    let list_box = gtk4::Box::new(Orientation::Vertical, 6);
    let scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .min_content_height(140)
        .child(&list_box)
        .build();
    body.append(&scroll);

    let edit_idx: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    let composer = TextView::new();
    composer.update_property(&[gtk4::accessible::Property::Label("Queued prompt")]);
    composer.set_wrap_mode(gtk4::WrapMode::WordChar);
    composer.set_left_margin(10);
    composer.set_right_margin(10);
    composer.set_top_margin(8);
    composer.set_bottom_margin(8);
    let composer_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .min_content_height(72)
        .max_content_height(130)
        .child(&composer)
        .build();
    composer_scroll.add_css_class("handoff-editor");
    body.append(&composer_scroll);

    let feedback = Label::new(Some(
        "Submits next prompt after a verified completed turn.",
    ));
    feedback.add_css_class("handoff-caption");
    feedback.set_xalign(0.0);
    feedback.set_wrap(true);
    body.append(&feedback);

    let actions = gtk4::Box::new(Orientation::Horizontal, 8);
    actions.set_halign(Align::End);
    let cancel_edit_btn = Button::with_label("Cancel edit");
    cancel_edit_btn.set_visible(false);
    let add_btn = Button::with_label("Add");
    let add_start_btn = Button::with_label("Add & start");
    add_start_btn.add_css_class("suggested-action");
    actions.append(&cancel_edit_btn);
    actions.append(&add_btn);
    actions.append(&add_start_btn);
    body.append(&actions);

    let generation = Rc::new(Cell::new(0));
    PANELS.with(|p| p.show(&session, &panel, generation.clone(), None));

    let agent_type = source.agent_type.clone();
    let launch_cmd = source.command.clone();
    let last_rendered: Rc<RefCell<Option<(Vec<String>, bool, &'static str)>>> =
        Rc::new(RefCell::new(None));

    let resolve_target = {
        let session = session.clone();
        let agent_type = agent_type.clone();
        let launch_cmd = launch_cmd.clone();
        move || Target::current(&session, &agent_type, &launch_cmd)
    };

    let paint: Rc<RefCell<Option<Rc<dyn Fn(bool)>>>> = Rc::new(RefCell::new(None));
    let paint_ref = Rc::clone(&paint);
    let refresh_fn: Rc<dyn Fn(bool)> = {
        let session = session.clone();
        let list_box = list_box.clone();
        let state_label = state_label.clone();
        let toggle_btn = toggle_btn.clone();
        let clear_btn = clear_btn.clone();
        let add_btn = add_btn.clone();
        let add_start_btn = add_start_btn.clone();
        let cancel_edit_btn = cancel_edit_btn.clone();
        let composer = composer.clone();
        let feedback = feedback.clone();
        let edit_idx = Rc::clone(&edit_idx);
        let last_rendered = Rc::clone(&last_rendered);
        let resolve_target = resolve_target.clone();
        Rc::new(move |force: bool| {
            let Some(target) = resolve_target() else {
                state_label.set_text("Terminal session is no longer running.");
                toggle_btn.set_sensitive(false);
                clear_btn.set_sensitive(false);
                add_btn.set_sensitive(false);
                add_start_btn.set_sensitive(false);
                return;
            };
            let snap = peek_queue(&session, &target)
                .map(|q| q.lock().unwrap_or_else(|e| e.into_inner()).snapshot())
                .unwrap_or_else(|| (Vec::new(), false, ""));
            if !force && last_rendered.borrow().as_ref() == Some(&snap) {
                return;
            }
            *last_rendered.borrow_mut() = Some(snap.clone());
            let (items, running, reason) = snap;
            state_label.set_text(&reason_label(reason, running, items.len()));
            toggle_btn.set_label(if running { "Pause" } else { "Start" });
            toggle_btn.set_sensitive(running || !items.is_empty());
            clear_btn.set_sensitive(!items.is_empty());
            add_btn.set_sensitive(true);
            let editing = edit_idx.get().is_some();
            add_btn.set_label(if editing { "Save edit" } else { "Add" });
            cancel_edit_btn.set_visible(editing);
            add_start_btn.set_visible(!editing);
            add_start_btn.set_sensitive(true);

            while let Some(child) = list_box.first_child() {
                list_box.remove(&child);
            }
            if items.is_empty() {
                let empty = Label::new(Some("No queued prompts. Add a follow-up below."));
                empty.add_css_class("handoff-caption");
                empty.set_xalign(0.0);
                list_box.append(&empty);
                return;
            }
            let total = items.len();
            for (idx, text) in items.iter().enumerate() {
                let row = gtk4::Box::new(Orientation::Horizontal, 6);
                row.add_css_class("handoff-group");
                let num = Label::new(Some(&format!("#{}", idx + 1)));
                num.add_css_class("step");
                num.set_valign(Align::Start);
                row.append(&num);

                let body_lbl = Label::new(Some(text));
                body_lbl.set_xalign(0.0);
                body_lbl.set_hexpand(true);
                body_lbl.set_wrap(true);
                body_lbl.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
                row.append(&body_lbl);

                let up = Button::from_icon_name("go-up-symbolic");
                up.set_tooltip_text(Some("Move up"));
                up.set_sensitive(idx > 0);
                let session_u = session.clone();
                let resolve_u = resolve_target.clone();
                let paint_u = Rc::clone(&paint_ref);
                up.connect_clicked(move |_| {
                    if let Some(q) = resolve_u().and_then(|t| queue_for(&session_u, t)) {
                        let _ = q.lock().unwrap_or_else(|e| e.into_inner()).move_item(idx, idx - 1);
                        if let Some(cb) = paint_u.borrow().as_ref() {
                            cb(true);
                        }
                    }
                });
                row.append(&up);

                let down = Button::from_icon_name("go-down-symbolic");
                down.set_tooltip_text(Some("Move down"));
                down.set_sensitive(idx + 1 < total);
                let session_d = session.clone();
                let resolve_d = resolve_target.clone();
                let paint_d = Rc::clone(&paint_ref);
                down.connect_clicked(move |_| {
                    if let Some(q) = resolve_d().and_then(|t| queue_for(&session_d, t)) {
                        let _ = q.lock().unwrap_or_else(|e| e.into_inner()).move_item(idx, idx + 1);
                        if let Some(cb) = paint_d.borrow().as_ref() {
                            cb(true);
                        }
                    }
                });
                row.append(&down);

                let edit_b = Button::from_icon_name("document-edit-symbolic");
                edit_b.set_tooltip_text(Some("Edit queued prompt"));
                let edit_idx_e = Rc::clone(&edit_idx);
                let composer_e = composer.clone();
                let text_e = text.clone();
                let paint_e = Rc::clone(&paint_ref);
                edit_b.connect_clicked(move |_| {
                    edit_idx_e.set(Some(idx));
                    composer_e.buffer().set_text(&text_e);
                    if let Some(cb) = paint_e.borrow().as_ref() {
                        cb(true);
                    }
                });
                row.append(&edit_b);

                let remove_b = Button::from_icon_name("window-close-symbolic");
                remove_b.set_tooltip_text(Some("Remove from queue"));
                let session_r = session.clone();
                let resolve_r = resolve_target.clone();
                let edit_idx_r = Rc::clone(&edit_idx);
                let feedback_r = feedback.clone();
                let paint_r = Rc::clone(&paint_ref);
                remove_b.connect_clicked(move |_| {
                    if let Some(q) = resolve_r().and_then(|t| queue_for(&session_r, t)) {
                        if let Err(err) = q.lock().unwrap_or_else(|e| e.into_inner()).remove(idx) {
                            feedback_r.set_text(err);
                        } else if edit_idx_r.get() == Some(idx) {
                            edit_idx_r.set(None);
                        }
                        if let Some(cb) = paint_r.borrow().as_ref() {
                            cb(true);
                        }
                    }
                });
                row.append(&remove_b);
                list_box.append(&row);
            }
        })
    };
    *paint.borrow_mut() = Some(Rc::clone(&refresh_fn));
    refresh_fn(true);

    let submit_composer = {
        let session = session.clone();
        let composer = composer.clone();
        let feedback = feedback.clone();
        let edit_idx = Rc::clone(&edit_idx);
        let resolve_target = resolve_target.clone();
        let refresh_fn = Rc::clone(&refresh_fn);
        Rc::new(move |and_start: bool| {
            let Some(target) = resolve_target() else {
                feedback.set_text("Terminal session is no longer running.");
                return;
            };
            let Some(queue) = queue_for(&session, target) else {
                feedback.set_text("Too many active queues.");
                return;
            };
            let buf = composer.buffer();
            let raw = buf.text(&buf.start_iter(), &buf.end_iter(), false).to_string();
            let res = {
                let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(idx) = edit_idx.get() {
                    q.edit(idx, &raw).map(|()| {
                        edit_idx.set(None);
                    })
                } else {
                    q.add(&raw).and_then(|()| {
                        if and_start {
                            q.start(&session)
                        } else {
                            Ok(())
                        }
                    })
                }
            };
            match res {
                Ok(()) => {
                    buf.set_text("");
                    feedback.set_text("Submits next prompt after a verified completed turn.");
                    if and_start {
                        spawn_worker(&session, &queue);
                    }
                    refresh_fn(true);
                }
                Err(err) => feedback.set_text(err),
            }
        })
    };

    add_btn.connect_clicked({
        let submit = Rc::clone(&submit_composer);
        move |_| submit(false)
    });
    add_start_btn.connect_clicked({
        let submit = Rc::clone(&submit_composer);
        move |_| submit(true)
    });
    cancel_edit_btn.connect_clicked({
        let edit_idx = Rc::clone(&edit_idx);
        let composer = composer.clone();
        let refresh_fn = Rc::clone(&refresh_fn);
        move |_| {
            edit_idx.set(None);
            composer.buffer().set_text("");
            refresh_fn(true);
        }
    });
    toggle_btn.connect_clicked({
        let session = session.clone();
        let feedback = feedback.clone();
        let resolve_target = resolve_target.clone();
        let refresh_fn = Rc::clone(&refresh_fn);
        move |_| {
            let Some(target) = resolve_target() else {
                feedback.set_text("Terminal session is no longer running.");
                return;
            };
            let Some(queue) = queue_for(&session, target) else {
                feedback.set_text("Too many active queues.");
                return;
            };
            let should_spawn = {
                let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
                if q.running {
                    q.pause("paused");
                    false
                } else {
                    match q.start(&session) {
                        Ok(()) => true,
                        Err(err) => {
                            feedback.set_text(err);
                            false
                        }
                    }
                }
            };
            if should_spawn {
                spawn_worker(&session, &queue);
            }
            refresh_fn(true);
        }
    });
    clear_btn.connect_clicked({
        let session = session.clone();
        let edit_idx = Rc::clone(&edit_idx);
        let resolve_target = resolve_target.clone();
        let refresh_fn = Rc::clone(&refresh_fn);
        move |_| {
            if let Some(q) = resolve_target().and_then(|t| queue_for(&session, t)) {
                q.lock().unwrap_or_else(|e| e.into_inner()).clear();
                edit_idx.set(None);
                refresh_fn(true);
            }
        }
    });

    glib::timeout_add_local(Duration::from_secs(1), move || {
        if generation.get() != 0 {
            return glib::ControlFlow::Break;
        }
        refresh_fn(false);
        glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        Target {
            pid: 1,
            start: "1".into(),
            agent: "codex".into(),
            command: "codex".into(),
        }
    }

    #[test]
    fn prompt_queue_validates_orders_and_steps_safely() {
        let mut q = Queue::new(target());
        for bad in ["", "   ", "/help", "!ls", "<task-notification>x", "hi\x07"] {
            assert!(q.add(bad).is_err(), "expected rejection for {bad:?}");
        }
        assert!(q.add(&"a".repeat(4097)).is_err());

        q.add("first task").unwrap();
        q.add("second task").unwrap();
        q.move_item(1, 0).unwrap();
        assert_eq!(q.items, ["second task", "first task"]);
        q.edit(0, "updated second").unwrap();
        assert_eq!(q.items, ["updated second", "first task"]);
        q.remove(1).unwrap();
        assert_eq!(q.items, ["updated second"]);

        let done = Completion {
            id: "s".into(),
            supported: true,
            state: "completed".into(),
            completion_id: Some("c1".into()),
            attention: None,
            attention_id: None,
        };
        assert_eq!(step(&done, None), Step::Submit("c1"));
        assert_eq!(step(&done, Some(("c1", Duration::from_secs(5)))), Step::Wait);
        assert_eq!(
            step(&done, Some(("c1", Duration::from_secs(31)))),
            Step::Pause("completion_unchanged")
        );
        let waiting = Completion {
            attention: Some("waiting".into()),
            ..done.clone()
        };
        assert_eq!(step(&waiting, None), Step::Pause("needs_input"));
        let err = Completion {
            attention: Some("error".into()),
            ..done
        };
        assert_eq!(step(&err, None), Step::Pause("agent_error"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn prompt_queue_delivers_on_completed_turn_and_pauses_on_manual_input() {
        use crate::test_isolation::{private_root, rerun_in_private_root, wait_until, TmuxSession};
        const ROOT: &str = "SD_DESKTOP_QUEUE_TEST";
        let Some((root, _server)) = private_root(ROOT) else {
            return rerun_in_private_root(
                "window::prompt_queue::tests::prompt_queue_delivers_on_completed_turn_and_pauses_on_manual_input",
                ROOT,
                |_, _| {},
            );
        };
        let id = "sd_term_desktop_queue";
        let script = root.join("agent.py");
        std::fs::write(
            &script,
            r#"
import sys, os, json
os.chdir(sys.argv[1])
open('/proc/self/comm', 'w').write('codex')
log = open('rollout-q.jsonl', 'w', buffering=1)
log.write(json.dumps({"type": "session_meta", "payload": {"id": "sess-1", "source": "cli"}}) + '\n')
log.write(json.dumps({"type": "event_msg", "payload": {"type": "task_complete", "turn_id": "t1", "last_agent_message": "done 1"}}) + '\n')
print('› ', flush=True)
for line in sys.stdin:
    with open('received', 'a') as out:
        out.write(line)
"#,
        )
        .unwrap();
        let _session = TmuxSession::start(
            id,
            &[],
            &["/usr/bin/python3", script.to_str().unwrap(), root.to_str().unwrap()],
        );
        let td: TerminalData = serde_json::from_value(serde_json::json!({
            "id": id, "session_name": id, "agent_type": "codex", "command": "codex",
            "x": 0, "y": 0, "created_at": 0.0, "workspace_dir": root
        }))
        .unwrap();
        crate::state::save_state(&AppState {
            terminals: vec![td],
            ..AppState::default()
        });
        wait_until("rollout ready", || root.join("rollout-q.jsonl").exists());

        let tgt = Target::current(id, "codex", "codex").unwrap();
        let q_arc = queue_for(id, tgt).unwrap();
        {
            let mut q = q_arc.lock().unwrap();
            q.add("queued follow-up").unwrap();
            q.start(id).unwrap();
        }
        assert!(!step_once(id, &q_arc));
        wait_until("queued prompt submitted", || root.join("received").exists());
        let received = std::fs::read_to_string(root.join("received")).unwrap();
        assert!(received.contains("queued follow-up"));
        assert_eq!(q_arc.lock().unwrap().reason, "sent");

        // Next completed turn with intervening manual prompt pauses with other_input.
        use std::io::Write;
        writeln!(
            std::fs::OpenOptions::new()
                .append(true)
                .open(root.join("rollout-q.jsonl"))
                .unwrap(),
            "{}",
            serde_json::json!({"type": "event_msg", "payload": {"type": "task_complete", "turn_id": "t2", "last_agent_message": "done 2"}})
        )
        .unwrap();
        {
            let mut q = q_arc.lock().unwrap();
            q.add("second queued").unwrap();
            q.start(id).unwrap();
        }
        crate::prompt_history::record(id, "manual typed prompt");
        assert!(!step_once(id, &q_arc));
        let q = q_arc.lock().unwrap();
        assert_eq!(q.reason, "other_input");
        assert_eq!(q.items, ["second queued"]);
    }

    #[test]
    fn prompt_queue_panel_opens_and_manages_items() {
        if !crate::gtk_test::is_child() {
            crate::gtk_test::run_in_child_process(
                "window::prompt_queue::tests::prompt_queue_panel_opens_and_manages_items",
            );
            return;
        }
        let root = std::path::PathBuf::from(std::env::var_os("SD_TEST_ISOLATION_ROOT").unwrap());
        for var in ["HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME"] {
            std::env::set_var(var, &root);
        }
        gtk4::init().unwrap();
        crate::styles::apply_styles();
        let app = Application::new(
            Some("com.superdesktop.PromptQueueTest"),
            gtk4::gio::ApplicationFlags::NON_UNIQUE,
        );
        app.register(None::<&gtk4::gio::Cancellable>).unwrap();
        let card_data: TerminalData = serde_json::from_value(serde_json::json!({
            "id": "sd_term_q_ui", "session_name": "sd_term_q_ui", "agent_type": "codex",
            "command": "/bin/false", "x": 20, "y": 120, "created_at": 0.0, "workspace_dir": root
        }))
        .unwrap();
        let state = AppState {
            welcome_tour_seen: true,
            terminals: vec![card_data.clone()],
            ..AppState::default()
        };
        crate::state::save_state(&state);
        let model = crate::workspace_model::LocalWorkspace::new(state);
        let window = SuperDesktopWindow::new(
            &app,
            || {},
            Rc::new(crate::hotcorner::Zone::default()),
            model.state(),
        );
        window.window.set_size_request(920, 710);
        window.window.present();
        crate::test_isolation::wait_until("workspace layout", || {
            glib::MainContext::default().iteration(false);
            window.window.height() >= 710
        });
        let card = window.any_terminal_card(&card_data.session_name).unwrap();
        let header =
            crate::gtk_test::find_first::<gtk4::Box>(card.container.upcast_ref(), "term-header")
                .unwrap();
        let controllers = header.observe_controllers();
        let click = (0..controllers.n_items())
            .filter_map(|i| controllers.item(i).and_downcast::<gtk4::GestureClick>())
            .find(|g| g.button() == gtk4::gdk::BUTTON_SECONDARY)
            .unwrap();
        click.emit_by_name::<()>("pressed", &[&1i32, &4f64, &5f64]);
        let menu =
            crate::gtk_test::find_first::<gtk4::Popover>(header.upcast_ref(), "agent-actions")
                .unwrap();
        let pq_btn = crate::gtk_test::find_where(menu.upcast_ref(), |w| {
            w.downcast_ref::<Button>().is_some_and(|b| {
                crate::gtk_test::find_where(b.upcast_ref(), |c| {
                    c.downcast_ref::<Label>()
                        .is_some_and(|l| l.text() == "Prompt queue…")
                })
                .is_some()
            })
        })
        .unwrap()
        .downcast::<Button>()
        .unwrap();
        pq_btn.emit_clicked();
        let drawer =
            crate::gtk_test::find_first::<gtk4::Box>(window.window.upcast_ref(), "asset-drawer")
                .unwrap();
        assert!(drawer.is_mapped());
        assert!(crate::gtk_test::find_where(drawer.upcast_ref(), |w| {
            w.downcast_ref::<Label>()
                .is_some_and(|l| l.text() == "Prompt Queue")
        })
        .is_some());
        PANELS.with(|p| p.close(&card_data.session_name));
        window.window.close();
    }
}
