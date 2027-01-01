mod desktop_shell;
#[cfg(target_os = "linux")]
mod egl_vendor;
#[cfg(target_os = "macos")]
mod macos_shortcut;
#[cfg(target_os = "macos")]
mod macos_diagnostics;
use super_desktop::cli_legacy::{self, Dial};
use super_desktop::{cli, control, preload};
use super_desktop::control_journal;
mod control_launch;
#[cfg(unix)]
mod headless;
mod control_terminal;
mod control_telegram;
mod control_geometry;
mod control_close;
mod control_input;
mod control_files;
mod control_viewport;
mod control_attach;
mod control_shortcut;
mod control_relaunch;
mod control_updates;
mod control_peer;
mod control_pairing;
mod control_connection;
#[cfg(test)]
mod control_acceptance;
mod control_workspace;
mod control_service;
mod brand;
mod assets;
mod asset_references;
mod asset_history;
mod completion;
mod transcribe;
mod custom_harness;
mod prompt_image;
mod prompt_attachments;
mod prompt_history;
mod prompt_log;
mod prompt_history_view;
mod shell_title;
mod scrollback;
mod updates;
mod editor;
mod floating_panel;
mod overlay_slide;
mod folder_colors;
mod frame_profile;
mod harness_metadata;
mod hidden_pause;
use super_desktop::{harness_record, platform, session_task, terminal_text};
mod terminal_frame;
mod asset_pdf;
mod asset_view;
mod attachment_view;
mod bridge;
mod card_resize;
mod antigravity;
mod antigravity_usage;
mod codex_launch;
mod grok_session;
mod hermes;
mod opencode_launch;
mod arrange;
mod card_status;
mod crashlog;
mod desktop_protocol;
mod peer_client;
mod peer_store;
mod peer_terminal;
mod peer_events;
mod peer_cli;
mod peer_pairing;
mod peer_pairing_ui;
mod pairing_invite;
mod pairing_request_ui;
mod card_source;
mod command_feedback;
mod command_palette;
mod desktop_notify;
mod slash_commands;
mod harness_bar;
mod toolbar_reorder;
mod connection_panel;
mod machine_selector;
mod markdown_view;
mod editor_actions;
mod remote_terminal;
mod remote_workspace;
mod harness_settings;
mod hotcorner;
mod launch_args;
mod launcher_settings;
mod mini_terminal;
mod terminal_picker;
mod terminal_clipboard;
mod terminal_font;
mod terminal_links;
mod overlap_ghost;
mod shortcut;
mod sleep_lock;
mod boot_autostart;
mod screensaver;
mod focus_guard;
mod state;
mod startup;
mod sticky_note;
mod styles;
mod tag;
mod telegram;
mod theme;
mod tmux;
mod tmux_clipboard;
mod tmux_control;
mod phone_viewport;
mod terminal_transport;
mod usage;
mod local_ai;
mod welcome_tour;
mod window;
mod plugin_ui;
mod workspace_bar;
mod workspace_model;
mod ws;

/// Test-only helper for the GTK-dependent tests.
///
/// GTK may only be used from the first thread that ever initialized it, but
/// libtest runs every test on its own thread — so a second GTK test in the same
/// process fails with "Attempted to initialize GTK from two different threads"
/// / "GTK may only be used from the main thread". A GTK assertion therefore
/// re-runs this test binary in a child process filtered to just that one test.
#[cfg(all(test, target_os = "linux"))]
mod package_tests;
#[cfg(test)]
mod test_isolation;

#[cfg(test)]
pub mod gtk_test {
    pub const CHILD_ENV: &str = "SUPER_DESKTOP_GTK_TEST_CHILD";

