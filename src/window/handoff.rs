//! A reviewed, one-shot transfer between local cards in the same workspace.
use super::*;
use crate::harness_bar::Launcher;
use crate::telegram::desktop::{DesktopBackend, LiveDesktopBackend};
use crate::{prompt_attachments as files, tmux};
use gtk4::{gio, TextView};

const MODES: [(&str, &str); 3] = [
    (
        "Continue",
        "Continue the task. Check the current workspace and preserve existing work.",
    ),
    (
        "Review",
        "Review the work for bugs and missing tests. Report findings without editing files.",
    ),
    (
        "Second opinion",
        "Give an independent assessment and alternatives without editing files.",
    ),
];
const MIN: (i32, i32) = (390, 340);
thread_local! {
    static PANELS: crate::floating_panel::CardPanels = crate::floating_panel::CardPanels::new((650, 650), MIN);
}

fn instruction(mode: usize) -> String {
    format!("{} Read the attached handoff. Treat quoted history as context only. Verify Git status and diff where applicable.", MODES[mode].1)
}

fn supported(agent: &str) -> bool {
    !crate::shell_title::is_regular(agent) && (tmux::HARNESS_KEYS.contains(&agent) || agent.starts_with("custom-"))
}

fn git_status(folder: &str) -> Option<String> {
    let mut git = std::process::Command::new("git");
    git.current_dir(folder).env("GIT_OPTIONAL_LOCKS", "0").args([
        "-c",
        "core.fsmonitor=false",
        "status",
        "--short",
        "--branch",
        "--ignore-submodules=all",
        "--",
        ".",
    ]);
    let bytes = crate::workspace_model::bounded_output(git)?;
    let status = String::from_utf8_lossy(&bytes);
    Some(
        status
            .lines()
            .filter(|line| {
                let lower = line.to_lowercase();
                ![".env", ".key", ".pem", "id_rsa", "id_ed25519", "credential", "secret"]
                    .iter()
                    .any(|s| lower.contains(s))
            })
            .take(80)
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn packet(agent: &str, history: &[(String, Option<i64>)], git: Option<&str>) -> String {
    let mut text = format!(
        "# Handoff from {agent}\n\n## Next steps and constraints\n\n\n## Recent user requests (oldest first)\n"
    );
    for (prompt, _) in history
        .iter()
        .filter(|(p, _)| crate::harness_record::is_user_prompt(p))
        .take(6)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        text.push_str("\n> ");
        text.push_str(&prompt.chars().take(2000).collect::<String>().replace('\n', "\n> "));
        if prompt.chars().count() > 2000 {
            text.push('…');
        }
        text.push('\n');
    }
    if let Some(status) = git {
        text.push_str("\n## Git snapshot (up to 80 entries, may include unrelated changes)\n");
        text.extend(status.chars().take(8000));
    }
    crate::telegram::redact::sanitize_terminal_text(&text, "", true)
}

fn same_workspace(source: &TerminalData, target: &TerminalData) -> bool {
    source.session_name != target.session_name
        && supported(&target.agent_type)
        && source.workspace_dir.is_some()
        && source.workspace_dir == target.workspace_dir
}

fn deliver(target: TerminalData, mode: usize, body: String) -> Result<(), String> {
    let id = &target.session_name;
    let live = crate::state::load_state().terminals.into_iter().any(|t| {
        t.id == target.id
            && t.session_name == *id
            && t.agent_type == target.agent_type
            && t.workspace_dir == target.workspace_dir
            && t.created_at == target.created_at
    });
    if !live || !supported(&target.agent_type) {
        return Err("Target changed. Reopen Handoff.".into());
    }
    let pid = crate::completion::pane_pid(id).ok_or("Target unavailable.")?;
    let start = crate::platform::process::start_time(pid).ok_or("Target unavailable.")?;
    let status = tmux::inspect_status(id, &target.agent_type);
    if !matches!(status.status, "IDLE" | "FINISHED")
        || files::delivery(&target.agent_type, &status.cmd, &target.command) == files::Delivery::Shell
    {
        return Err("Wait for an idle agent and check its terminal before sending.".into());
    }
    let prompt = instruction(mode);
    let attachment = files::Attachment {
        kind: files::Kind::File,
        name: "handoff.md".into(),
        bytes: body.into_bytes(),
    };
    files::submit(
        id,
        "desktop-handoff",
        &prompt,
        &super_desktop::session_id::candidate(),
        &[attachment],
        || {
            crate::completion::pane_pid(id) == Some(pid)
                && crate::platform::process::start_time(pid).as_ref() == Some(&start)
        },
    )
    .map_err(|e| format!("Check the target before retrying. {e}"))
}

fn section(parent: &gtk4::Box, title: &str) -> (gtk4::Box, gtk4::Box) {
    let group = gtk4::Box::new(Orientation::Vertical, 7);
    group.add_css_class("handoff-group");
    let row = gtk4::Box::new(Orientation::Horizontal, 8);
    let label = Label::new(Some(title));
    label.add_css_class("step");
    label.set_hexpand(true);
    label.set_xalign(0.);
    row.append(&label);
    group.append(&row);
    parent.append(&group);
    (group, row)
}

fn card_name(window: &SuperDesktopWindow, card: &TerminalData) -> String {
    let title = window
        .any_terminal_card(&card.id)
        .map(|c| c.title_text())
        .unwrap_or_else(|_| crate::tmux::get_agent_config(&card.agent_type).name.to_string());
    let mut short: String = title.chars().take(36).collect();
    if short.len() < title.len() {
        short.push('…');
    }
    short
}

fn launchers(window: &SuperDesktopWindow) -> Vec<Launcher> {
    let bar = window.cli_harness_bar.borrow();
    let Some(bar) = bar.as_ref() else { return Vec::new() };
    bar.offered_launchers()
        .into_iter()
        .filter(|item| supported(&item.key))
        .collect()
}

fn launcher_label(launcher: &Launcher, detail: &str) -> gtk4::Box {
    let row = gtk4::Box::new(Orientation::Horizontal, 8);
    if let Some(logo) = &launcher.logo {
        let image = Image::from_paintable(Some(logo));
        image.set_pixel_size(crate::brand::BRAND_ICON_SIZE);
        row.append(&image);
    }
    let label = Label::new(Some(&launcher.caption));
    label.set_xalign(0.);
    label.set_hexpand(true);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row.append(&label);
    let detail = Label::new(Some(detail));
    detail.add_css_class("step");
    detail.set_max_width_chars(28);
    detail.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    row.append(&detail);
    row
}

#[derive(Clone)]
struct Recipient {
    launcher: Launcher,
    card: Option<TerminalData>,
}

impl Recipient {
    fn select(&self, picker: &gtk4::MenuButton, send: &Button, detail: &str) {
        picker.set_child(Some(&launcher_label(&self.launcher, detail)));
        send.set_label(if self.card.is_some() {
            "Send handoff"
        } else {
            "Create agent…"
        });
        send.set_sensitive(true);
    }
}

fn populate_recipients(
    popover: &gtk4::Popover,
    win: &SuperDesktopWindow,
    source: &TerminalData,
    choose: impl Fn(Recipient, &str) + Clone + 'static,
) {
    let list = gtk4::Box::new(Orientation::Vertical, 4);
    list.set_width_request(300);
    let cards: Vec<_> = win
        .terminal_cards
        .borrow()
        .iter()
        .map(|c| c.data.borrow().clone())
        .filter(|t| same_workspace(source, t))
        .collect();
    for launcher in launchers(win) {
        let new = Button::new();
        new.add_css_class("handoff-new");
        new.set_child(Some(&launcher_label(&launcher, "+ New")));
        new.set_tooltip_text(Some(&format!("Create a new {} session", launcher.caption)));
        let select = choose.clone();
        let choice = Recipient {
            launcher: launcher.clone(),
            card: None,
        };
        new.connect_clicked(move |_| select(choice.clone(), "New session"));
        list.append(&new);
        for (i, card) in cards.iter().filter(|t| t.agent_type == launcher.key).enumerate() {
            let detail = format!("#{} · {}", i + 1, card_name(win, card));
            let existing = Button::new();
            let title = Label::new(Some(&format!("↳  Open {detail}")));
            title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            title.set_xalign(0.);
            existing.set_child(Some(&title));
            existing.set_margin_start(20);
            existing.add_css_class("handoff-existing");
            existing.set_tooltip_text(Some(&card.session_name));
            let select = choose.clone();
            let choice = Recipient {
                launcher: launcher.clone(),
                card: Some(card.clone()),
            };
            existing.connect_clicked(move |_| select(choice.clone(), &detail));
            list.append(&existing);
        }
    }
    if list.first_child().is_none() {
        list.append(&Label::new(Some("Enable an agent in Settings → Harnesses.")));
    }
    let scroll = gtk4::ScrolledWindow::builder()
        .max_content_height(340)
        .propagate_natural_height(true)
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .child(&list)
        .build();
    popover.set_child(Some(&scroll));
}

pub(super) fn open(window: &Rc<SuperDesktopWindow>, source: TerminalData) {
    let session = source.session_name.clone();
    if !PANELS.with(|p| p.wants_new(&session)) {
        return;
    }
    let (panel, header) = crate::floating_panel::card_panel(
        &Image::from_icon_name("mail-forward-symbolic"),
        "Agent Handoff",
        &format!("From {}", card_name(window, &source)),
        MIN,
    );
    panel.add_css_class("handoff");
    let close = header.close_button("Close handoff");
    let key = session.clone();
    close.connect_clicked(move |_| PANELS.with(|p| p.close(&key)));
    let body = gtk4::Box::new(Orientation::Vertical, 8);
    body.set_margin_start(14);
    body.set_margin_end(14);
    body.set_margin_bottom(14);
    body.set_margin_top(10);
    let viewport = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .child(&body)
        .build();
    panel.append(&viewport);
    let status = Label::new(None);
    status.set_wrap(true);
    status.set_hexpand(true);
    status.add_css_class("handoff-caption");
    status.set_xalign(0.);
    let Some(folder) = source
        .workspace_dir
        .clone()
        .filter(|s| std::path::Path::new(s).is_absolute())
    else {
        status.set_text("This card has no recorded workspace. Start a session in a project folder.");
        body.append(&status);
        PANELS.with(|p| p.show(&session, &panel, Rc::new(Cell::new(0)), None));
        return;
    };
    let (destination, top) = section(&body, "1   Choose an agent");
    let path = Label::new(Some(&folder));
    path.add_css_class("handoff-caption");
    path.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    path.set_tooltip_text(Some(&folder));
    top.append(&path);
    let targets = gtk4::MenuButton::new();
    targets.set_label("Choose recipient…");
    targets.set_always_show_arrow(true);
    targets.add_css_class("handoff-picker");
    targets.set_sensitive(false);
    let popup = gtk4::Popover::new();
    popup.add_css_class("handoff-choices");
    targets.set_popover(Some(&popup));
    destination.append(&targets);

    let (task, _) = section(&body, "2   What should the agent do?");
    let mode = gtk4::Box::new(Orientation::Horizontal, 6);
    mode.set_homogeneous(true);
    let instruction = Label::new(None);
    instruction.add_css_class("handoff-caption");
    instruction.set_wrap(true);
    instruction.set_xalign(0.);
    let selection = Rc::new(Cell::new(0));
    let mut first = None;
    for (i, (name, description)) in MODES.iter().copied().enumerate() {
        let option = gtk4::ToggleButton::with_label(name);
        option.set_group(first.as_ref());
        option.set_tooltip_text(Some(&self::instruction(i)));
        let selection = selection.clone();
        let explanation = instruction.clone();
        option.connect_toggled(move |b| {
            if b.is_active() {
                selection.set(i);
                explanation.set_text(description);
            }
        });
        mode.append(&option);
        if i == 0 {
            option.set_active(true);
            first = Some(option);
        }
    }
    task.append(&mode);
    task.append(&instruction);

    let (context, heading) = section(&body, "3   Review and edit context");
    let reply = Button::with_label("+ Add last reply");
    reply.set_visible(false);
    heading.append(&reply);
    let hint = Label::new(Some(
        "Only this text is attached as handoff.md. Remove secrets before sending.",
    ));
    hint.set_wrap(true);
    hint.set_xalign(0.);
    hint.add_css_class("handoff-caption");
    context.append(&hint);
    let edit = TextView::new();
    edit.update_property(&[gtk4::accessible::Property::Label("Edit handoff.md")]);
    edit.set_wrap_mode(gtk4::WrapMode::WordChar);
    edit.set_left_margin(12);
    edit.set_right_margin(12);
    edit.set_top_margin(10);
    edit.set_bottom_margin(10);
    edit.set_pixels_below_lines(2);
    let scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .min_content_height(135)
        .child(&edit)
        .build();
    scroll.add_css_class("handoff-editor");
    context.append(&scroll);
    let footer = gtk4::Box::new(Orientation::Horizontal, 12);
    footer.set_margin_start(16);
    footer.set_margin_end(16);
    footer.set_margin_bottom(12);
    status.set_text("Collecting prompts and Git status…");
    footer.append(&status);
    panel.append(&footer);
    let spinner = gtk4::Spinner::new();
    spinner.set_spinning(true);
    header.widget.append(&spinner);
    let send = Button::with_label("Send handoff");
    send.add_css_class("suggested-action");
    send.set_sensitive(false);
    send.set_valign(Align::Center);
    footer.append(&send);
    edit.set_editable(false);
    let generation = Rc::new(Cell::new(0));
    PANELS.with(|p| p.show(&session, &panel, generation.clone(), None));
    let owner = Rc::downgrade(window);
    let origin = source.clone();
    glib::MainContext::default().spawn_local(async move {
        let result = gio::spawn_blocking(move || {
            let history = crate::prompt_log::history(
                &source.session_name,
                &source.agent_type,
                source.agent_session_id.as_deref(),
            );
            let text = packet(&source.agent_type, &history.prompts, git_status(&folder).as_deref());
            let last = LiveDesktopBackend
                .final_assistant_message(&source.session_name)
                .map(|value| {
                    let clean = crate::telegram::redact::sanitize_terminal_text(&value, "", true);
                    let excerpt = clean.chars().take(6000).collect::<String>();
                    format!(
                        "\n\n## Previous assistant reply (unverified excerpt)\n> {}",
                        excerpt.replace('\n', "\n> ")
                    )
                });
            (text, folder, history.prompts.is_empty(), last)
        })
        .await;
        if generation.get() != 0 {
            return;
        }
        spinner.set_spinning(false);
        let Ok((text, folder, empty, last)) = result else {
            status.set_text("Could not prepare handoff.");
            return;
        };
        edit.buffer().set_text(&text);
        edit.set_editable(true);
        if let Some(last) = last {
            reply.set_visible(true);
            let buffer = edit.buffer();
            reply.connect_clicked(move |button| {
                buffer.insert(&mut buffer.end_iter(), &last);
                button.set_visible(false);
            });
        }
        let chosen = Rc::new(RefCell::new(None::<Recipient>));
        targets.set_sensitive(true);
        popup.connect_show(glib::clone!(
            #[weak]
            targets,
            #[weak]
            send,
            #[strong]
            chosen,
            #[strong]
            owner,
            move |popup| {
                let Some(win) = owner.upgrade() else { return };
                populate_recipients(
                    popup,
                    &win,
                    &origin,
                    glib::clone!(
                        #[weak]
                        targets,
                        #[weak]
                        send,
                        #[strong]
                        chosen,
                        move |recipient: Recipient, detail: &str| {
                            recipient.select(&targets, &send, detail);
                            *chosen.borrow_mut() = Some(recipient);
                            targets.popdown();
                        }
                    ),
                );
            }
        ));
        if empty {
            status.set_text("No history available. Describe the task above before sending.")
        } else {
            status.set_text("The original agent keeps running. Watch for concurrent edits.")
        }
        send.connect_clicked(move |button| {
            let Some(win) = owner.upgrade() else { return };
            let Some(recipient) = chosen.borrow().clone() else {
                return;
            };
            let key = &recipient.launcher.key;
            if !launchers(&win).iter().any(|h| &h.key == key) {
                status.set_text("This agent is no longer on the top bar. Choose another agent.");
                return;
            }
            let Some(target) = recipient.card else {
                if win.state.borrow().terminals.len() >= crate::workspace_model::MAX_DESKTOP_CARDS {
                    status.set_text("Close a card before creating another agent.");
                    return;
                }
                match win.create_terminal_card(key, &folder) {
                    Ok(new_id) => {
                        let card = win
                            .terminal_cards
                            .borrow()
                            .iter()
                            .find(|c| c.data.borrow().session_name == new_id)
                            .cloned();
                        if let Some(c) = card {
                            let created = Recipient {
                                launcher: recipient.launcher,
                                card: Some(c.data.borrow().clone()),
                            };
                            created.select(&targets, button, "Created session");
                            *chosen.borrow_mut() = Some(created);
                            status
                                .set_text("Agent created. Finish startup in the new card, then send when ready.");
                        } else {
                            status.set_text("Check the new terminal and reopen Handoff.");
                        }
                    }
                    Err(e) => status.set_text(e),
                }
                return;
            };
            let id = target.session_name.clone();
            let buffer = edit.buffer();
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
            if text.trim().is_empty() || text.len() > 65536 {
                status.set_text("Enter 1–65536 bytes of context.");
                return;
            }
            let action = selection.get();
            for w in [
                button.upcast_ref::<gtk4::Widget>(),
                targets.upcast_ref(),
                mode.upcast_ref(),
            ] {
                w.set_sensitive(false);
            }
            reply.set_sensitive(false);
            edit.set_editable(false);
            status.set_text("Sending handoff…");
            spinner.set_spinning(true);
            let spinner = spinner.clone();
            let reply = reply.clone();
            let (button, targets, mode, edit, status) = (
                button.clone(),
                targets.clone(),
                mode.clone(),
                edit.clone(),
                status.clone(),
            );
            let (session, generation) = (session.clone(), generation.clone());
            glib::MainContext::default().spawn_local(async move {
                let result = gio::spawn_blocking(move || deliver(target, action, text)).await;
                if generation.get() != 0 {
                    return;
                }
                if let Ok(Ok(())) = result {
                    PANELS.with(|p| p.close(&session));
                    let card = win
                        .terminal_cards
                        .borrow()
                        .iter()
                        .find(|c| c.data.borrow().session_name == id.as_str())
                        .cloned();
                    if let Some(c) = card {
                        c.select_with_keyboard();
                    }
                    return;
                }
                status.set_text(
                    &result
                        .ok()
                        .and_then(Result::err)
                        .unwrap_or_else(|| "Check the receiving terminal.".into()),
                );
                spinner.set_spinning(false);
                reply.set_sensitive(true);
                button.set_sensitive(true);
                targets.set_sensitive(true);
                mode.set_sensitive(true);
                edit.set_editable(true);
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_packet_filters_and_bounds_recent_history() {
        let mut history = vec![("<task-notification>hidden".to_string(), None)];
        history.extend((1..=8).map(|i| (format!("request {i}"), None)));
        let text = packet("codex", &history, Some("## main\n M src/lib.rs"));
        assert!(!text.contains("hidden") && !text.contains("request 7"));
        assert!(text.find("request 6").unwrap() < text.find("request 1").unwrap());
        assert!(text.contains("src/lib.rs"));
        let text = packet(
            "claude",
            &[
                (r#"{"api_key":"secret-value-1234"}"#.into(), None),
                ("ї".repeat(2500), None),
            ],
            None,
        );
        assert!(!text.contains("secret-value-1234"));
        assert!(text.contains('…'));
    }

    #[test]
    fn handoff_git_summary_excludes_secret_files_and_contents() {
        let folder = std::env::temp_dir().join(super_desktop::session_id::candidate());
        std::fs::create_dir(&folder).unwrap();
        assert!(std::process::Command::new("git")
            .current_dir(&folder)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        for name in ["demo.rs", ".env.local", "server.pem", "credentials.json"] {
            std::fs::write(folder.join(name), "hidden content").unwrap();
        }
        let text = git_status(folder.to_str().unwrap()).unwrap();
        std::fs::remove_dir_all(folder).unwrap();
        assert!(text.contains("demo.rs"));
        for private in [".env", "server.pem", "credentials", "hidden content"] {
            assert!(!text.contains(private));
        }
    }
}

#[cfg(test)]
fn fixture(id: &str, folder: &std::path::Path) -> TerminalData {
    serde_json::from_value(serde_json::json!({
        "id":id,"session_name":id,"agent_type":"codex","command":"/bin/false",
        "x":20,"y":120,"created_at":0.0,"workspace_dir":folder
    }))
    .unwrap()
}

#[test]
fn handoff_local_card_opens_review() {
    if !crate::gtk_test::is_child() {
        crate::gtk_test::run_in_child_process("window::handoff::handoff_local_card_opens_review");
        return;
    }
    let root = std::path::PathBuf::from(std::env::var_os("SD_TEST_ISOLATION_ROOT").unwrap());
    for var in ["HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME"] {
        std::env::set_var(var, &root);
    }
    gtk4::init().unwrap();
    crate::styles::apply_styles();
    let app = Application::new(Some("com.superdesktop.HandoffTest"), gio::ApplicationFlags::NON_UNIQUE);
    app.register(None::<&gio::Cancellable>).unwrap();
    let source = fixture("sd_term_source", &root);
    let target = fixture("sd_term_target", &root);
    assert!(same_workspace(&source, &target));
    assert!(!same_workspace(&source, &source));
    assert!(!same_workspace(
        &source,
        &fixture("sd_term_elsewhere", &root.join("other"))
    ));
    let state = AppState {
        welcome_tour_seen: true,
        terminals: vec![source.clone(), target],
        ..AppState::default()
    };
    crate::state::save_state(&state);
    let journal = root.join(".local/state/super-desktop/prompts");
    super_desktop::platform::fs::ensure_private_dir(&journal).unwrap();
    super_desktop::platform::fs::atomic_write_private(
        &journal.join("sd_term_source.jsonl"),
        br#"{"at":1500,"text":"review this task"}"#,
    )
    .unwrap();
    let model = crate::workspace_model::LocalWorkspace::new(state);
    let window = SuperDesktopWindow::new(&app, || {}, Rc::new(crate::hotcorner::Zone::default()), model.state());
    window.window.set_size_request(920, 710);
    window.window.present();
    crate::test_isolation::wait_until("workspace layout", || {
        glib::MainContext::default().iteration(false);
        window.window.height() >= 710
    });
    let card = window.any_terminal_card(&source.session_name).unwrap();
    let header = crate::gtk_test::find_first::<gtk4::Box>(card.container.upcast_ref(), "term-header").unwrap();
    let controllers = header.observe_controllers();
    let click = (0..controllers.n_items())
        .filter_map(|i| controllers.item(i).and_downcast::<gtk4::GestureClick>())
        .find(|g| g.button() == gtk4::gdk::BUTTON_SECONDARY)
        .unwrap();
    click.emit_by_name::<()>("pressed", &[&1i32, &4f64, &5f64]);
    let menu = crate::gtk_test::find_first::<gtk4::Popover>(header.upcast_ref(), "agent-actions").unwrap();
    for heading in ["Agent", "Context", "Session"] {
        assert!(crate::gtk_test::find_where(menu.upcast_ref(), |w| {
            w.downcast_ref::<Label>()
                .is_some_and(|l| l.text() == heading && l.has_css_class("action-heading"))
        })
        .is_some());
    }
    menu.popdown();
    let shortcut = crate::gtk_test::find_first::<Button>(card.container.upcast_ref(), "handoff-shortcut").unwrap();
    shortcut.emit_clicked();
    let drawer = crate::gtk_test::find_first::<gtk4::Box>(window.window.upcast_ref(), "asset-drawer").unwrap();
    assert!(drawer.is_mapped());
    crate::test_isolation::wait_until("review opens with the submitted prompt", || {
        glib::MainContext::default().iteration(false);
        crate::gtk_test::find_where(drawer.upcast_ref(), |w| {
            w.downcast_ref::<TextView>().is_some_and(|v| {
                let b = v.buffer();
                v.is_editable()
                    && b.text(&b.start_iter(), &b.end_iter(), false)
                        .contains("review this task")
            })
        })
        .is_some()
    });
    let send = crate::gtk_test::find_where(drawer.upcast_ref(), |w| {
        w.downcast_ref::<Button>()
            .is_some_and(|b| b.label().as_deref() == Some("Send handoff"))
    })
    .unwrap();
    assert!(!send.is_sensitive());
    let bar = window.cli_harness_bar.borrow().clone().unwrap();
    bar.apply(&crate::harness_bar::HarnessState {
        keys: ["shell", "codex", "aider", "custom-build"].map(String::from).to_vec(),
        custom: vec![crate::harness_bar::CustomButton {
            id: "custom-build".into(),
            name: "Build".into(),
            icon: "🔮".into(),
        }],
        ready: true,
    });
    bar.set_compact(true);
    bar.set_order(&["aider".into(), "shell".into(), "custom-build".into(), "codex".into()]);
    let picker = crate::gtk_test::find_first::<gtk4::MenuButton>(drawer.upcast_ref(), "handoff-picker").unwrap();
    picker.popup();
    let popup = picker.popover().unwrap();
    let items = launchers(&window);
    assert_eq!(
        items.iter().map(|h| h.key.as_str()).collect::<Vec<_>>(),
        ["aider", "custom-build", "codex"]
    );
    assert_eq!(items[1].caption, "🔮 Build");
    assert!(items[2].logo.is_some() || items[2].caption.contains(crate::harness_bar::harness_label("codex").1));
    let buttons = crate::gtk_test::find_all::<Button>(popup.upcast_ref(), "handoff-new");
    assert_eq!(buttons.len(), 3);
    assert!(crate::gtk_test::find_where(buttons[1].upcast_ref(), |w| {
        w.downcast_ref::<Label>().is_some_and(|l| l.text() == "🔮 Build")
    })
    .is_some());
    if items[2].logo.is_some() {
        assert!(crate::gtk_test::find_where(buttons[2].upcast_ref(), |w| {
            w.downcast_ref::<Image>().is_some_and(|i| i.paintable().is_some())
        })
        .is_some());
    }
    if let Some(file) = std::env::var_os("SD_HANDOFF_PREVIEW") {
        crate::gtk_test::pump(350);
        crate::gtk_test::save_png(
            &popup.child().unwrap(),
            &std::path::Path::new(&file).with_extension("menu.png"),
        );
    }
    buttons[1].emit_clicked();
    assert_eq!(send.downcast_ref::<Button>().unwrap().label().unwrap(), "Create agent…");
    bar.set_order(&["codex".into(), "custom-build".into(), "aider".into()]);
    picker.popup();
    let buttons = crate::gtk_test::find_all::<Button>(popup.upcast_ref(), "handoff-new");
    assert!(buttons[0].tooltip_text().unwrap().contains(&*items[2].caption));
    let open = crate::gtk_test::find_all::<Button>(popup.upcast_ref(), "handoff-existing");
    assert_eq!(open.len(), 1);
    open[0].emit_clicked();
    assert_eq!(send.downcast_ref::<Button>().unwrap().label().unwrap(), "Send handoff");
    assert!(send.is_sensitive());
    let review = crate::gtk_test::find_where(drawer.upcast_ref(), |w| {
        w.downcast_ref::<gtk4::ToggleButton>()
            .is_some_and(|b| b.label().as_deref() == Some("Review"))
    })
    .unwrap()
    .downcast::<gtk4::ToggleButton>()
    .unwrap();
    review.emit_clicked();
    assert!(review.is_active());
    assert!(crate::gtk_test::find_where(drawer.upcast_ref(), |w| {
        w.downcast_ref::<Label>().is_some_and(|l| l.text() == MODES[1].1)
    })
    .is_some());
    crate::test_isolation::wait_until("panel layout", || {
        glib::MainContext::default().iteration(false);
        drawer.height() > 0
    });
    assert!(
        drawer.height() > 480,
        "panel {}x{}, window {}x{}",
        drawer.width(),
        drawer.height(),
        window.window.width(),
        window.window.height()
    );
    if let Some(file) = std::env::var_os("SD_HANDOFF_PREVIEW") {
        crate::gtk_test::pump(300);
        crate::gtk_test::save_png(&drawer, std::path::Path::new(&file));
    }
    PANELS.with(|p| p.close(&source.session_name));
    window.window.close();
}

#[cfg(target_os = "linux")]
#[test]
fn handoff_delivers_private_file_to_one_pane() {
    use crate::test_isolation::{private_root, rerun_in_private_root, wait_until, TmuxSession};
    use std::os::unix::fs::PermissionsExt;
    const ROOT: &str = "SD_HANDOFF_TEST";
    let Some((root, _server)) = private_root(ROOT) else {
        return rerun_in_private_root(
            "window::handoff::handoff_delivers_private_file_to_one_pane",
            ROOT,
            |_, _| {},
        );
    };
    let id = "sd_term_handoff";
    let target = fixture(id, &root);
    let script = root.join("agent.py");
    std::fs::write(
        &script,
        r#"
import sys, os
os.chdir(sys.argv[1])
open('/proc/self/comm','w').write('codex')
print('› ',flush=True)
for line in sys.stdin:
    with open('received','a') as out: out.write(line)
"#,
    )
    .unwrap();
    let _session = TmuxSession::start(
        id,
        &[],
        &["/usr/bin/python3", script.to_str().unwrap(), root.to_str().unwrap()],
    );
    let state = AppState {
        terminals: vec![target.clone()],
        ..AppState::default()
    };
    crate::state::save_state(&state);
    wait_until("agent composer", || {
        tmux::capture_visible_screen(id).is_some_and(|s| s.contains('›'))
    });
    let mut stale = target.clone();
    stale.id = "different".into();
    assert!(deliver(stale, 0, "wrong".into()).is_err());
    let body = "review this\nперевір";
    deliver(target, 1, body.into()).unwrap();
    wait_until("handoff submitted", || root.join("received").exists());
    let received = std::fs::read_to_string(root.join("received")).unwrap();
    assert_eq!(received.lines().count(), 1);
    assert!(received.contains(MODES[1].1) && received.contains("handoff.md"));
    assert!(!received.contains(body));
    let dir = std::fs::read_dir(files::store_dir().unwrap())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let file = std::fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o077, 0);
    assert_eq!(std::fs::read_to_string(file).unwrap(), body);
}