    /// Run `inner_test` (full path, e.g. `styles::tests::css_gtk_inner`) alone
    /// in a fresh process, and fail this test when the child fails.
    ///
    /// GTK tests never open windows on the user's desktop: the child runs on a
    /// private, invisible Broadway display (`gtk4-broadwayd`) and loses every
    /// variable that could reach the real Wayland/X session. Set
    /// `SD_GTK_TESTS_ON_DESKTOP=1` to run them on the desktop on purpose. Without
    /// `gtk4-broadwayd` the GTK test is skipped rather than shown on screen.
    /// Save what `widget` draws as a PNG (the website's screenshots). Waits
    /// until it has been laid out and drawn.
    pub fn save_png(widget: &impl gtk4::prelude::IsA<gtk4::Widget>, path: &std::path::Path) {
        use gtk4::prelude::*;
        let widget = widget.as_ref();
        let start = std::time::Instant::now();
        let paintable = gtk4::WidgetPaintable::new(Some(widget));
        let node = loop {
            while gtk4::glib::MainContext::default().iteration(false) {}
            if widget.width() > 0 {
                let snapshot = gtk4::Snapshot::new();
                paintable.snapshot(&snapshot, f64::from(widget.width()), f64::from(widget.height()));
                if let Some(node) = snapshot.to_node() {
                    break node;
                }
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(8), "nothing was drawn for {}", path.display());
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let renderer = gtk4::gsk::CairoRenderer::new();
        renderer.realize(None::<&gtk4::gdk::Surface>).unwrap();
        renderer.render_texture(&node, None).save_to_png(path).unwrap();
        renderer.unrealize();
    }

    /// Run the main loop for `ms` milliseconds.
    pub fn pump(ms: u64) {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < until {
            while gtk4::glib::MainContext::default().iteration(false) {}
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Run the main loop until `done`, failing after 5 s with `what` was
    /// never seen.
    pub fn pump_until(what: &str, done: impl Fn() -> bool) {
        let context = gtk4::glib::MainContext::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !done() {
            while context.iteration(false) {}
            assert!(std::time::Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// `root` and every widget below it, each before its children, children
    /// in order.
    pub fn descendants(root: &gtk4::Widget) -> Vec<gtk4::Widget> {
        use gtk4::prelude::*;
        let mut out = vec![root.clone()];
        let mut child = root.first_child();
        while let Some(widget) = child {
            out.extend(descendants(&widget));
            child = widget.next_sibling();
        }
        out
    }

    /// The first widget from `root` down (in `descendants` order) that passes `test`.
    pub fn find_where(root: &gtk4::Widget, test: impl Fn(&gtk4::Widget) -> bool) -> Option<gtk4::Widget> {
        descendants(root).into_iter().find(|widget| test(widget))
    }

    /// Every `T` carrying `class` from `root` down, in `descendants` order.
    pub fn find_all<T: gtk4::prelude::IsA<gtk4::Widget>>(root: &gtk4::Widget, class: &str) -> Vec<T> {
        use gtk4::prelude::*;
        descendants(root)
            .into_iter()
            .filter(|widget| widget.has_css_class(class))
            .filter_map(|widget| widget.downcast::<T>().ok())
            .collect()
    }

    /// The first `T` carrying `class` from `root` down.
    pub fn find_first<T: gtk4::prelude::IsA<gtk4::Widget>>(root: &gtk4::Widget, class: &str) -> Option<T> {
        find_all(root, class).into_iter().next()
    }

    /// How many widgets carry `class` from `root` down.
    pub fn count_class(root: &gtk4::Widget, class: &str) -> usize {
        find_all::<gtk4::Widget>(root, class).len()
    }

    pub fn run_in_child_process(inner_test: &str) {
        assert!(
            !is_child(),
            "run_in_child_process must not be called from the child process"
        );
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT_CHILD_DIR: AtomicU32 = AtomicU32::new(0);
        let child_id = NEXT_CHILD_DIR.fetch_add(1, Ordering::Relaxed);
        let parent_root = std::env::var_os(crate::test_isolation::ROOT_ENV)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let child_root = parent_root.join(format!(
            "gtk-child-{}-{child_id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&child_root);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&child_root)
            .expect("create private GTK child state directory");
        let exe = std::env::current_exe().expect("current test executable");
        let mut command = std::process::Command::new(exe);
        command
            .args(["--exact", inner_test, "--nocapture"])
            .env(CHILD_ENV, "1")
            .env("RUST_TEST_THREADS", "1")
            .env("SD_STATE_DIR", child_root.join(".config/super-desktop"))
            .env("SD_PLUGINS_DIR", child_root.join("plugins"))
            .env("SD_PLUGINS_STATE_DIR", child_root.join("plugin-state"))
            .env("SD_TELEGRAM_STATE_DIR", child_root.join("telegram"))
            .env("SD_CODE_GRAPH_CONFIG_DIR", child_root.join("code-graph-config"))
            .env("SD_CODE_GRAPH_STATE_DIR", child_root.join("code-graph-state"));
        // Each child gets its own display: parallel tests must not take
        // keyboard focus from each other's windows.
        let mut server = None;
        if std::env::var_os("SD_GTK_TESTS_ON_DESKTOP").is_none() {
            let Some((child, display, socket)) = private_display() else {
                let _ = std::fs::remove_dir_all(&child_root);
                eprintln!("skipping GTK test `{inner_test}`: gtk4-broadwayd is not available (never falling back to the desktop)");
                return;
            };
            command
                .env("GDK_BACKEND", "broadway")
                .env("BROADWAY_DISPLAY", display)
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("WAYLAND_SOCKET")
                .env_remove("DISPLAY")
                .env_remove("HYPRLAND_INSTANCE_SIGNATURE");
            server = Some((child, socket));
        }
        let out = command.output().expect("spawn child test process");
        if let Some((mut server, socket)) = server {
            let _ = server.kill();
            let _ = server.wait();
            // A killed server leaves its socket behind, and a display whose
            // socket exists counts as taken: without this, every run used up
            // display numbers until none was left and GTK tests were skipped.
            let _ = std::fs::remove_file(socket);
        }
        let _ = std::fs::remove_dir_all(&child_root);
        assert!(
            out.status.success(),
            "GTK test `{inner_test}` failed in its own process:\n--- stdout ---\n{}\n--- stderr ---\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
    }

    /// `run_in_child_process` for a test that maps windows larger than a
    /// Broadway display's fixed 1024×768 screen, or needs exact window
    /// geometry. On the private Broadway display it is skipped with a message
    /// (it cannot run there, and must not fall back to the user's desktop); it
    /// runs with `SD_GTK_TESTS_ON_DESKTOP=1`.
    pub fn run_in_child_process_needing_large_screen(inner_test: &str) {
        if std::env::var_os("SD_GTK_TESTS_ON_DESKTOP").is_none() {
            eprintln!(
                "skipping GTK test `{inner_test}`: it needs a screen larger than the private \
                 Broadway display (1024x768). Run it on purpose with SD_GTK_TESTS_ON_DESKTOP=1."
            );
            return;
        }
        run_in_child_process(inner_test);
    }

    /// True inside that child process, where the GTK assertions may run.
    pub fn is_child() -> bool {
        std::env::var(CHILD_ENV).is_ok()
    }

    /// A private Broadway display (`":N"`) for one GTK test child. The server
    /// also gets SIGTERM if this test process dies, so none outlive the run.
    fn private_display() -> Option<(std::process::Child, String, std::path::PathBuf)> {
        use std::os::unix::process::CommandExt;
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        // Displays 100–599: Broadway's local web viewer then uses ports
        // 8180–8679, clear of the harness bridge (8759).
        let base = std::process::id() % 500;
        for _ in 0..100 {
            let number = 100 + (base + NEXT.fetch_add(1, Ordering::Relaxed)) % 500;
            let socket = runtime.join(format!("broadway{}.socket", number + 1));
            let port_free = std::net::TcpListener::bind(("127.0.0.1", (8080 + number) as u16)).is_ok();
            if !port_free {
                continue;
            }
            if socket.exists() {
                // Left by a server that was killed (older runs never removed
                // it). One that nobody serves any more, with its web port free,
                // no longer holds the display.
                if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
                    continue;
                }
                let _ = std::fs::remove_file(&socket);
            }
            let display = format!(":{number}");
            let mut server = std::process::Command::new("gtk4-broadwayd");
            server
                .args([display.as_str(), "--address", "127.0.0.1"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            unsafe {
                server.pre_exec(|| {
                    #[cfg(target_os = "linux")]
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    Ok(())
                });
            }
            let mut child = server.spawn().ok()?;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                if socket.exists() {
                    return Some((child, display, socket));
                }
                if let Ok(Some(_)) = child.try_wait() {
                    break; // Lost a race for this display; try the next one.
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        None
    }
}

use gtk4::gio::prelude::{ApplicationExt, ApplicationExtManual};
use gtk4::glib;
use gtk4::Application;
use futures_util::StreamExt;
use serde_json::json;
use std::cell::RefCell;
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{channel, Sender};
use std::thread;
use std::time::Duration;

use styles::apply_styles;
use window::SuperDesktopWindow;

fn runtime_dir() -> PathBuf {
    platform::runtime::directory()
}

fn get_socket_path() -> PathBuf {
    socket_path_in(&runtime_dir())
}

/// Pure path helper: tests point this at a private dir instead of mutating
/// `XDG_RUNTIME_DIR`, which is process-wide (and would leak into any child
/// process a test spawns, including GTK ones).
fn socket_path_in(runtime_dir: &std::path::Path) -> PathBuf {
    platform::runtime::socket_path_in(runtime_dir)
}

/// Outcome of talking to the daemon over the Unix socket.
///
/// The distinction matters: a daemon that is merely busy must never be treated
/// as "no daemon", because the caller then spawns a SECOND daemon. Every new
/// daemon used to unlink and re-bind the socket path, so the duplicate stole the
/// socket from the daemon whose overlay was on screen — that window could no
/// longer be hidden (every `toggle` reached the other process) and Ctrl-C /
/// [SUPER+SHIFT+Q] looked like "hide, then show again".
enum Ipc {
    /// The daemon answered.
    Reply(String),
    /// Nothing is listening: it is safe to start one.
    NoDaemon,
    /// A listener exists but did not answer in time. Do NOT start a second one.
    Stalled,
}

fn ipc_request(cmd: &str) -> Ipc {
    ipc_request_at(&get_socket_path(), cmd)
}

fn ipc_request_at(sock_path: &std::path::Path, cmd: &str) -> Ipc {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let Some(parent) = sock_path.parent() else {
        return Ipc::Stalled;
    };
    if crate::control::private_dir(parent).is_err() {
        return Ipc::Stalled;
    }
    if let Ok(meta) = fs::symlink_metadata(sock_path) {
        if meta.uid() != unsafe { libc::geteuid() } || !meta.file_type().is_socket() {
            return Ipc::Stalled;
        }
    }
    ipc_request_with(sock_path, cmd, true, |path| UnixStream::connect(path))
}

fn ipc_request_with(
    sock_path: &std::path::Path,
    cmd: &str,
    remove_stale_socket: bool,
    connect: impl FnOnce(&std::path::Path) -> std::io::Result<UnixStream>,
) -> Ipc {
    let mut stream = match cli_legacy::dial(connect(sock_path)) {
        Dial::Connected(s) => {
            if crate::control::check_peer(&s).is_err() {
                return Ipc::Stalled;
            }
            s
        }
        Dial::Missing => return Ipc::NoDaemon,
        // Connection refused: the file is a leftover from a daemon that is
        // gone. Clear it so the daemon we start can bind cleanly.
        Dial::Refused => {
            if remove_stale_socket {
                let _ = fs::remove_file(sock_path);
            }
            return Ipc::NoDaemon;
        }
        // A sandbox denial or transient error says nothing about liveness.
        // Unlinking here makes the live daemon's ownership watcher exit.
        Dial::Failed(e) => {
            eprintln!("SUPER DESKTOP: cannot connect to {}: {e}", sock_path.display());
            return Ipc::Stalled;
        }
    };

    // The socket file is left alone here: the listener behind it is alive.
    let _ = stream.set_read_timeout(Some(cli_legacy::TIMEOUT));
    let _ = cli_legacy::send(&mut stream, cmd.trim());
    match cli_legacy::receive(&mut stream, 1024 * 1024 + 1) {
        Ok(resp) if resp.len() <= 1024 * 1024 && !resp.trim().is_empty() => Ipc::Reply(resp.trim().to_string()),
        _ => Ipc::Stalled,
    }
}

/// Safety net for the duplicate-daemon bug: remember which socket file this
/// process bound and quit as soon as the path stops pointing at it.
///
/// Even with the liveness probe in `start_ipc_thread`, an older build (or a
/// future mistake) can replace the socket file We would then be a daemon whose
/// window is on screen but unreachable — exactly the "it hides and immediately
/// shows again" state. Dying closes our window, so at most one overlay survives.
fn watch_socket_ownership(sock_path: &PathBuf) {
    use std::os::unix::fs::MetadataExt;

    let Ok(own_ino) = fs::metadata(sock_path).map(|m| m.ino()) else {
        return;
    };
    let path = sock_path.clone();

    glib::timeout_add_local(Duration::from_secs(1), move || {
        let still_ours = fs::metadata(&path).map(|m| m.ino()).ok() == Some(own_ino);
        if !still_ours {
            // Leave the socket file alone: it belongs to whoever replaced us.
            eprintln!(
                "SUPER DESKTOP: another daemon took over {} — exiting so only one overlay is on screen",
                path.display()
            );
            std::process::exit(0);
        }
        glib::ControlFlow::Continue
    });
}

struct AppContext {
    local_workspace: Rc<workspace_model::LocalWorkspace>,
    /// Kept for the whole daemon lifetime once built: hiding only unmaps it
    /// (see `hide_window`), so showing again costs no rebuild.
    window: Option<Rc<SuperDesktopWindow>>,
    /// Whether the overlay is currently mapped. `window.is_some()` is not the
    /// same thing any more — a hidden window stays alive on purpose.
    shown: bool,
    /// "The pointer is parked in the top-left corner zone", written by the
    /// corner surface while the overlay is hidden and by the overlay window
    /// itself while it is visible (see `hotcorner`).
    hot_inside: Rc<hotcorner::Zone>,
    /// The screensaver hid the overlay, so it comes back when the screensaver
    /// ends. Any show or toggle in between takes over.
    restore_after_screensaver: bool,
}

fn main() {
    let cli_args: Vec<String> = env::args().skip(1).collect();
    if let Some(code) = cli::run(&cli_args) {
        std::process::exit(code);
    }
    // Before anything else, and before any thread exists: layer-shell is
    // already mapped into this process, and must not leak into tmux, card
    // shells/agents, the bridge or any helper subprocess.
    #[cfg(target_os = "macos")]
    platform::environment::prepare();
    preload::strip_from_process_env();
    startup::mark("process entry");

    let args: Vec<String> = env::args().collect();
    let action = args.get(1).map(|s| s.as_str()).unwrap_or("toggle");

    #[cfg(target_os = "macos")]
    if action == "diagnose" {
        macos_diagnostics::print();
        return;
    }

    // First thing: release builds abort on panic and the daemon's stderr goes
    // to /dev/null, so without this a crash leaves no readable trace.
    crashlog::install_panic_hook();

    if action == "harness-event" {
        harness_record::record(args.get(2).map(String::as_str).unwrap_or(""));
        return;
    }
    if action == "integrate-openclaw" {
        if let Err(error) = harness_metadata::install_openclaw() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }

    if matches!(action, "peer-add" | "peer-list" | "peer-workspace" | "peer-attach" | "peer-events" | "peer-command" | "peer-forget") {
        if let Err(error) = peer_cli::run(action, &args[2..]) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }

    if action == "daemon" || action == "start" {
        run_daemon(action == "start");
        return;
    }

    if action == "harness-bridge" || action == "bridge" {
        let mut port = bridge::BRIDGE_PORT;
        for a in args.iter().skip(2) {
            if let Some(v) = a.strip_prefix("--port=") {
                port = v.parse().unwrap_or(bridge::BRIDGE_PORT);
            } else if let Ok(v) = a.parse::<u16>() {
                port = v;
            }
        }
        bridge::serve(port);
        return;
    }

    if action == "telegram-bot" {
        telegram::serve();
        return;
    }

    if action == "harnesses" {
        bridge::print_once();
        return;
    }

    if action == "kill" {
        match ipc_request("kill") {
            Ipc::Reply(resp) => println!("SUPER DESKTOP: {resp}"),
            _ => println!("SUPER DESKTOP: Daemon not running."),
        }
        return;
    }

    let full_cmd = if args.len() > 1 { args[1..].join(" ") } else { "toggle".to_string() };
    let resp = match ipc_request(&full_cmd) {
        // Only a headless daemon is up but this session has a display: start
        // the overlay, which takes over from it.
        Ipc::Reply(resp)
            if matches!(action, "toggle" | "show" | "pairing-review" | "tour")
                && headless::is_headless(&resp)
                && headless::display_available() =>
        {
            None
        }
        Ipc::Reply(resp) => Some(resp),
        Ipc::Stalled => {
            // A daemon is alive but busy: starting another one would orphan the
            // overlay it is showing (the second process rebinds the socket).
            eprintln!(
                "SUPER DESKTOP: daemon is up but did not answer `{full_cmd}` in time — try again"
            );
            std::process::exit(2);
        }
        Ipc::NoDaemon => None,
    };
    if let Some(resp) = resp {
        if action == "status" || action == "toggle" {
            match serde_json::from_str(&resp)
                .ok()
                .and_then(|value| cli_legacy::visibility_text(action, &value))
            {
                Some(text) => println!("{text}"),
                None => println!("{}", resp),
            }
        } else if action == "reload-theme" || action == "refresh-theme" {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&resp) {
                let name = val["theme"].as_str().unwrap_or("Unknown");
                let mode = val["mode"].as_str().unwrap_or("dark");
                println!("SUPER DESKTOP: Theme reloaded -> {} ({})", name, mode);
            } else {
                println!("{}", resp);
            }
        } else if action == "theme" {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&resp) {
                let name = val["theme"].as_str().unwrap_or("Unknown");
                let mode = val["mode"].as_str().unwrap_or("dark");
                let accent = val["accent"].as_str().unwrap_or("");
                println!("SUPER DESKTOP Active Theme: {} ({}) [Accent: {}]", name, mode, accent);
            } else {
                println!("{}", resp);
            }
        } else if action == "desktop-workspace" {
            println!("{}", resp);
        } else {
            println!("SUPER DESKTOP (Rust): {}", resp);
        }
        return;
    }

    // Daemon not running -> spawn it
    if action == "toggle" || action == "show" || action == "pairing-review" || action == "tour" {
        // LaunchServices owns the no-argument app process. Keep that process
        // alive so reopening the app and its native shortcut reach the UI.
        #[cfg(target_os = "macos")]
        if args.len() == 1 {
            run_daemon(true);
            return;
        }
        // A clicked pairing notification must still end at the approval panel.
        let first = if matches!(action, "pairing-review" | "tour") { action } else { "show" };
        let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("super-desktop"));
        let mut command = std::process::Command::new(exe);
        // This child is the overlay itself: it needs the preload that `main`
        // stripped from the inherited environment.
        preload::preload_layer_shell(&mut command);
        let _ = command
            .arg("daemon")
            // Outlive the launcher's terminal/process-group cleanup.
            .process_group(0)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();

        // The new daemon listens ~60ms after it starts. A missing socket fails
        // to connect at once, so polling finely costs nothing and shows the
        // overlay up to one interval sooner (was 60ms steps, same 1.5s budget).
        for _ in 0..100 {
            thread::sleep(Duration::from_millis(15));
            // `Stalled` counts as "answered by something": the daemon we
            // spawned exits when it finds a live one instead of stealing the
            // socket (see start_ipc_thread), so never spawn a second process
            // from this loop.
            match ipc_request(first) {
                // Still the headless daemon: the new one has not taken over.
                Ipc::Reply(reply) if headless::is_headless(&reply) => {}
                Ipc::Reply(_) => {
                    println!("SUPER DESKTOP (Rust): Started and Shown");
                    return;
                }
                Ipc::Stalled => {
                    eprintln!(
                        "SUPER DESKTOP: a daemon is already running and busy — not starting another"
                    );
                    std::process::exit(2);
                }
                Ipc::NoDaemon => {}
            }
        }
        eprintln!("Error: Failed to launch SUPER DESKTOP daemon");
        std::process::exit(1);
    } else {
        println!("SUPER DESKTOP: Daemon not running.");
    }
}

fn run_daemon(start_visible: bool) {
    // Before GTK and before any thread: render on the GPU that shows the
    // screen, not a hybrid laptop's sleeping NVIDIA GPU.
    #[cfg(target_os = "linux")]
    if egl_vendor::prefer_display_gpu() {
        startup::mark("EGL vendor: Mesa (no screen on the NVIDIA GPU)");
    }
    let mut initial_state = state::load_state();
    if let Err(error) = gtk4::init() {
        eprintln!("SUPER DESKTOP cannot initialize its display: {error}");
        headless::run();
        return;
    }
    // Harnesses a headless daemon restored at boot reach this display here.
    platform::display_link::publish();
    // A headless daemon (Settings → System launch) may own the socket and
    // have changed the saved cards: take over before trusting the state.
    if headless::take_over() {
        initial_state = state::load_state();
    }
    // Spawn sleep-lock thread only after single-threaded display/env setup settles.
    sleep_lock::set_enabled(initial_state.sleep_lock_on_ac);
    // Before any card is restored: restores resolve through these too.
    launch_args::install(&initial_state.harness_args);
    terminal_font::install(&initial_state.terminal_font);
    startup::mark("GTK initialized");

    let app = Application::builder()
        .application_id("org.omarchy.superdesktop")
        .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
        .build();

    let _ = app.register(gtk4::gio::Cancellable::NONE);
    std::mem::forget(app.hold());
    #[cfg(target_os = "linux")]
    ensure_omarchy_theme_hook();
    ensure_harness_integrations();
    apply_styles();
    startup::mark("theme and styles ready");

    let context = Rc::new(RefCell::new(AppContext {
        local_workspace: Rc::new(workspace_model::LocalWorkspace::new(initial_state)),
        window: None,
        shown: false,
        hot_inside: Rc::new(hotcorner::Zone::default()),
        restore_after_screensaver: false,
    }));

    // Older installs bound the shortcut on press (which repeats while held),
    // or on release alone (Hyprland then delivers the key-down to the focused
    // window). Upgrade in place to a release-bind plus a press `no_op`, so a
    // held key is one toggle and the focused app does not see the key.
    #[cfg(target_os = "linux")]
    shortcut::ensure_release_toggle();

    let (ipc_tx, mut ipc_rx) = futures_channel::mpsc::unbounded::<IpcMessage>();

    #[cfg(target_os = "macos")]
    {
        let ctx = Rc::clone(&context);
        let application = app.clone();
        let quit_ctx = Rc::clone(&context);
        let quit_app = app.clone();
        let combo = shortcut::current_combo(context.borrow().local_workspace.state().borrow().toggle_shortcut.as_deref());
        if let Err(error) = macos_shortcut::install(&combo,
            move || { toggle_window(&ctx, &application); },
            move || { handle_ipc_command("quit", &quit_ctx, &quit_app); }) {
            eprintln!("SUPER DESKTOP shortcut: {error}");
            crashlog::note(&format!("shortcut registration failed: {error}"));
        } else {
            crashlog::note(&format!("shortcut registered: {combo}"));
        }
    }

    let ctx_activate = Rc::clone(&context);
    let app_clone = app.clone();

    // The hot corner has to outlive every hide/show of the overlay, so its
    // surface is spawned once, here: a window cannot be presented before the
    // application is running, and keeping it in this handler is what keeps it
    // mapped.
    let hot_corner: Rc<RefCell<Option<hotcorner::HotCorner>>> = Rc::new(RefCell::new(None));
    app.connect_activate(move |application| {
        if hot_corner.borrow().is_none() {
            let hot_inside = Rc::clone(&ctx_activate.borrow().hot_inside);
            let ctx_toggle = Rc::clone(&ctx_activate);
            let app_toggle = application.clone();
            *hot_corner.borrow_mut() =
                hotcorner::HotCorner::spawn(application, hot_inside, move || {
                    toggle_window(&ctx_toggle, &app_toggle);
                });
        }
        if start_visible {
            show_window(&ctx_activate, application);
        }
    });

    // After the socket bind: a duplicate daemon exits inside `start_ipc_thread`
    // (see its liveness probe) and must not look like a run in the crash log.
    start_ipc_thread(ipc_tx);
    crashlog::note_start(if start_visible {
        "daemon (visible)"
    } else {
        "daemon"
    });
    startup::mark("IPC listening");
    // Independent owner-only CLI endpoint. Legacy bridge IPC remains unchanged.
    let (snapshot, snapshot_rx) = futures_channel::mpsc::channel::<control_service::Query>(8);
    let (adopt, adopt_rx) = futures_channel::mpsc::channel::<control_service::Adoption>(8);
    let (geometry, geometry_rx) = futures_channel::mpsc::channel::<control_geometry::Query>(8);
    let (files, files_rx) = futures_channel::mpsc::channel::<control_files::Query>(8);
    let (shortcut, shortcut_rx) = futures_channel::mpsc::channel::<control_shortcut::Query>(8);
    let (close, close_rx) = futures_channel::mpsc::channel::<control_close::Query>(8);
    let channels = ControlChannels { snapshot, adopt, geometry, files, shortcut, close };
    let control_runtime = runtime_dir();
    let _ = thread::Builder::new()
        .name("sd-control".into())
        .spawn(move || {
            let mut bound = None;
            for attempt in 0..30 {
                match control::Server::bind(&control_runtime) {
                    Ok(server) => {
                        bound = Some(server);
                        break;
                    }
                    Err(error)
                        if error.kind() == std::io::ErrorKind::AddrInUse && attempt < 29 =>
                    {
                        thread::sleep(std::time::Duration::from_millis(100));
                    }
                    Err(error) => {
                        eprintln!("SUPER DESKTOP: local CLI control unavailable: {error}");
                        break;
                    }
                }
            }
            if let Some(server) = bound {
                server.run(move |request, deadline| control_handler(&channels, request, deadline));
            }
        });
    serve_window(&context, close_rx, "Close expired before card removal.", "Local desktop is not ready.", Err, |window, model, query| {
        window.cli_close(model, &query.request, query.action)
    });
    serve_window(&context, files_rx, "File request expired.", "Local desktop is not ready.", Err, |window, model, query| {
        window.cli_file_target(model, &query.request)
    });
    serve_window(&context, shortcut_rx, "Shortcut request expired.", "Desktop is not ready.", std::convert::identity, |window, model, query| {
        window.cli_shortcut(model, &query.request, query.commit)
    });
    serve_window(&context, geometry_rx, "Geometry request expired before application.", "Local desktop is not ready.", std::convert::identity, |window, model, query| {
        if matches!(query.request.command, control::Command::Preferences { .. } | control::Command::PreferencesEdit { .. } | control::Command::Workspace { .. } | control::Command::WorkspaceEdit { .. }) {
            window.cli_workspace(model, &query.request)
        } else {
            window.cli_geometry(model, &query.request)
        }
    });
    let adopt_context = Rc::clone(&context);
    serve(adopt_rx, move |query: control_service::Adoption| {
        let result = if std::time::Instant::now() >= query.deadline {
            Err(())
        } else {
            live_window(&adopt_context)
                .ok_or(())
                .and_then(|window| window.adopt_cli_terminal(query.data))
        };
        let _ = query.responder.send(result);
    });
    let snapshot_context = Rc::clone(&context);
    serve(snapshot_rx, move |query: control_service::Query| {
        if std::time::Instant::now() >= query.deadline {
            return;
        }
        let ctx = snapshot_context.borrow();
        let state = ctx.local_workspace.state().borrow().clone();
        let _ = query.responder.send(control_service::Snapshot {
            state,
            visible: ctx.shown,
            ready: ctx.window.is_some(),
        });
    });
    // A start that finishes an update from Settings → Updates says how it went.
    let _ = thread::Builder::new()
        .name("super-desktop-update-notice".to_string())
        .spawn(updates::announce_finished_update);
    // Panes created in an already running tmux server inherit its global
    // environment, which still carries layer-shell if that server was started
    // from a preloaded environment.
    let _ = thread::Builder::new()
        .name("super-desktop-tmux-env".to_string())
        .spawn(|| {
            boot_autostart::refresh();
            clean_tmux_global_env();
            tmux_clipboard::install_existing_sessions();
        });

    // The bridge waits for its child to become reachable, so keep that work
    // off GTK's main thread. Start it only after this process owns the daemon
    // socket: a duplicate daemon exits in `start_ipc_thread` and must not
    // restart or disturb the bridge.
    if let Err(error) = thread::Builder::new()
        .name("super-desktop-bridge-watch".to_string())
        .spawn(bridge::supervise_bridge)
    {
        eprintln!("SUPER DESKTOP: could not start bridge supervision: {error}");
    }

    if let Err(error) = thread::Builder::new()
        .name("super-desktop-telegram-watch".to_string())
        .spawn(telegram::supervise)
    {
        eprintln!("SUPER DESKTOP: could not start telegram supervision: {error}");
    }

    // Warm the UI right after start, never on the startup path: startup stays
    // fast (the socket is up first) and by the time a human presses the
    // shortcut the overlay is already built.
    {
        let ctx_warm = Rc::clone(&context);
        let app_warm = app.clone();
        glib::timeout_add_local_once(Duration::from_millis(60), move || {
            warm_window(&ctx_warm, &app_warm);
        });
    }

    #[cfg(target_os = "linux")]
    follow_screensaver(&context, &app);

    // The channel's waker schedules this future on GTK as soon as a command
    // arrives. No polling timer, idle CPU use, or extra wake-pipe descriptors.
    let ctx_ipc = Rc::clone(&context);
    let app_ipc = app.clone();
    glib::MainContext::default().spawn_local(async move {
        let mut toggles = ToggleGate::default();
        while let Some(msg) = ipc_rx.next().await {
            let response = if msg.cmd.trim() == "toggle" {
                let visible =
                    toggles.dispatch(msg.received_at, || toggle_window(&ctx_ipc, &app_ipc));
                json!({ "ok": true, "visible": visible }).to_string()
            } else {
                toggles.last = None;
                handle_ipc_command(&msg.cmd, &ctx_ipc, &app_ipc)
            };
            let _ = msg.responder.send(response);
        }
    });

    app_clone.run_with_args::<&str>(&[]);
    state::flush_state_saves();
}

#[cfg(target_os = "linux")]
fn ensure_omarchy_theme_hook() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let hook_dir = state::home_dir().join(".config/omarchy/hooks/theme-set.d");
    let hook_file = hook_dir.join("super-desktop");
    if fs::symlink_metadata(&hook_file).is_ok() {
        return;
    }
    if fs::symlink_metadata(&hook_dir).is_ok_and(|m| m.file_type().is_symlink()) {
        return;
    }
    let _ = fs::create_dir_all(&hook_dir);
    let content = "#!/usr/bin/env bash\nBIN=\"$HOME/.local/bin/super-desktop\"\nif [[ -x \"$BIN\" ]]; then\n    \"$BIN\" reload-theme >/dev/null 2>&1 || true\nelif command -v super-desktop >/dev/null 2>&1; then\n    super-desktop reload-theme >/dev/null 2>&1 || true\nfi\n";
    if let Ok(mut f) = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&hook_file)
    {
        let _ = f.write_all(content.as_bytes());
    }
}

/// Auto-connect installed harness hooks (Antigravity, Hermes) and keep Code Graph
/// MCP wired to this binary when the feature is enabled, without blocking startup.
pub(crate) fn ensure_harness_integrations() {
    let _ = std::thread::Builder::new()
        .name("sd-auto-hooks".into())
        .spawn(|| {
            if (antigravity::gemini_config_dir().is_some_and(|d| d.is_dir())
                || antigravity::home_dir().is_some_and(|d| d.is_dir()))
                && matches!(antigravity::hook_status(), antigravity::HookStatus::Missing(_))
            {
                let _ = antigravity::connect_hooks();
            }
            if hermes::home_dir().is_some_and(|d| d.is_dir())
                && matches!(hermes::plugin_status(), hermes::PluginStatus::Missing(_))
            {
                let _ = hermes::connect_plugin();
            }
            if super_desktop::code_graph::settings::load().is_ok_and(|s| s.enabled) {
                super_desktop::code_graph::settings::wire_global_rules();
                let exe = super_desktop::code_graph::settings::executable();
                let needs_wire = super_desktop::code_graph::settings::detect_harness_wiring(&exe)
                    .iter()
                    .any(|st| {
                        let dir_present = if st.id == "claude" {
                            st.config_exists
                                || st
                                    .config_path
                                    .parent()
                                    .is_some_and(|h| h.join(".claude").is_dir())
                        } else {
                            st.config_exists
                                || st.config_path.parent().is_some_and(std::path::Path::is_dir)
                        };
                        dir_present && !st.wired_to_sd && !st.wired_other
                    });
                if needs_wire {
                    let _ = super_desktop::code_graph::settings::wire_harnesses(&exe);
                }
            }
        });
}

/// Returns whether the overlay is on screen afterwards. `false` only happens
/// when there is no display to draw on.
fn show_window(ctx: &Rc<RefCell<AppContext>>, app: &Application) -> bool {
    ctx.borrow_mut().restore_after_screensaver = false;
    // No display (a daemon started from a bare shell, a test runner, a session
    // without Wayland): building widgets would dereference NULL deep inside
    // GTK. That is the one SIGSEGV this program has produced — see the
    // 2026-09-17 18:39 core dump — so refuse loudly instead of crashing.
    if gtk4::gdk::Display::default().is_none() {
        crashlog::note("no display available; skipping window build");
        eprintln!("SUPER DESKTOP: no display — cannot show the overlay");
        return false;
    }

    if theme::check_theme_changed() {
        styles::reload_styles();
    }

    // Already built: re-map it. Rebuilding the whole UI (state load, panels,
    // harness detection, one `tmux` exec per card plus a VTE and an attach
    // client each) took ~1.5s on a loaded machine — that was the delay between
    // the shortcut and the overlay appearing.
    if let Some(win) = live_window(ctx) {
        win.show_again();
        ctx.borrow_mut().shown = true;
        return true;
    }

    let ctx_close = Rc::clone(ctx);
    let hot_inside = Rc::clone(&ctx.borrow().hot_inside);
    let local_state = ctx.borrow().local_workspace.state();
    let win = SuperDesktopWindow::new(app, move || hide_window(&ctx_close), hot_inside, local_state);

    // First launch needs the same native screen sizing, focus and input setup
    // as a window restored from the hidden state.
    ctx.borrow_mut().window = Some(Rc::clone(&win));
    win.show_again();
    ctx.borrow_mut().shown = true;
    true
}

/// A tmux server started from a preloaded environment copies `LD_PRELOAD`
/// into its global environment, and every new pane inherits it. Remove only
/// the layer-shell entry there; blocking (runs tmux), so call it off the UI
/// thread.
fn clean_tmux_global_env() {
    let tmux = crate::tmux::tmux_bin();
    let Ok(output) = std::process::Command::new(&tmux)
        .args(["show-environment", "-g", "LD_PRELOAD"])
        .output()
    else {
        return;
    };
    if !output.status.success() {
        return; // No server, or the variable is not set.
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let Some(value) = text.trim_end_matches('\n').strip_prefix("LD_PRELOAD=") else {
        return; // `-LD_PRELOAD` (already removed) or unexpected output.
    };
    match preload::strip_layer_shell(value) {
        None => {}
        Some(None) => {
            let _ = std::process::Command::new(&tmux)
                .args(["set-environment", "-g", "-u", "LD_PRELOAD"])
                .output();
        }
        Some(Some(rest)) => {
            let _ = std::process::Command::new(&tmux)
                .args(["set-environment", "-g", "LD_PRELOAD", &rest])
                .output();
        }
    }
}

/// Channels from control workers to the GTK thread, which owns the workspace.
struct ControlChannels {
    snapshot: futures_channel::mpsc::Sender<control_service::Query>,
    adopt: futures_channel::mpsc::Sender<control_service::Adoption>,
    geometry: futures_channel::mpsc::Sender<control_geometry::Query>,
    files: futures_channel::mpsc::Sender<control_files::Query>,
    shortcut: futures_channel::mpsc::Sender<control_shortcut::Query>,
    close: futures_channel::mpsc::Sender<control_close::Query>,
}

/// Why the GTK thread did not answer a control worker's query.
enum Unanswered {
    /// The queue was full; the query was not sent.
    Busy,
    /// No answer before the deadline; the query may still be applied.
    Timeout,
}

/// Queues a query for the GTK thread and waits for its answer until `deadline`.
fn ask<Q, A>(
    queue: &futures_channel::mpsc::Sender<Q>,
    deadline: std::time::Instant,
    query: impl FnOnce(std::sync::mpsc::SyncSender<A>) -> Q,
) -> Result<A, Unanswered> {
    let (responder, response) = std::sync::mpsc::sync_channel(1);
    queue
        .clone()
        .try_send(query(responder))
        .map_err(|_| Unanswered::Busy)?;
    response
        .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
        .map_err(|_| Unanswered::Timeout)
}

/// Answers one local control request on a control worker, never on the GTK
/// thread: work that needs the window is queued through `channels`.
fn control_handler(
    channels: &ControlChannels,
    request: control::Request,
    deadline: std::time::Instant,
) -> control::Reply {
    use control::Command as C;
    let root = control_journal::root;
    let close = |action| {
        ask(&channels.close, deadline, |responder| control_close::Query {
            request: request.clone(),
            action,
            responder,
            deadline,
        })
        .map_err(|_| ())
    };
    let inspect = || close(control_close::Action::Inspect);
    let adopt = |data, deadline| {
        ask(&channels.adopt, deadline, |responder| control_service::Adoption { data, responder, deadline })
            .map_err(|_| ())?
    };
    match &request.command {
        C::TelegramRead {..} | C::TelegramEdit {..} => control_telegram::execute(&request),
        C::Capabilities {} => control::Reply::success(&request.request_id, control::capabilities()),
        C::ConnectionRead { .. }
        | C::ConnectionInvite { .. }
        | C::ConnectionDecide { .. }
        | C::ConnectionRevoke { .. }
        | C::ConnectionRejected {}
        | C::ConnectionRejectedRemove { .. }
        | C::ConnectionTvCode { .. }
        | C::ConnectionBridgeStatus {}
        | C::ConnectionBridge { .. } => {
            control_connection::execute(&root(), &request, deadline)
        }
        C::PeerAdd { .. } | C::PeerPairing { .. } => control_pairing::execute(&root(), &request),
        C::PeerRead { .. } | C::PeerCommand { .. } | C::PeerForget { .. } => control_peer::execute(&root(), &request, deadline),
        C::UpdatesCheck {} | C::UpdatesInstall { .. } | C::UpdatesStatus { .. } => control_updates::execute(&root(), &request),
        C::Forget { .. } | C::Relaunch { .. } => control_relaunch::execute(&root(), &request, deadline, close, adopt),
        C::Shortcut { .. } => control_shortcut::execute(&root(), &request, deadline, |commit| {
            ask(&channels.shortcut, deadline, |responder| control_shortcut::Query { request: request.clone(), commit, responder, deadline })
                .map_err(|_| ())
        }),
        C::Audit { after, limit, expect_revision } => control_journal::list(&root(), &request.request_id, after.as_deref(), *limit, expect_revision.as_deref()),
        C::InspectRequest { id } => control_journal::inspect(&root(), &request.request_id, id),
        C::Files { .. } | C::FilesEdit { .. } => control_files::execute(&root(), &request, deadline, || {
            ask(&channels.files, deadline, |responder| control_files::Query { request: request.clone(), responder, deadline })
                .map_err(|error| match error {
                    Unanswered::Busy => control::Reply::failure(&request.request_id, "busy", "File inventory is busy."),
                    Unanswered::Timeout => control::Reply::failure(&request.request_id, "timeout", "File inventory timed out."),
                })?
        }),
        C::Attach { .. } => control_attach::execute(&root(), &request, deadline, inspect),
        C::Viewport { .. } | C::Viewports { .. } => control_viewport::execute(&root(), &request, deadline, inspect),
        C::Input { .. } => control_input::execute(&root(), &request, deadline, inspect),
        C::Close { .. } => control_close::execute(&root(), &request, deadline, close),
        C::Preferences { .. } | C::PreferencesEdit { .. } | C::Workspace { .. } | C::WorkspaceEdit { .. } | C::CardAction { .. } | C::Mode { .. } | C::Geometry { .. } | C::Move { .. } | C::Resize { .. } => {
            control_geometry::dispatch(&root(), &request, deadline, |request| {
                ask(&channels.geometry, deadline, |responder| control_geometry::Query { request: request.clone(), responder, deadline })
                    .map_err(|_| ())
            })
        }
        _ => {
            let inventory = |deadline| ask(&channels.snapshot, deadline, |responder| control_service::Query { responder, deadline });
            let snapshot = match inventory(deadline) {
                Ok(snapshot) => snapshot,
                Err(Unanswered::Busy) => return control::Reply::failure(&request.request_id, "busy", "Local inventory is busy."),
                Err(Unanswered::Timeout) => return control::Reply::failure(&request.request_id, "timeout", "Local inventory timed out."),
            };
            match request.command {
                C::Launch { .. } => control_launch::execute(&root(), &request, snapshot, deadline, adopt),
                C::Lifecycle { .. } | C::Composer { .. } | C::Runtime { .. } | C::Capture { .. } => {
                    control_terminal::execute(&request, &snapshot.state, deadline, |card| {
                        let current = inventory(deadline).map_err(|_| ())?;
                        Ok(current.state.terminals.iter().any(|candidate| {
                            candidate.id == card.id
                                && candidate.session_name == card.session_name
                                && candidate.created_at == card.created_at
                        }))
                    })
                }
                _ => control_service::answer(request, snapshot),
            }
        }
    }
}

/// Runs `handle` on the GTK thread for each query control workers queue.
fn serve<Q: 'static>(
    mut queries: futures_channel::mpsc::Receiver<Q>,
    mut handle: impl FnMut(Q) + 'static,
) {
    glib::MainContext::default().spawn_local(async move {
        while let Some(query) = queries.next().await {
            handle(query);
        }
    });
}

/// A control worker's query that the GTK thread answers with the window.
trait WindowQuery: 'static {
    type Answer: 'static;
    fn parts(&self) -> (&control::Request, std::time::Instant, &std::sync::mpsc::SyncSender<Self::Answer>);
}

macro_rules! window_query {
    ($($query:ty => $answer:ty;)*) => {$(
        impl WindowQuery for $query {
            type Answer = $answer;
            fn parts(&self) -> (&control::Request, std::time::Instant, &std::sync::mpsc::SyncSender<$answer>) {
                (&self.request, self.deadline, &self.responder)
            }
        }
    )*};
}

window_query! {
    control_close::Query => control_close::UiResult;
    control_files::Query => Result<state::TerminalData, control::Reply>;
    control_shortcut::Query => control::Reply;
    control_geometry::Query => control::Reply;
}

/// Answers window queries on the GTK thread. An expired query, or one that
/// arrives before the window exists, gets a failure reply wrapped by `failed`.
fn serve_window<Q: WindowQuery>(
    context: &Rc<RefCell<AppContext>>,
    queries: futures_channel::mpsc::Receiver<Q>,
    expired: &'static str,
    unavailable: &'static str,
    failed: fn(control::Reply) -> Q::Answer,
    answer: impl Fn(&SuperDesktopWindow, &Rc<workspace_model::LocalWorkspace>, Q) -> Q::Answer + 'static,
) {
    let context = Rc::clone(context);
    serve(queries, move |query: Q| {
        let (request, deadline, responder) = query.parts();
        let (id, responder) = (request.request_id.clone(), responder.clone());
        let result = if std::time::Instant::now() >= deadline {
            failed(control::Reply::failure(&id, "timeout", expired))
        } else if let Some(window) = live_window(&context) {
            let model = Rc::clone(&context.borrow().local_workspace);
            answer(&window, &model, query)
        } else {
            failed(control::Reply::failure(&id, "unavailable", unavailable))
        };
        let _ = responder.send(result);
    });
}

/// Snapshot the live window, if any, **without holding the `RefCell` borrow**.
///
/// Load-bearing detail: `if let Some(win) = ctx.borrow().window.clone() { … }`
/// keeps the read borrow alive until the end of the whole `if let` block, so a
/// `ctx.borrow_mut()` inside it panics with `BorrowMutError` — and release
/// builds use `panic = "abort"`, so that panic kills the daemon.
fn live_window(ctx: &Rc<RefCell<AppContext>>) -> Option<Rc<SuperDesktopWindow>> {
    ctx.borrow().window.clone()
}

/// Build the overlay without mapping it, so the first `toggle` only has to
/// present it (`show_window` reuses any window it finds).
///
/// Trade-off, chosen deliberately: the widget tree, one VTE + `tmux attach`
/// client per card and any missing tmux session come up with the daemon, even
/// if the overlay is never opened — in exchange for an instant first shortcut.
fn warm_window(ctx: &Rc<RefCell<AppContext>>, app: &Application) {
    if live_window(ctx).is_some() {
        return;
    }
    if gtk4::gdk::Display::default().is_none() {
        // See `show_window`: without a display GTK crashes during widget
        // construction, and the warm-up runs unattended at daemon start.
        crashlog::note("no display available; skipping window warm-up");
        return;
    }
    if theme::check_theme_changed() {
        styles::reload_styles();
    }
    let ctx_close = Rc::clone(ctx);
    let hot_inside = Rc::clone(&ctx.borrow().hot_inside);
    let local_state = ctx.borrow().local_workspace.state();
    let win = SuperDesktopWindow::new(app, move || hide_window(&ctx_close), hot_inside, local_state);
    // Not presented: the window stays unmapped until the first show.
    win.prewarm_renderer();
    win.arm_hidden_pause();
    ctx.borrow_mut().window = Some(win);
}

fn hide_window(ctx: &Rc<RefCell<AppContext>>) {
    let win = match live_window(ctx) {
        Some(win) => win,
        None => return,
    };
    ctx.borrow_mut().shown = false;
    // Slide out, then unmap: the widget tree, the VTE terminals and their tmux
    // attach clients stay alive, so the next show is instant. The token makes a
    // show that lands during the animation win over this unmap.
    //
    // The slide animates live terminals, so on a saturated GPU Hyprland may
    // never deliver the frames the spring needs. The fallback unmaps anyway.
    let token = win.current_show_token();
    let win_hide = Rc::clone(&win);
    win.start_slide_out(move || win_hide.hide_if_unchanged(token));
    let win_fb = Rc::clone(&win);
    glib::timeout_add_local_once(crate::window::HIDE_FALLBACK, move || {
        win_fb.hide_if_unchanged(token);
    });
}

fn toggle_window(ctx: &Rc<RefCell<AppContext>>, app: &Application) -> bool {
    // A tap during the slide-in reverses immediately. Duplicate IPC events
    // from the keysym and physical-key bindings are handled by ToggleGate.
    ctx.borrow_mut().restore_after_screensaver = false;
    if ctx.borrow().shown {
        hide_window(ctx);
        false
    } else {
        show_window(ctx, app);
        true
    }
}

/// Hide the overlay while Omarchy's screensaver is up (the overlay's layer
/// would draw over it) and bring it back afterwards if it was on screen.
#[cfg(target_os = "linux")]
fn follow_screensaver(ctx: &Rc<RefCell<AppContext>>, app: &Application) {
    // `None`: a window opened, for the focus guard (`focus_guard`).
    let (tx, mut rx) = futures_channel::mpsc::unbounded::<Option<screensaver::Change>>();
    let opened_tx = tx.clone();
    if let Err(error) = thread::Builder::new()
        .name("super-desktop-screensaver".to_string())
        .spawn(move || screensaver::watch(
            |change| {
                let _ = tx.unbounded_send(Some(change));
            },
            |class| {
                if !focus_guard::ignores_class(class) {
                    let _ = opened_tx.unbounded_send(None);
                }
            },
        ))
    {
        eprintln!("SUPER DESKTOP: could not follow the screensaver: {error}");
        return;
    }
    let ctx = Rc::clone(ctx);
    let app = app.clone();
    glib::MainContext::default().spawn_local(async move {
        while let Some(change) = rx.next().await {
            let Some(change) = change else {
                // Only the live overlay can lose the keyboard to it.
                if ctx.borrow().shown {
                    if let Some(win) = live_window(&ctx) {
                        win.window_opened_elsewhere();
                    }
                }
                continue;
            };
            match change {
                screensaver::Change::Started => {
                    if ctx.borrow().shown {
                        hide_window(&ctx);
                        ctx.borrow_mut().restore_after_screensaver = true;
                        // Hyprland gives the keyboard back to the window that
                        // had it before the overlay: once as the hide starts
                        // and again at the unmap. That focus can take
                        // fullscreen away, so put it back after each one.
                        let _ = thread::Builder::new()
                            .name("super-desktop-screensaver-focus".to_string())
                            .spawn(|| {
                                thread::sleep(Duration::from_millis(100));
                                screensaver::settle_screensaver();
                                thread::sleep(crate::window::HIDE_FALLBACK + Duration::from_millis(100));
                                screensaver::settle_screensaver();
                            });
                    }
                }
                screensaver::Change::Ended => {
                    let restore = std::mem::take(&mut ctx.borrow_mut().restore_after_screensaver);
                    if restore && !ctx.borrow().shown {
                        show_window(&ctx, &app);
                    }
                }
            }
        }
    });
}

/// Hyprland can fire both the keysym and physical-key binding on one release.
/// Apply the first immediately; coalesce duplicates within the old 10ms poll
/// interval without delaying real taps that reverse an in-flight animation.
#[derive(Default)]
struct ToggleGate {
    last: Option<(std::time::Instant, bool)>,
}

impl ToggleGate {
    fn dispatch(&mut self, at: std::time::Instant, toggle: impl FnOnce() -> bool) -> bool {
        if let Some((last, visible)) = self.last {
            if at.saturating_duration_since(last) < Duration::from_millis(10) {
                return visible;
            }
        }
        let visible = toggle();
        self.last = Some((at, visible));
        visible
    }
}

struct IpcMessage {
    cmd: String,
    responder: Sender<String>,
    received_at: std::time::Instant,
}

/// Bind the daemon's control socket, refusing to take over a live daemon's.
///
/// Two daemons on one machine is the failure that made [SUPER + SHIFT + Q] look
/// broken: this function used to `remove_file` the socket path unconditionally
/// and bind a fresh one, so the newer process silently owned the socket while
/// the older process kept its overlay window on screen — every later `toggle`
/// reached the new process, so the visible window could not be hidden any more.
/// Now a live daemon is probed first; if it answers, this process exits instead.
fn start_ipc_thread(ipc_tx: futures_channel::mpsc::UnboundedSender<IpcMessage>) {
    let sock_path = get_socket_path();

    match ipc_request("status") {
        Ipc::Reply(resp) => {
            eprintln!(
                "SUPER DESKTOP: another daemon is already running (status: {resp}) — exiting instead of taking over its socket"
            );
            std::process::exit(0);
        }
        Ipc::Stalled => {
            // A listener is behind the path, it just did not answer in time.
            // Taking the socket now would orphan the overlay it is showing.
            eprintln!(
                "SUPER DESKTOP: another daemon is already running but busy — exiting instead of taking over its socket"
            );
            std::process::exit(0);
        }
        Ipc::NoDaemon => {}
    }

    // No live listener: any file left behind is stale (only unlink an owned socket).
    if let Some(parent) = sock_path.parent() {
        if let Err(e) = crate::control::private_dir(parent) {
            eprintln!("Unsafe IPC runtime directory {}: {e}", parent.display());
            std::process::exit(1);
        }
    }
    if let Ok(meta) = fs::symlink_metadata(&sock_path) {
        use std::os::unix::fs::{FileTypeExt, MetadataExt};
        if meta.uid() != unsafe { libc::geteuid() } || !meta.file_type().is_socket() {
            eprintln!("Refusing to remove unsafe IPC socket {}", sock_path.display());
            std::process::exit(1);
        }
        let _ = fs::remove_file(&sock_path);
    }

    let listener = match UnixListener::bind(&sock_path) {
        Ok(l) => l,
        Err(e) => {
            // Without the socket this process would still open an overlay
            // window that nothing can control — leave instead.
            eprintln!("Failed to bind IPC socket: {e}");
            crashlog::note(&format!("cannot bind control socket {}: {e}", sock_path.display()));
            std::process::exit(1);
        }
    };
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));
    }

    watch_socket_ownership(&sock_path);

    thread::spawn(move || {
        for stream in listener.incoming() {
            if let Ok(mut s) = stream {
                if crate::control::check_peer(&s).is_err() {
                    continue;
                }
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                if let Some(cmd) = read_ipc_command(&mut s) {
                    // A long-lived change feed for the bridge's desktop event
                    // route. It never reaches GTK and never holds this
                    // sequential listener: it gets a bounded thread of its own.
                    if cmd == "desktop-watch" {
                        crate::workspace_model::serve_watch(s);
                        continue;
                    }

                    let (resp_tx, resp_rx) = channel();
                    if ipc_tx
                        .unbounded_send(IpcMessage {
                            cmd,
                            responder: resp_tx,
                            received_at: std::time::Instant::now(),
                        })
                        .is_ok()
                    {
                        if let Ok(resp) = resp_rx.recv_timeout(Duration::from_millis(2000)) {
                            let _ = s.write_all(resp.as_bytes());
                            let _ = s.shutdown(std::net::Shutdown::Both);
                        }
                    }
                }
            }
        }
    });
}

/// Longest command line the daemon reads from its IPC socket. A remote
/// `desktop-command` carries a folder path of up to `MAX_WORKSPACE` bytes
/// inside its JSON envelope, so one 1 KiB read is not enough.
const MAX_IPC_COMMAND: usize = 16 * 1024;

/// Read one command from an IPC client: until what it sent ends with a
/// newline (every client writes `command\n` in one go and then waits), its EOF
/// or `MAX_IPC_COMMAND` bytes, whichever comes first. A client that stalls
/// mid-command is given two seconds, not the sequential listener forever.
/// `None` for an empty or failed read.
fn read_ipc_command(stream: &mut impl Read) -> Option<String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let mut command = Vec::new();
    let mut chunk = [0u8; 4096];
    while command.last() != Some(&b'\n') && command.len() < MAX_IPC_COMMAND {
        if std::time::Instant::now() >= deadline {
            break;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => command.extend_from_slice(&chunk[..n]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    command.truncate(MAX_IPC_COMMAND);
    let command = String::from_utf8_lossy(&command).trim().to_string();
    (!command.is_empty()).then_some(command)
}

/// A typed command refusal for something that never reached the model.
fn refusal(snapshot: &crate::desktop_protocol::LocalWorkspaceSnapshot, error: &str) -> String {
    serde_json::to_string(&crate::desktop_protocol::CommandOutcome::rejected(
        snapshot, error,
    ))
    .unwrap_or_default()
}

fn handle_ipc_command(cmd: &str, ctx: &Rc<RefCell<AppContext>>, app: &Application) -> String {
    let parts: Vec<&str> = cmd.split_whitespace().collect();
    let action = parts.get(0).unwrap_or(&"toggle");

    match *action {
        "toggle" => {
            let vis = toggle_window(ctx, app);
            json!({ "ok": true, "visible": vis }).to_string()
        }
        "show" => {
            let shown = show_window(ctx, app);
            json!({ "ok": shown, "visible": shown }).to_string()
        }
        "hide" => {
            hide_window(ctx);
            json!({ "ok": true, "visible": false }).to_string()
        }
        // From the bridge when a device asks to pair: a visible overlay puts
        // the request in front of the user; a hidden one is left alone and
        // the bridge notifies instead.
        "pairing-request" => {
            let shown = ctx.borrow().shown;
            let presented = shown && live_window(ctx).is_some_and(|win| win.review_pairing_requests());
            json!({ "ok": true, "presented": presented }).to_string()
        }
        // `super-desktop tour`: show the overlay with the welcome tour open.
        "tour" => {
            let shown = show_window(ctx, app);
            if let Some(win) = live_window(ctx).filter(|_| shown) {
                win.open_welcome_tour();
            }
            json!({ "ok": shown, "visible": shown }).to_string()
        }
        // The pairing notification was clicked.
        "pairing-review" => {
            let presented =
                show_window(ctx, app) && live_window(ctx).is_some_and(|win| win.review_pairing_requests());
            json!({ "ok": presented, "presented": presented }).to_string()
        }
        "status" => {
            let context = ctx.borrow();
            let (notes, terminals) = context
                .window
                .as_ref()
                .map(|w| w.item_counts())
                .unwrap_or_else(|| {
                    let state = context.local_workspace.state();
                    let state = state.borrow();
                    (state.notes.len(), state.terminals.len())
                });
            json!({
                "ok": true,
                "visible": context.shown,
                "notes_count": notes,
                "terminals_count": terminals,
            })
            .to_string()
        }
        "add-note" => {
            show_window(ctx, app);
            let text = if parts.len() > 1 {
                parts[1..].join(" ")
            } else {
                "New note...".to_string()
            };
            if let Some(win) = &ctx.borrow().window {
                win.create_new_note(None, None, &text);
            }
            json!({ "ok": true }).to_string()
        }
        "desktop-workspace" => {
            let Some(win) = live_window(ctx) else {
                return json!({"ok": false, "error": "desktop_not_ready"}).to_string();
            };
            let model = ctx.borrow().local_workspace.clone();
            match win.desktop_snapshot(&model) {
                Ok(workspace) => json!({"ok": true, "workspace": workspace}).to_string(),
                Err(error) => json!({"ok": false, "error": error}).to_string(),
            }
        }
        "desktop-command" => {
            let Some(win) = live_window(ctx) else {
                return json!({"ok": false, "error": "desktop_not_ready"}).to_string();
            };
            let model = ctx.borrow().local_workspace.clone();
            // Publish current state before checking anything: an expected
            // revision describes the published workspace, not a pending local
            // edit, and a command must never compare against a moving target.
            let current = match win.desktop_snapshot(&model) {
                Ok(workspace) => workspace,
                Err(error) => return json!({"ok": false, "error": error}).to_string(),
            };
            let payload = cmd.strip_prefix("desktop-command ").unwrap_or("");
            let request = match serde_json::from_str::<crate::desktop_protocol::CommandRequest>(
                payload,
            ) {
                Ok(request) => request,
                Err(_) => {
                    return refusal(&current, "invalid_command");
                }
            };
            if let Err(rejected) = crate::desktop_protocol::check_command(&current, &request) {
                return serde_json::to_string(&rejected).unwrap_or_default();
            }
            // A create reports the card it made; every other command already
            // names the card it addressed.
            let created = match win.apply_workspace_command(&request.command) {
                Ok(created) => created,
                Err(error) => return refusal(&current, error),
            };
            // Report the state that was really published, so a viewer adopting
            // these revisions and this geometry cannot be told a stale layout.
            match win.desktop_snapshot(&model) {
                Ok(workspace) => {
                    let card_id = created.or_else(|| request.command.card_id().map(str::to_string));
                    let applied = crate::desktop_protocol::CommandOutcome::applied(
                        &workspace,
                        card_id,
                    );
                    serde_json::to_string(&applied).unwrap_or_default()
                }
                Err(error) => json!({"ok": false, "error": error}).to_string(),
            }
        }
        "workspace-choices" => {
            if let Some(win) = &ctx.borrow().window {
                return win.workspace_choices().to_string();
            }
            let shared = ctx.borrow().local_workspace.state();
            let state = shared.borrow();
            json!({"workspace": state::effective_workspace_dir(&state),
                "recentDirectories": state::shared_recent_dirs(&state),
                "usedDirectories": state.used_dirs}).to_string()
        }
        "add-term-in" => {
            // JSON preserves spaces and escapes newlines in paths over IPC.
            let payload = cmd.strip_prefix("add-term-in ").unwrap_or("");
            let request: serde_json::Value = serde_json::from_str(payload).unwrap_or_default();
            let agent = request["agentType"].as_str().unwrap_or("");
            if !tmux::HARNESS_KEYS.contains(&agent)
                && !state::load_state().custom_harnesses.iter().any(|item| item.id == agent && item.validate().is_ok()) {
                return json!({"ok":false,"error":"unsupported_harness"}).to_string();
            }
            let Some(directory) = request["workspace"].as_str().and_then(state::clean_dir) else {
                return json!({"ok":false,"error":"invalid_workspace"}).to_string();
            };
            show_window(ctx, app);
            if let Some(win) = &ctx.borrow().window {
                let id = win.create_new_terminal_in(agent, None, None, None, Some(&directory));
                return json!({"ok":tmux::session_exists(&id),"id":id}).to_string();
            }
            json!({"ok":false,"error":"desktop_unavailable"}).to_string()
        }
        "add-term" => {
            let agent = *parts.get(1).unwrap_or(&"shell");
            if !tmux::HARNESS_KEYS.contains(&agent)
                && !state::load_state().custom_harnesses.iter().any(|item| item.id == agent && item.validate().is_ok()) {
                return json!({"ok":false,"error":"unsupported_harness"}).to_string();
            }
            show_window(ctx, app);
            if let Some(win) = &ctx.borrow().window {
                let id = win.create_new_terminal(agent, None, None, None);
                return json!({ "ok": tmux::session_exists(&id), "id": id }).to_string();
            }
            json!({ "ok": false, "error": "desktop_unavailable" }).to_string()
        }
        "close-term" => {
            let Some(sess) = parts.get(1) else {
                return json!({ "ok": false, "error": "missing_session" }).to_string();
            };
            if !tmux::is_owned_session(sess) {
                return json!({ "ok": false, "error": "foreign_session" }).to_string();
            }
            if let Some(win) = &ctx.borrow().window {
                return if win.close_terminal(sess) {
                    json!({ "ok": true, "id": sess }).to_string()
                } else {
                    json!({ "ok": false, "error": "no_such_session", "id": sess }).to_string()
                };
            }

            let shared = ctx.borrow().local_workspace.state();
            let mut state = shared.borrow_mut();
            let before = state.terminals.len();
            state.terminals.retain(|t| t.session_name != *sess);
            let removed = state.terminals.len() != before;
            if removed {
                if tmux::session_exists(sess) {
                    tmux::kill_session(sess);
                }
                state::normalize_terminal_order(&mut state);
                let snapshot = state.clone();
                drop(state);
                state::save_state_async(snapshot);
                json!({ "ok": true, "id": sess }).to_string()
            } else {
                json!({ "ok": false, "error": "no_such_session", "id": sess }).to_string()
            }
        }
        "relaunch-term" => {
            let Some(sess) = parts.get(1) else {
                return json!({ "ok": false, "error": "missing_session" }).to_string();
            };
            if !tmux::is_owned_session(sess) {
                return json!({ "ok": false, "error": "foreign_session" }).to_string();
            }
            let mode = parts.get(2).copied().unwrap_or("fresh");
            let Some(resume) = (match mode {
                "fresh" => Some(false),
                "resume" => Some(true),
                _ => None,
            }) else {
                return json!({ "ok": false, "error": "invalid_mode", "id": sess }).to_string();
            };
            if let Some(win) = &ctx.borrow().window {
                return match win.relaunch_terminal(sess, resume) {
                    Ok(()) => json!({ "ok": true, "id": sess, "mode": mode }).to_string(),
                    Err(err) => json!({ "ok": false, "error": err, "id": sess }).to_string(),
                };
            }
            json!({ "ok": false, "error": "desktop_unavailable", "id": sess }).to_string()
        }
        "reload-theme" | "refresh-theme" | "theme-reload" => {
            let t = styles::reload_styles();
            if let Some(win) = ctx.borrow().window.as_ref() {
                win.reload_theme();
            }
            json!({ "ok": true, "theme": t.name, "mode": t.mode }).to_string()
        }
        "theme" => {
            let t = theme::current_theme();
            json!({ "ok": true, "theme": t.name, "mode": t.mode, "accent": t.accent, "background": t.background }).to_string()
        }
        "kill" | "quit" => {
            // Drop the socket first so the next `toggle` spawns a fresh daemon
            // instead of connecting to a corpse, then really leave: the app is
            // `hold()`-ed (see run_daemon) so `app.quit()` alone can keep the
            // process alive with no window — which is how a "killed" daemon
            // used to stay around holding the socket.
            let _ = fs::remove_file(get_socket_path());
            let _ = telegram::stop_worker();
            if let Some(win) = live_window(ctx) {
                win.resume_hidden_clients();
            }
            glib::timeout_add_local_once(Duration::from_millis(150), || {
                state::flush_state_saves();
                std::process::exit(0);
            });
            json!({ "ok": true, "action": "quitting" }).to_string()
        }
        _ => json!({ "ok": false, "error": format!("unknown_command: {}", action) }).to_string(),
    }
}

#[cfg(test)]
mod ipc_tests {
    use super::*;
    use std::cell::Cell;
    use std::os::unix::net::UnixListener;

    #[test]
    fn duplicate_bindings_do_not_cancel_but_a_second_tap_reverses() {
        let mut gate = ToggleGate::default();
        let at = std::time::Instant::now();
        assert!(gate.dispatch(at, || true));
        assert!(gate.dispatch(at + Duration::from_millis(3), || panic!("duplicate toggled")));
        assert!(!gate.dispatch(at + Duration::from_millis(40), || false));
        assert!(!gate.dispatch(at + Duration::from_millis(41), || panic!("duplicate toggled")));
        gate.last = None; // An intervening command resets the gate.
        assert!(gate.dispatch(at + Duration::from_millis(42), || true));
    }

    #[test]
    fn ipc_channel_wakes_a_sleeping_main_context() {
        let context = glib::MainContext::new();
        context.with_thread_default(|| {
            let (tx, mut rx) = futures_channel::mpsc::unbounded::<u32>();
            let seen = Rc::new(Cell::new(0));
            let result = Rc::clone(&seen);
            context.spawn_local(async move {
                result.set(rx.next().await.unwrap());
            });
            // Arm the receiver before sending from another thread.
            context.iteration(false);
            assert!(!context.pending(), "idle receiver must not spin");
            thread::spawn(move || tx.unbounded_send(42).unwrap()).join().unwrap();
            while context.pending() {
                context.iteration(false);
            }
            assert_eq!(seen.get(), 42);
        }).unwrap();
    }

    /// A remote command carries a folder path of up to 4 KiB in its JSON
    /// envelope; one 1 KiB read used to cut it off and refuse it as invalid.
    #[test]
    fn a_long_desktop_command_is_read_whole() {
        let (mut client, mut daemon) = std::os::unix::net::UnixStream::pair().unwrap();
        let folder = format!("/home/user/{}", "deep/".repeat(700));
        let command = format!(
            "desktop-command {}",
            json!({"requestId": "r1", "machineId": "m", "expectedEpoch": "e",
                   "command": {"type": "setWorkspace", "workspace": folder,
                               "expectedRevision": 3}})
        );
        assert!(command.len() > 3000);
        // The client writes in pieces, as a busy socket may deliver it.
        let sent = format!("{command}\n");
        let writer = thread::spawn(move || {
            for piece in sent.as_bytes().chunks(700) {
                client.write_all(piece).unwrap();
                thread::sleep(Duration::from_millis(5));
            }
            client
        });
        daemon.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        assert_eq!(read_ipc_command(&mut daemon).as_deref(), Some(command.as_str()));
        let _client = writer.join().unwrap();

        // Short commands, a client that closes without a newline and one that
        // sends nothing at all keep their old meaning.
        let (mut client, mut daemon) = std::os::unix::net::UnixStream::pair().unwrap();
        client.write_all(b"status\n").unwrap();
        assert_eq!(read_ipc_command(&mut daemon).as_deref(), Some("status"));
        let (mut client, mut daemon) = std::os::unix::net::UnixStream::pair().unwrap();
        client.write_all(b"toggle").unwrap();
        drop(client);
        assert_eq!(read_ipc_command(&mut daemon).as_deref(), Some("toggle"));
        let (client, mut daemon) = std::os::unix::net::UnixStream::pair().unwrap();
        daemon.set_read_timeout(Some(Duration::from_millis(50))).unwrap();
        assert_eq!(read_ipc_command(&mut daemon), None);
        drop(client);
        // Bounded: an endless client cannot grow the daemon's buffer.
        let mut endless = std::io::repeat(b'x');
        assert_eq!(read_ipc_command(&mut endless).map(|c| c.len()), Some(MAX_IPC_COMMAND));
    }

    /// Private dir so this test can never touch the user's real daemon.
    fn private_runtime_dir(tag: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = env::temp_dir().join(format!("sd-ipc-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp runtime dir");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
            .expect("chmod temp runtime dir");
        dir
    }

    /// The three outcomes decide whether the caller starts a daemon, and only
    /// `NoDaemon` may. Getting this wrong is what left a second daemon holding
    /// the socket while the first one's overlay stayed on screen.
    #[test]
    fn ipc_denied_or_transient_connections_preserve_the_daemon_socket() {
        let dir = private_runtime_dir("denied");
        let socket = socket_path_in(&dir);
        for errno in [libc::EPERM, libc::EACCES, libc::ETIMEDOUT, libc::EAGAIN, libc::EIO] {
            fs::write(&socket, b"live daemon socket sentinel").unwrap();
            let reply = ipc_request_with(&socket, "status", true, |_| {
                Err(std::io::Error::from_raw_os_error(errno))
            });
            assert!(matches!(reply, Ipc::Stalled), "errno {errno} must not start a duplicate");
            assert_eq!(fs::read(&socket).unwrap(), b"live daemon socket sentinel");
        }
        let reply = ipc_request_with(&socket, "status", false, |_| {
            Err(std::io::Error::from_raw_os_error(libc::ECONNREFUSED))
        });
        assert!(matches!(reply, Ipc::NoDaemon));
        assert!(socket.exists(), "diagnostics must preserve even a stale socket");
        let reply = ipc_request_with(&socket, "status", true, |_| {
            Err(std::io::Error::from_raw_os_error(libc::ECONNREFUSED))
        });
        assert!(matches!(reply, Ipc::NoDaemon));
        assert!(!socket.exists(), "a confirmed stale socket may be removed");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn test_ipc_outcomes_never_report_a_live_daemon_as_absent() {
        let dir = private_runtime_dir("outcomes");
        let sock_path = socket_path_in(&dir);

        // 1. Nothing at the path at all.
        assert!(matches!(ipc_request_at(&sock_path, "status"), Ipc::NoDaemon));

        // 2. A real socket left after its listener exits. A regular file has
        // different connect errors on Darwin and is not a stale daemon socket.
        drop(UnixListener::bind(&sock_path).expect("bind stale daemon socket"));
        assert!(matches!(ipc_request_at(&sock_path, "status"), Ipc::NoDaemon));
        assert!(!sock_path.exists(), "a stale socket file must be removed");

        // 3. Live daemon: answers -> Reply; alive but silent -> Stalled.
        let listener = UnixListener::bind(&sock_path).expect("bind fake daemon");
        let server = thread::spawn(move || {
            let mut first = true;
            for stream in listener.incoming().take(2) {
                let Ok(mut s) = stream else { continue };
                let mut buf = [0u8; 64];
                let n = s.read(&mut buf).unwrap_or(0);
                let cmd = String::from_utf8_lossy(&buf[..n]).trim().to_string();
                if first && cmd == "status" {
                    first = false;
                    let _ = s.write_all(br#"{"ok":true}"#);
                }
                // Every later connection is read, then closed silently.
            }
        });

        assert!(
            matches!(ipc_request_at(&sock_path, "status"), Ipc::Reply(r) if r == r#"{"ok":true}"#),
            "a live daemon's answer must come back as Reply"
        );
        assert!(
            matches!(ipc_request_at(&sock_path, "status"), Ipc::Stalled),
            "a live daemon that stays silent must not look like NoDaemon"
        );
        server.join().expect("fake daemon thread");

        let _ = fs::remove_dir_all(&dir);
    }
}
