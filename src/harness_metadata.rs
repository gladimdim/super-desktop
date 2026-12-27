//! Native lifecycle observations scoped to one launch, never guessed from output.
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

// Recording (`harness-event`) lives in a GTK-free module shared with the small
// client binary; re-export it so existing callers keep their paths.
pub use crate::harness_record::{status, Metadata};
use crate::harness_record::{atomic_bytes, atomic_write, now_ms, read, root, start_time};

const OPTION: &str = "@super_desktop_metadata";

/// `value` as one POSIX shell word, always single-quoted.
pub(crate) fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// A surviving old launch must not describe a respawned/replaced tmux pane.
pub fn owns_pane(metadata: &Metadata, pane_pid: u32) -> bool {
    let mut pid = metadata.pid;
    for _ in 0..32 {
        if pid == 0 { return false; }
        if pid == pane_pid { return true; }
        let Some(parent) = crate::platform::process::parent_pid(pid) else { return false; };
        if parent == pid { return false; }
        pid = parent;
    }
    false
}

pub struct Launch {
    pub command: String,
    path: Option<PathBuf>,
}
impl Launch {
    pub fn register(&self, session: &str) {
        if !crate::tmux::is_owned_session(session) {
            return;
        }
        if let Some(path) = &self.path {
            let target = format!("={session}:");
            let _ = Command::new(crate::tmux::tmux_bin())
                .args(["set-option", "-t", &target, OPTION, &path.to_string_lossy()])
                .output();
        }
    }
}

/// Only decorate an attributable direct CLI invocation. Shell scripts and custom
/// wrappers keep working unchanged; they must opt in to a native adapter.
pub fn prepare(session: &str, agent: &str, command: &str) -> Launch {
    #[cfg(not(test))]
    match canonical_agent(agent) {
        "antigravity"
            if matches!(
                crate::antigravity::hook_status(),
                crate::antigravity::HookStatus::Missing(_)
            ) =>
        {
            let _ = crate::antigravity::connect_hooks();
        }
        "hermes"
            if matches!(
                crate::hermes::plugin_status(),
                crate::hermes::PluginStatus::Missing(_)
            ) =>
        {
            let _ = crate::hermes::connect_plugin();
        }
        _ => {}
    }
    let command = crate::antigravity::launch_command(agent, command);
    let command = crate::codex_launch::launch_command(agent, &command);
    let command = crate::grok_session::launch_command(agent, &command);
    let command = crate::opencode_launch::launch_command(agent, &command);
    prepare_with_root(session, agent, &command, root())
}

fn canonical_agent(agent: &str) -> &str {
    if agent == "agy" {
        "antigravity"
    } else {
        agent
    }
}

fn prepare_with_root(session: &str, agent: &str, command: &str, root: Option<PathBuf>) -> Launch {
    let unchanged = || Launch {
        command: command.into(),
        path: None,
    };
    let launcher = canonical_agent(agent);
    if !has_native_metadata(launcher) {
        return unchanged();
    }
    let Some(mut args) = shlex::split(command) else {
        return unchanged();
    };
    let Some(exe_name) = args
        .first()
        .and_then(|s| Path::new(s).file_name())
        .and_then(|s| s.to_str())
    else {
        return unchanged();
    };
    let exe_name = exe_name.to_owned();
    let canonical_exe = canonical_agent(&exe_name);
    let agent = if launcher.starts_with("custom-") && native_agent(canonical_exe) {
        canonical_exe
    } else {
        launcher
    };
    let exe_matches = canonical_exe == agent;
    if !native_agent(agent) || !exe_matches || !plain_interactive(agent, command, &args) {
        return unchanged();
    }
    let Some(root) = root else {
        return unchanged();
    };
    if install(&root).is_err() {
        return unchanged();
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = root.join(format!("{session}-{stamp}.json"));
    let initial = Metadata {
        version: 1,
        agent: agent.into(),
        launcher: launcher.into(),
        status: "unknown".into(),
        ..Default::default()
    };
    if atomic_write(&path, &initial).is_err() {
        return unchanged();
    }
    let Some(exe) = std::env::current_exe().ok().map(event_exe) else {
        return unchanged();
    };
    let mut envs = vec![
        format!("SD_HARNESS_FILE={}", path.display()),
        format!("SD_HARNESS_EXE={}", exe.display()),
        format!("SD_HARNESS_AGENT={agent}"),
    ];
    match agent {
        "claude" => {
            let reporter = format!("{} harness-event claude", shell_quote(&exe.to_string_lossy()));
            args.extend(["--settings".into(), claude_settings(&reporter)]);
        }
        "pi" => args.extend([
            "--extension".into(),
            root.join("pi.mjs").to_string_lossy().into_owned(),
        ]),
        "opencode" => {
            let raw = std::env::var("OPENCODE_CONFIG_CONTENT").ok();
            let Some(config) = opencode_config(raw.as_deref(), &root.join("opencode.mjs")) else {
                return unchanged();
            };
            envs.push(format!("OPENCODE_CONFIG_CONTENT={config}"));
        }
        "openclaw" => {
            // A dedicated gateway session avoids mixing multiple TUI cards.
            if args
                .iter()
                .any(|a| a == "--session" || a.starts_with("--session="))
            {
                return unchanged();
            }
            args.extend(["--session".into(), session.into()]);
            let _ = atomic_write(
                &root.join(format!("{session}.link.json")),
                &json!({"path":path,"exe":exe}),
            );
        }
        "antigravity" | "hermes" | "codex" => {}
        _ => unreachable!(),
    }
    // Record the actual exec'd harness PID, not the short-lived hook child.
    let script = "export SD_HARNESS_PID=$$; printf '{}' | \"$SD_HARNESS_EXE\" harness-event init; exec \"$@\"";
    let command = std::iter::once("env".to_string())
        .chain(envs.iter().map(|s| shell_quote(s)))
        .chain([
            "sh".into(),
            "-c".into(),
            shell_quote(script),
            "super-desktop-harness".into(),
        ])
        .chain(args.iter().map(|s| shell_quote(s)))
        .collect::<Vec<_>>()
        .join(" ");
    Launch {
        command,
        path: Some(path),
    }
}

/// Whether `command` (split into `args`) starts the harness on its own,
/// interactively: no shell syntax, no settings of the user's own, and no
/// one-shot or server mode the adapters do not follow.
fn plain_interactive(agent: &str, command: &str, args: &[String]) -> bool {
    !command.contains(['$', '`', '\n'])
        && !args.iter().any(|s| {
            let is_settings = s == "--settings" || s.starts_with("--settings=");
            if is_settings && agent == "antigravity" {
                return false;
            }
            is_settings
                || matches!(
                    s.as_str(),
                    "&&" | "||"
                        | ";"
                        | "|"
                        | "&"
                        | ">"
                        | ">>"
                        | "<"
                        | "--"
                        | "--pure"
                        | "--bare"
                        | "-p"
                        | "--print"
                        | "run"
                        | "serve"
                        | "attach"
                )
        })
}

/// The Claude Code events whose hooks report the session's lifecycle.
const CLAUDE_HOOK_EVENTS: [&str; 13] = [
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PermissionRequest",
    "PostToolUse",
    "PostToolUseFailure",
    "Notification",
    "Stop",
    "StopFailure",
    "SessionEnd",
    "PreCompact",
    "PostCompact",
    "PostModelSwitch",
];

/// The `--settings` a Claude Code launch gets: every lifecycle hook runs
/// `reporter`. Main-screen rendering keeps Claude's output in tmux
/// scrollback, which the phone snapshot reads (like Codex's
/// --no-alt-screen); the setting outranks a user's "tui": "fullscreen" for
/// this session only.
fn claude_settings(reporter: &str) -> String {
    let mut hooks = serde_json::Map::new();
    for event in CLAUDE_HOOK_EVENTS {
        hooks.insert(
            event.into(),
            json!([{ "hooks": [{"type":"command", "command":reporter, "timeout":3}]}]),
        );
    }
    json!({"tui":"default","hooks":hooks}).to_string()
}

/// OpenCode's inline config for a launch: the config the launching shell
/// already holds (`raw`, its `OPENCODE_CONFIG_CONTENT`) with the reporting
/// `plugin` added to its plugin list. `None` when that config is not a JSON
/// object with a plugin list; the launch is then left unchanged.
fn opencode_config(raw: Option<&str>, plugin: &Path) -> Option<String> {
    let mut config: Value = match raw {
        Some(raw) => serde_json::from_str(raw).ok()?,
        None => json!({}),
    };
    let plugins = config.as_object_mut()?.entry("plugin").or_insert_with(|| json!([]));
    let plugins = plugins.as_array_mut()?;
    let url = reqwest::Url::from_file_path(plugin).unwrap();
    plugins.push(json!(url.as_str()));
    Some(config.to_string())
}

/// Hooks run `<exe> harness-event` once per agent tool call. Prefer the small
/// GTK-free client installed beside this binary, which records natively.
pub(crate) fn event_exe(exe: PathBuf) -> PathBuf {
    let client = exe.with_file_name("super-desktop-client");
    if client.is_file() {
        client
    } else {
        exe
    }
}

fn install(root: &Path) -> std::io::Result<()> {
    fs::create_dir_all(root)?;
    fs::set_permissions(root, fs::Permissions::from_mode(0o700))?;
    // `openclaw/` is the gateway plugin `install_openclaw` registers.
    fs::create_dir_all(root.join("openclaw"))?;
    for (name, content) in [
        ("report.mjs", include_str!("../assets/harness/report.mjs")),
        ("pi.mjs", include_str!("../assets/harness/pi.mjs")),
        (
            "opencode.mjs",
            include_str!("../assets/harness/opencode.mjs"),
        ),
        (
            "openclaw.mjs",
            include_str!("../assets/harness/openclaw.mjs"),
        ),
        (
            "openclaw.plugin.json",
            include_str!("../assets/harness/openclaw.plugin.json"),
        ),
        (
            "openclaw/index.mjs",
            include_str!("../assets/harness/openclaw.mjs"),
        ),
        (
            "openclaw/report.mjs",
            include_str!("../assets/harness/report.mjs"),
        ),
        (
            "openclaw/openclaw.plugin.json",
            include_str!("../assets/harness/openclaw.plugin.json"),
        ),
        (
            "openclaw/package.json",
            r#"{"name":"super-desktop-metadata","version":"1.0.0","type":"module","openclaw":{"extensions":["./index.mjs"]}}"#,
        ),
    ] {
        if fs::read_to_string(root.join(name)).ok().as_deref() != Some(content) {
            atomic_bytes(&root.join(name), content.as_bytes())?;
        }
    }
    Ok(())
}

/// The id `install_openclaw` registers the bundled gateway plugin under.
pub const OPENCLAW_PLUGIN_ID: &str = "super-desktop-metadata";
/// OpenClaw CLI steps may start a Node runtime and rewrite its config; a hung
/// one must not keep the Settings row busy forever.
const OPENCLAW_STEP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

/// Explicit setup for the independently running OpenClaw gateway
/// (`super-desktop integrate-openclaw`): OpenClaw's own output stays visible.
pub fn install_openclaw() -> Result<(), String> {
    register_openclaw_plugin(false)?;
    println!("Gateway plugin registered. Restart your OpenClaw gateway, then launch a new OpenClaw card.");
    Ok(())
}

/// Settings → Harness launchers → OpenClaw → Connect: the same registration,
/// with OpenClaw's output captured for the error line. Blocking; run it off
/// the GTK main thread.
pub fn connect_openclaw() -> Result<(), String> {
    register_openclaw_plugin(true)
}

/// Install, enable and grant conversation-hook access to the bundled plugin.
fn register_openclaw_plugin(quiet: bool) -> Result<(), String> {
    let root = root().ok_or("HOME unavailable")?;
    install(&root).map_err(|e| e.to_string())?;
    let cli = crate::tmux::harness_binary("openclaw")
        .ok_or("Install OpenClaw first: the openclaw command was not found")?;
    let plugin = root.join("openclaw");
    let plugin = plugin.to_string_lossy();
    run_openclaw(&cli, &["plugins", "install", "--link", "--force", "--accept-capabilities",
        plugin.as_ref()], quiet)
        .map_err(|detail| format!("OpenClaw plugin registration failed{detail}"))?;
    // Recent gateways require explicit conversation-hook access for local
    // plugins. Only grant this bundled observer its required hook access.
    let access = format!("plugins.entries.{OPENCLAW_PLUGIN_ID}.hooks.allowConversationAccess");
    for args in [
        vec!["plugins", "enable", OPENCLAW_PLUGIN_ID],
        vec!["config", "set", access.as_str(), "true", "--strict-json"],
    ] {
        run_openclaw(&cli, &args, quiet).map_err(|detail| format!(
            "OpenClaw plugin installed but activation failed{detail}; inspect its plugin configuration"
        ))?;
    }
    Ok(())
}

/// Settings → Restart gateway: `openclaw gateway restart`, the CLI's own
/// service restart (systemd user unit on Linux). Blocking.
pub fn restart_openclaw_gateway() -> Result<(), String> {
    let cli = crate::tmux::harness_binary("openclaw")
        .ok_or("Install OpenClaw first: the openclaw command was not found")?;
    run_openclaw(&cli, &["gateway", "restart"], true).map_err(|detail| format!(
        "Gateway restart failed{detail}. Restart it yourself, e.g. systemctl --user restart openclaw-gateway"
    ))
}

/// Run one `openclaw` step with no stdin. `Err` holds ": <last output line>"
/// (or nothing) for the caller's message.
fn run_openclaw(cli: &str, args: &[&str], quiet: bool) -> Result<(), String> {
    use std::process::Stdio;
    let mut command = Command::new(cli);
    command.args(args).stdin(Stdio::null());
    if quiet {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
    }
    let mut child = command.spawn().map_err(|e| format!(": {e}"))?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut s) = stdout {
            let _ = s.take(256 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut s) = stderr {
            let _ = s.take(256 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let deadline = std::time::Instant::now() + OPENCLAW_STEP_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_reader.join();
                let _ = err_reader.join();
                return Err(": timed out".into());
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(": {e}"));
            }
        }
    };
    let out_bytes = out_reader.join().unwrap_or_default();
    let err_bytes = err_reader.join().unwrap_or_default();
    if status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(if err_bytes.is_empty() { &out_bytes } else { &err_bytes })
        .into_owned();
    let last = crate::terminal_text::strip_terminal_escapes(&text)
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(|line| format!(": {}", line.chars().take(160).collect::<String>()))
        .unwrap_or_default();
    Err(last)
}

/// Whether OpenClaw's config loads the SUPER DESKTOP gateway plugin, which is
/// what reports an OpenClaw card's status, prompt and native title.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenClawPlugin {
    /// Loaded from our plugin folder, enabled, allowed to read conversation
    /// hooks, and not excluded by `plugins.enabled` / `allow` / `deny`.
    Connected,
    /// Not (fully) registered; why, for the Settings tooltip.
    Missing(&'static str),
    /// A config file exists but is not JSON (or the JSON5 subset read here).
    Unreadable,
}

/// OpenClaw's config file and the home its `~` paths expand to, resolved the
/// way OpenClaw does: `OPENCLAW_CONFIG_PATH`, else
/// `$OPENCLAW_STATE_DIR/openclaw.json`, else `~/.openclaw/openclaw.json`,
/// with `OPENCLAW_HOME` replacing `$HOME`. Named profiles (`--profile`) are
/// per invocation and cannot be seen from here.
fn openclaw_config_location(env: &dyn Fn(&str) -> Option<String>) -> Option<(PathBuf, PathBuf)> {
    let set = |key: &str| {
        env(key).map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty() && value != "undefined" && value != "null")
    };
    let home = PathBuf::from(set("OPENCLAW_HOME").or_else(|| set("HOME"))?);
    let config = if let Some(path) = set("OPENCLAW_CONFIG_PATH") {
        expand_home(&path, &home)
    } else if let Some(dir) = set("OPENCLAW_STATE_DIR") {
        expand_home(&dir, &home).join("openclaw.json")
    } else {
        home.join(".openclaw/openclaw.json")
    };
    Some((config, home))
}

fn expand_home(value: &str, home: &Path) -> PathBuf {
    match value.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => PathBuf::from(value),
    }
}

/// `openclaw_plugin_in` for this user's OpenClaw config, cached by the
/// file's path, modification time and size: a card refresh costs one `stat`,
/// never an `openclaw` subprocess.
pub fn openclaw_plugin() -> OpenClawPlugin {
    type Stamp = (PathBuf, Option<(std::time::SystemTime, u64)>);
    static CACHE: std::sync::Mutex<Option<(Stamp, OpenClawPlugin)>> = std::sync::Mutex::new(None);
    let (Some((config, home)), Some(root)) =
        (openclaw_config_location(&|key| std::env::var(key).ok()), root())
    else {
        return OpenClawPlugin::Missing("HOME is not set");
    };
    let stamp = fs::metadata(&config).ok()
        .map(|m| (m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len()));
    let key = (config.clone(), stamp);
    if let Some((cached, value)) = CACHE.lock().unwrap().as_ref() {
        if *cached == key {
            return *value;
        }
    }
    let value = match stamp {
        // No config: OpenClaw runs on defaults, which load no local plugin.
        None => OpenClawPlugin::Missing("OpenClaw has no config file yet"),
        Some(_) => {
            let mut text = String::new();
            match fs::File::open(&config).and_then(|file| file.take(1 << 20).read_to_string(&mut text)) {
                Ok(_) => openclaw_plugin_in(&text, &root.join("openclaw"), &home),
                Err(_) => OpenClawPlugin::Unreadable,
            }
        }
    };
    *CACHE.lock().unwrap() = Some((key, value));
    value
}

/// What an OpenClaw config (`text`) says about our plugin at `plugin_dir`.
pub fn openclaw_plugin_in(text: &str, plugin_dir: &Path, home: &Path) -> OpenClawPlugin {
    use OpenClawPlugin::{Connected, Missing, Unreadable};
    let Some(config) = parse_json5ish(text) else { return Unreadable };
    if !config.is_object() {
        return Unreadable;
    }
    let plugins = &config["plugins"];
    let lists = |key: &str| plugins[key].as_array().is_some_and(|ids| ids.iter().any(|id| id == OPENCLAW_PLUGIN_ID));
    if plugins["enabled"] == false {
        return Missing("OpenClaw plugins are turned off (plugins.enabled)");
    }
    if lists("deny") {
        return Missing("plugins.deny blocks the plugin");
    }
    if plugins["allow"].as_array().is_some_and(|ids| !ids.is_empty()) && !lists("allow") {
        return Missing("plugins.allow does not list the plugin");
    }
    let loaded = plugins["load"]["paths"].as_array().is_some_and(|paths| {
        paths.iter().filter_map(Value::as_str).any(|path| same_dir(path, plugin_dir, home))
    });
    let entry = &plugins["entries"][OPENCLAW_PLUGIN_ID];
    if !loaded || !entry.is_object() {
        return Missing("the plugin is not registered");
    }
    if entry["enabled"] != true {
        return Missing("the plugin is registered but disabled");
    }
    if entry["hooks"]["allowConversationAccess"] != true {
        return Missing("the plugin may not read prompts (hooks.allowConversationAccess)");
    }
    Connected
}

fn same_dir(entry: &str, dir: &Path, home: &Path) -> bool {
    let entry = expand_home(entry.trim(), home);
    // Components drop a trailing slash and `.` segments.
    let lexical = |path: &Path| path.components().collect::<PathBuf>();
    lexical(&entry) == lexical(dir)
        || fs::canonicalize(&entry).is_ok_and(|real| fs::canonicalize(dir).is_ok_and(|own| own == real))
}

/// OpenClaw reads JSON5. Its own writes are plain JSON; a hand-edited file may
/// add comments and trailing commas, which are removed here. Other JSON5
/// syntax (unquoted keys, single quotes) reads as unparseable.
fn parse_json5ish(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
        .or_else(|| serde_json::from_str(&strip_trailing_commas(&strip_json_comments(text))).ok())
}

fn strip_json_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut quote = None;
    while let Some(c) = chars.next() {
        if let Some(open) = quote {
            out.push(c);
            if c == '\\' {
                out.extend(chars.next());
            } else if c == open {
                quote = None;
            }
            continue;
        }
        match (c, chars.peek()) {
            ('/', Some('/')) => {
                while chars.next_if(|next| *next != '\n').is_some() {}
            }
            ('/', Some('*')) => {
                chars.next();
                let mut previous = ' ';
                for next in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
                out.push(' ');
            }
            ('"' | '\'', _) => {
                quote = Some(c);
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

fn strip_trailing_commas(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut quote = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if let Some(open) = quote {
            out.push(c);
            if c == '\\' {
                if let Some(next) = chars.get(i) {
                    out.push(*next);
                    i += 1;
                }
            } else if c == open {
                quote = None;
            }
            continue;
        }
        if c == '"' || c == '\'' {
            quote = Some(c);
        }
        if c == ',' && chars[i..].iter().find(|next| !next.is_whitespace()).is_some_and(|next| matches!(next, '}' | ']')) {
            continue;
        }
        out.push(c);
    }
    out
}

pub fn native_agent(agent: &str) -> bool {
    matches!(
        agent,
        "claude" | "opencode" | "pi" | "openclaw" | "antigravity" | "agy" | "hermes" | "codex"
    )
}

/// Launchers whose cards may carry launch metadata: the native adapters, and
/// custom launchers, which may run one of them.
pub fn has_native_metadata(agent: &str) -> bool {
    native_agent(agent) || agent.starts_with("custom-")
}

pub fn inspect(session: &str, agent: &str) -> Option<Metadata> {
    if !has_native_metadata(agent) {
        return None;
    }
    type Cache =
        std::collections::HashMap<(String, String), (std::time::Instant, Option<Metadata>)>;
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Cache>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let key = (session.to_owned(), agent.to_owned());
    if let Some((at, value)) = cache.lock().unwrap().get(&key) {
        if at.elapsed() < std::time::Duration::from_millis(250) {
            return value.clone();
        }
    }
    let value = inspect_uncached(session, agent);
    let mut cache = cache.lock().unwrap();
    if cache.len() >= 256 {
        cache.clear();
    }
    cache.insert(key, (std::time::Instant::now(), value.clone()));
    value
}

fn inspect_uncached(session: &str, agent: &str) -> Option<Metadata> {
    inspect_option(agent, &metadata_option(session)?)
}

/// The session's `@super_desktop_metadata` value. tmux 3.7c returns nothing
/// for `show-options -t =name`; the `=name:` target finds the value
/// `Launch::register` set. Without it, every per-session reader (completion
/// alerts, legacy card refresh, bridge fallbacks) sees no metadata.
fn metadata_option(session: &str) -> Option<String> {
    let out = Command::new(crate::tmux::tmux_bin())
        .args(["show-options", "-qv", "-t", &format!("={session}:"), OPTION])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

/// `inspect` for a value of the session's `@super_desktop_metadata` option
/// that the caller already read (e.g. in one batched `list-panes -a`).
pub fn inspect_option(agent: &str, option: &str) -> Option<Metadata> {
    if !has_native_metadata(agent) {
        return None;
    }
    let path = Path::new(option.trim());
    if path.as_os_str().is_empty() {
        return None;
    }
    if path.parent()? != root()? {
        return None;
    }
    let agent = canonical_agent(agent);
    let mut value = read(path)?;
    if value.version != 1
        || !native_agent(&value.agent)
        || (value.agent != agent && value.launcher != agent)
        || start_time(value.pid).as_deref() != Some(&value.process_start)
    {
        return None;
    }
    refresh_liveness(&mut value, now_ms());
    // Metadata written before the prompt filter may hold an injected turn.
    if !crate::harness_record::is_user_prompt(&value.prompt) {
        value.prompt.clear();
    }
    // Metadata written before placeholder filtering may hold one.
    if crate::harness_record::is_placeholder_title(&value.agent, &value.title) {
        value.title.clear();
    }
    Some(value)
}


fn refresh_liveness(value: &mut Metadata, now: u64) {
    if value.agent == "openclaw"
        && (value.observed_at_ms == 0
            || now < value.observed_at_ms
            || now - value.observed_at_ms > 15_000)
    {
        value.status = "unknown".into();
    }
}

pub fn title(session: &str, agent: &str) -> Option<String> {
    let title = inspect(session, agent)
        .map(|value| value.title)
        .filter(|title| !title.is_empty());
    if title.is_some() {
        return title;
    }
    if agent == "opencode" {
        return crate::tmux::get_opencode_title_by_id(&crate::tmux::resolve_own_opencode_id(
            session, None,
        )?);
    }
    None
}



#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness_record::{apply, apply_claude};
    fn claude_transcript_records(bytes: &[u8], session: &str) -> (Option<String>, Option<String>) {
        let scan = crate::harness_record::claude_transcript_scan(bytes, session);
        (scan.title, scan.prompt)
    }

    #[test]
    fn claude_completion_is_prompt_scoped_durable_and_fail_closed() {
        let mut data = Metadata { agent: "claude".into(), pid: 42, process_start: "launch".into(), ..Default::default() };
        let start = json!({"hook_event_name":"SessionStart","session_id":"own"});
        let prompt = json!({"hook_event_name":"UserPromptSubmit","session_id":"own","prompt":"Same text"});
        let stop = json!({"hook_event_name":"Stop","session_id":"own","stop_hook_active":false,"last_assistant_message":"Done"});
        apply_claude(&mut data, &start);
        assert!(data.completion_supported);
        apply_claude(&mut data, &stop);
        assert!(data.completion_id.is_none(), "Resumed history must not alert");
        apply_claude(&mut data, &prompt);
        apply_claude(&mut data, &stop);
        let first = data.completion_id.clone().unwrap();
        let mut data: Metadata = serde_json::from_slice(&serde_json::to_vec(&data).unwrap()).unwrap();
        apply_claude(&mut data, &stop);
        assert_eq!(data.completion_id.as_ref(), Some(&first));
        apply_claude(&mut data, &prompt);
        assert!(data.completion_id.is_none());
        for extra in [json!({"agent_id":"child"}), json!({"session_id":"other"})] {
            let mut event = stop.clone();
            event.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            apply_claude(&mut data, &event);
            assert!(data.completion_id.is_none());
            assert_eq!(data.status, "working");
        }
        apply_claude(&mut data, &stop);
        assert_ne!(data.completion_id.as_ref(), Some(&first));
        for extra in [json!({"stop_hook_active":true}), json!({"stop_hook_active":null}), json!({"last_assistant_message":" "}), json!({"last_assistant_message":null})] {
            apply_claude(&mut data, &prompt);
            let mut event = stop.clone();
            event.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            apply_claude(&mut data, &event);
            assert!(data.completion_id.is_none());
        }
        for event in ["StopFailure", "PermissionRequest", "SessionEnd"] {
            apply_claude(&mut data, &prompt);
            apply_claude(&mut data, &json!({"hook_event_name":event,"session_id":"own"}));
            apply_claude(&mut data, &stop);
            assert!(data.completion_id.is_none());
        }
        apply_claude(&mut data, &prompt);
        apply_claude(&mut data, &json!({"hook_event_name":"SessionStart","session_id":"new"}));
        apply_claude(&mut data, &stop);
        assert!(!data.claude_turn_active && data.completion_id.is_none());
        apply_claude(&mut data, &start);
        apply_claude(&mut data, &prompt);
        apply_claude(&mut data, &stop);
        assert!(data.completion_id.is_some());
        assert_ne!(data.completion_id.as_ref(), Some(&first), "Returning to a session must not reuse turn IDs");
    }

    #[test]
    fn claude_lifecycle_does_not_confuse_permissions_failures_or_subagents() {
        let mut metadata = Metadata::default();
        let mut event = |name: &str, session: &str, extra: Value| {
            let mut value = json!({"hook_event_name":name,"session_id":session});
            value
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            apply_claude(&mut metadata, &value);
            metadata.clone()
        };
        assert_eq!(event("SessionStart", "one", json!({})).status, "idle");
        let state = event("UserPromptSubmit", "one", json!({"prompt":"Fix\nthis bug"}));
        assert_eq!(state.status, "working");
        assert_eq!(state.prompt, "Fix this bug");
        assert_eq!(
            event("PermissionRequest", "one", json!({})).status,
            "waiting"
        );
        assert_eq!(event("Stop", "subagent", json!({})).status, "waiting");
        assert_eq!(event("PostToolUse", "one", json!({})).status, "working");
        assert_eq!(event("StopFailure", "one", json!({})).status, "error");
        assert_eq!(
            event("UserPromptSubmit", "one", json!({"prompt":"Retry"})).status,
            "working"
        );
        assert_eq!(event("Stop", "one", json!({})).status, "idle");
        let next = event("SessionStart", "two", json!({}));
        assert!(next.prompt.is_empty());
        assert_eq!(next.native_session, "two");
    }

    #[test]
    fn session_switch_clears_old_metadata_and_invalid_states_are_ignored() {
        let mut data = Metadata::default();
        apply(
            &mut data,
            &json!({"session":"one","title":"\u{1b}[31mOwn title\u{1b}[0m","prompt":"Task","model":"model-a","status":"working"}),
        );
        assert_eq!(data.title, "Own title");
        apply(
            &mut data,
            &json!({"status":"garbage","assistant":"Do not use as title"}),
        );
        assert_eq!(data.status, "working");
        assert_eq!(data.prompt, "Task");
        apply(&mut data, &json!({"session":"two","status":"idle"}));
        assert!(data.title.is_empty() && data.prompt.is_empty() && data.model.is_empty());
        assert_eq!(status("waiting"), Some(("WAITING", "◌ WAITING")));
        assert_eq!(status("unknown"), Some(("UNKNOWN", "? UNKNOWN")));
    }

    #[test]
    fn claude_child_hooks_compaction_and_model_switch_preserve_parent_state() {
        let mut data = Metadata::default();
        apply_claude(
            &mut data,
            &json!({"hook_event_name":"SessionStart","session_id":"own","model":"old"}),
        );
        apply_claude(
            &mut data,
            &json!({"hook_event_name":"PermissionRequest","session_id":"own"}),
        );
        for event in ["SessionStart", "Stop", "PreToolUse"] {
            apply_claude(
                &mut data,
                &json!({"hook_event_name":event,"session_id":"own","agent_id":"child"}),
            );
            assert_eq!(data.status, "waiting");
        }
        apply_claude(
            &mut data,
            &json!({"hook_event_name":"PostModelSwitch","session_id":"own","to_model":"new"}),
        );
        assert_eq!(data.model, "new");
        assert_eq!(data.status, "waiting");
        apply_claude(
            &mut data,
            &json!({"hook_event_name":"PostCompact","session_id":"own"}),
        );
        assert_eq!(data.status, "working");
        apply_claude(
            &mut data,
            &json!({"hook_event_name":"StopFailure","session_id":"own"}),
        );
        apply_claude(
            &mut data,
            &json!({"hook_event_name":"Stop","session_id":"own"}),
        );
        assert_eq!(data.status, "error");
        apply_claude(&mut data, &json!({"hook_event_name":"SessionStart"}));
        assert_eq!(data.native_session, "own");
    }

    // Card title regression guards (see AGENTS.md "Card titles"). Run with
    // `cargo test card_title_`.
    const TASK_NOTIFICATION: &str = "<task-notification>\n<task-id>b1bqtqonl</task-id>\n<tool-use-id>toolu_01</tool-use-id>\n<status>completed</status>\n</task-notification>";
    /// A message from another Claude Code session, as the UserPromptSubmit hook
    /// received it (seen in the wild replacing a card's title).
    const PEER_MESSAGE: &str = "<cross-session-message from=\"uds:/run/user/1000/cc-socks/26806.sock\" from-name=\"super-desktop-73\" from-mode=\"bypass\">\nAck. I verified f6141dc on origin/main.\n</cross-session-message>";

    const OPENCODE_PLACEHOLDER: &str = "New session - 2026-09-24T17:17:47.798Z";

    #[test]
    fn card_title_opencode_placeholder_is_no_title() {
        use crate::harness_record::is_placeholder_title;
        assert!(is_placeholder_title("opencode", OPENCODE_PLACEHOLDER));
        assert!(is_placeholder_title("opencode", "Child session - 2026-09-24T17:17:47.798Z"));
        assert!(is_placeholder_title("opencode", "Untitled session"));
        // Real or user-chosen titles, and other agents' titles, are kept.
        for kept in ["New session - fix the login bug", "New session - 2026-09-24", "Fix login", ""] {
            assert!(!is_placeholder_title("opencode", kept), "{kept:?}");
        }
        assert!(!is_placeholder_title("claude", OPENCODE_PLACEHOLDER));
        // The adapter reports the placeholder when a session is selected or
        // created; the stored title stays empty until OpenCode names it.
        let mut data = Metadata { agent: "opencode".into(), ..Default::default() };
        apply(&mut data, &json!({"session":"ses_1","title":OPENCODE_PLACEHOLDER,"completionSupported":true}));
        assert_eq!(data.title, "");
        apply(&mut data, &json!({"session":"ses_1","status":"working","prompt":"Fix the login bug"}));
        // Card and phone fall back to the submitted prompt.
        let shown = crate::card_status::card_title("opencode", Some(&data), None, "0")
            .or_else(|| crate::card_status::card_prompt("opencode", None, Some(&data), None));
        assert_eq!(shown.as_deref(), Some("Fix the login bug"));
        apply(&mut data, &json!({"session":"ses_1","title":"Login bug fix"}));
        assert_eq!(crate::card_status::card_title("opencode", Some(&data), None, "0").as_deref(), Some("Login bug fix"));
        // Metadata written by an older build still holds the placeholder.
        data.title = OPENCODE_PLACEHOLDER.into();
        assert_eq!(crate::card_status::card_title("opencode", Some(&data), None, "0"), None);
        // OpenCode's own database title (the adapter-less fallback).
        assert_eq!(crate::tmux::opencode_db_title(OPENCODE_PLACEHOLDER), None);
        assert_eq!(crate::tmux::opencode_db_title(" Login  bug fix\n").as_deref(), Some("Login bug fix"));
    }

    #[test]
    fn card_title_readers_drop_a_stored_opencode_placeholder() {
        let root = root().unwrap();
        fs::create_dir_all(&root).unwrap();
        let path = root.join(format!("sd_term_octitletest-{}.json", std::process::id()));
        let pid = std::process::id();
        let data = Metadata {
            version: 1,
            agent: "opencode".into(),
            pid,
            process_start: start_time(pid).unwrap(),
            title: OPENCODE_PLACEHOLDER.into(),
            prompt: "Fix the login bug".into(),
            ..Default::default()
        };
        atomic_write(&path, &data).unwrap();
        let read = inspect_option("opencode", &path.to_string_lossy()).expect("valid metadata");
        fs::remove_file(&path).unwrap();
        assert_eq!((read.title.as_str(), read.prompt.as_str()), ("", "Fix the login bug"));
    }

    #[test]
    fn inspect_reads_metadata_set_on_the_sessions_pane() {
        // tmux 3.7c returns nothing for `show-options -t =name` here, while
        // `=name:` finds the value Launch::register set.
        let session = format!("sd_term_inspecttest_{}", std::process::id());
        let tmux = crate::tmux::tmux_bin();
        let ok = Command::new(&tmux).args(["new-session", "-d", "-s", &session, "sleep 30"]).status();
        if !ok.is_ok_and(|s| s.success()) {
            return; // no tmux server available in this environment
        }
        // Same call as Launch::register.
        let _ = Command::new(&tmux).args(["set-option", "-t", &session, OPTION, "/nonexistent/value"]).status();
        let value = metadata_option(&session);
        let _ = Command::new(&tmux).args(["kill-session", "-t", &format!("={session}")]).status();
        assert_eq!(value.as_deref().map(str::trim), Some("/nonexistent/value"));
    }

    #[test]
    fn card_title_readers_never_see_an_injected_prompt() {
        // inspect_option is the single read path for desktop cards, the phone's
        // harness list and its terminal stream header.
        let root = root().unwrap();
        fs::create_dir_all(&root).unwrap();
        let path = root.join(format!("sd_term_titletest-{}.json", std::process::id()));
        let pid = std::process::id();
        for stored in [TASK_NOTIFICATION, PEER_MESSAGE] {
            let data = Metadata {
                version: 1,
                agent: "claude".into(),
                pid,
                process_start: start_time(pid).unwrap(),
                prompt: crate::harness_record::clean(stored),
                ..Default::default()
            };
            atomic_write(&path, &data).unwrap();
            let read = inspect_option("claude", &path.to_string_lossy()).expect("valid metadata");
            assert!(read.prompt.is_empty(), "reader exposed {:?}", read.prompt);
        }
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn claude_transcript_uses_only_complete_own_user_and_title_records() {
        let records = [
            json!({"type":"custom-title","sessionId":"own","customTitle":"Named task"}),
            json!({"type":"user","sessionId":"own","message":{"content":[{"type":"text","text":"My request"},{"type":"tool_result","content":"noise"}]}}),
            json!({"type":"assistant","message":{"content":"assistant noise"}}),
            json!({"type":"user","sessionId":"other","message":{"content":"other task"}}),
            json!({"type":"user","isSidechain":true,"message":{"content":"child task"}}),
            json!({"type":"user","isMeta":true,"message":{"content":"internal task"}}),
        ];
        let mut bytes = records.iter().map(|r| format!("{r}\n")).collect::<String>();
        bytes.push_str(r#"{"type":"custom-title","customTitle":"partial"}"#);
        let (title, prompt) = claude_transcript_records(bytes.as_bytes(), "own");
        assert_eq!(title.as_deref(), Some("Named task"));
        assert_eq!(prompt.as_deref(), Some("My request"));
    }

    #[test]
    fn process_identity_is_not_just_a_reused_pid() {
        assert!(start_time(std::process::id()).is_some());
        assert_eq!(start_time(u32::MAX), None);
        let own = Metadata { pid: std::process::id(), ..Default::default() };
        let parent = unsafe { libc::getppid() } as u32;
        assert!(owns_pane(&own, own.pid));
        assert!(owns_pane(&own, parent));
        assert!(!owns_pane(&own, u32::MAX));
        assert!(!owns_pane(&Metadata { pid: parent, ..Default::default() }, own.pid));
    }

    #[test]
    fn openclaw_gateway_liveness_expires_without_changing_other_native_adapters() {
        let mut data = Metadata {
            agent: "openclaw".into(),
            status: "working".into(),
            observed_at_ms: 1000,
            ..Default::default()
        };
        refresh_liveness(&mut data, 16000);
        assert_eq!(data.status, "working");
        refresh_liveness(&mut data, 16001);
        assert_eq!(data.status, "unknown");
        data.agent = "pi".into();
        data.status = "idle".into();
        refresh_liveness(&mut data, 60000);
        assert_eq!(data.status, "idle");
    }

    const PLUGIN_DIR: &str = "/home/me/.local/state/super-desktop/harness/openclaw";

    fn plugin_state(config: &str) -> OpenClawPlugin {
        openclaw_plugin_in(config, Path::new(PLUGIN_DIR), Path::new("/home/me"))
    }

    /// The shape `openclaw plugins install --link` + `plugins enable` +
    /// `config set …allowConversationAccess` leave (OpenClaw 2026.9.5).
    fn registered() -> Value {
        json!({
            "gateway": {"mode": "local"},
            "plugins": {
                "entries": {
                    "openrouter": {"enabled": true},
                    "super-desktop-metadata": {"enabled": true, "hooks": {"allowConversationAccess": true}}
                },
                "load": {"paths": [PLUGIN_DIR]}
            }
        })
    }

    #[test]
    fn openclaw_plugin_detection_reads_the_registered_plugin() {
        use OpenClawPlugin::{Connected, Missing, Unreadable};
        assert_eq!(plugin_state(&registered().to_string()), Connected);
        let with = |edit: &dyn Fn(&mut Value)| {
            let mut config = registered();
            edit(&mut config);
            plugin_state(&config.to_string())
        };
        // Same folder written as `~/…`, with a trailing slash or `.` segments.
        for path in ["~/.local/state/super-desktop/harness/openclaw", &format!("{PLUGIN_DIR}/"),
            "/home/me/.local/state/./super-desktop/harness/openclaw"]
        {
            assert_eq!(with(&|c| c["plugins"]["load"]["paths"] = json!(["/other/plugin", path])), Connected, "{path}");
        }
        let missing = |state: OpenClawPlugin| matches!(state, Missing(_));
        assert!(missing(with(&|c| c["plugins"]["entries"]["super-desktop-metadata"]["enabled"] = json!(false))));
        assert!(missing(with(&|c| { c["plugins"]["entries"]["super-desktop-metadata"].as_object_mut().unwrap().remove("enabled"); })));
        assert!(missing(with(&|c| { c["plugins"]["entries"].as_object_mut().unwrap().remove("super-desktop-metadata"); })));
        assert!(missing(with(&|c| c["plugins"]["load"]["paths"] = json!(["/somewhere/else/openclaw"]))));
        assert!(missing(with(&|c| { c["plugins"].as_object_mut().unwrap().remove("load"); })));
        assert!(missing(with(&|c| c["plugins"]["entries"]["super-desktop-metadata"]["hooks"]["allowConversationAccess"] = json!(false))));
        assert!(missing(with(&|c| c["plugins"]["enabled"] = json!(false))));
        assert!(missing(with(&|c| c["plugins"]["deny"] = json!(["super-desktop-metadata"]))));
        assert!(missing(with(&|c| c["plugins"]["allow"] = json!(["voice-call"]))));
        assert_eq!(with(&|c| c["plugins"]["allow"] = json!(["voice-call", "super-desktop-metadata"])), Connected);
        assert_eq!(with(&|c| c["plugins"]["allow"] = json!([])), Connected);
        // A config without any plugins section (fresh OpenClaw).
        assert!(missing(plugin_state(r#"{"gateway":{"mode":"local"}}"#)));
        assert!(missing(plugin_state("{}")));
        // Malformed or not an object.
        for broken in ["", "{", "{\"plugins\": }", "[1, 2]", "plugins: {entries: {}}", "\u{0}"] {
            assert_eq!(plugin_state(broken), Unreadable, "{broken:?}");
        }
    }

    #[test]
    fn openclaw_plugin_detection_accepts_json5_comments_and_trailing_commas() {
        let hand_edited = format!(r#"// ~/.openclaw/openclaw.json
{{
  /* local gateway */
  "gateway": {{ "mode": "local", "url": "ws://127.0.0.1:18789//x" }},
  "plugins": {{
    "entries": {{
      "super-desktop-metadata": {{ "enabled": true, "hooks": {{ "allowConversationAccess": true, }}, }},
    }},
    "load": {{ "paths": ["{PLUGIN_DIR}", ], }}, // registered by SUPER DESKTOP
  }},
}}
"#);
        assert_eq!(plugin_state(&hand_edited), OpenClawPlugin::Connected);
        // Comment markers and commas inside strings are data.
        assert_eq!(strip_json_comments(r#"{"a":"x // y /* z */"} // c"#).trim(), r#"{"a":"x // y /* z */"}"#);
        assert_eq!(strip_trailing_commas(r#"{"a":"b,}", "c":[1,],}"#), r#"{"a":"b,}", "c":[1]}"#);
    }

    #[test]
    fn openclaw_config_location_follows_openclaw_overrides() {
        let at = |vars: &[(&str, &str)]| {
            let vars: std::collections::HashMap<String, String> =
                vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            openclaw_config_location(&|key| vars.get(key).cloned())
        };
        let home = PathBuf::from("/home/me");
        assert_eq!(at(&[("HOME", "/home/me")]), Some((home.join(".openclaw/openclaw.json"), home.clone())));
        assert_eq!(
            at(&[("HOME", "/home/me"), ("OPENCLAW_STATE_DIR", "~/claw-state")]),
            Some((home.join("claw-state/openclaw.json"), home.clone()))
        );
        // An explicit config path wins over the state directory.
        assert_eq!(
            at(&[("HOME", "/home/me"), ("OPENCLAW_STATE_DIR", "/srv/claw"), ("OPENCLAW_CONFIG_PATH", "/etc/claw.json")]),
            Some((PathBuf::from("/etc/claw.json"), home.clone()))
        );
        // OPENCLAW_HOME replaces $HOME for OpenClaw's own defaults; blank,
        // "undefined" and "null" count as unset.
        let other = PathBuf::from("/data/claw-home");
        assert_eq!(
            at(&[("HOME", "/home/me"), ("OPENCLAW_HOME", "/data/claw-home"), ("OPENCLAW_CONFIG_PATH", " ")]),
            Some((other.join(".openclaw/openclaw.json"), other))
        );
        assert_eq!(
            at(&[("HOME", "/home/me"), ("OPENCLAW_HOME", "undefined"), ("OPENCLAW_STATE_DIR", "null")]),
            Some((home.join(".openclaw/openclaw.json"), home))
        );
        assert_eq!(at(&[]), None);
    }

    #[test]
    fn opencode_completion_requires_capability_and_is_agent_scoped() {
        let mut data = Metadata {
            agent: "opencode".into(),
            ..Default::default()
        };
        apply(
            &mut data,
            &json!({"session":"root", "status":"completed", "completionTurn":"prompt"}),
        );
        assert_eq!(data.status, "unknown");
        apply(&mut data, &json!({"completionSupported":true}));
        let completed = json!({"status":"completed", "completionTurn":"prompt"});
        apply(&mut data, &completed);
        let id = data.completion_id.clone().unwrap();
        apply(&mut data, &completed);
        assert_eq!(data.completion_id.as_ref(), Some(&id));
        data.agent = "pi".into();
        apply(&mut data, &completed);
        assert_ne!(data.completion_id.as_ref(), Some(&id));
        apply(
            &mut data,
            &json!({"session":"other", "status":"completed", "completionTurn":"prompt"}),
        );
        assert!(data.completion_id.is_none());
    }

    #[test]
    fn pi_completion_is_scoped_durable_and_cleared_by_activity_or_session_switch() {
        let mut data = Metadata {
            agent: "pi".into(),
            pid: 42,
            process_start: "123".into(),
            ..Default::default()
        };
        apply(
            &mut data,
            &json!({"session":"one","status":"idle","completionSupported":true}),
        );
        let completed = json!({"session":"one","status":"completed","completionTurn":"turn-one"});
        apply(&mut data, &completed);
        let id = data.completion_id.clone().unwrap();
        assert_eq!(id.len(), 64);
        let mut restored: Metadata =
            serde_json::from_slice(&serde_json::to_vec(&data).unwrap()).unwrap();
        apply(&mut restored, &completed);
        assert_eq!(restored.completion_id.as_deref(), Some(id.as_str()));
        apply(&mut data, &json!({"status":"waiting"}));
        assert!(data.completion_id.is_none());
        apply(
            &mut data,
            &json!({"session":"two","status":"completed","completionTurn":"turn-one"}),
        );
        assert_eq!(data.status, "unknown");
        assert!(!data.completion_supported);
        data.agent = "openclaw".into();
        data.completion_supported = true;
        apply(&mut data, &completed);
        assert!(data.completion_id.is_none());
        assert_eq!(data.status, "unknown");
    }

    #[test]
    fn custom_shell_commands_are_left_untouched() {
        for command in [
            "claude --settings custom.json",
            "claude && echo done",
            "claude --settings=custom.json",
            "wrapper claude",
            "claude '$HOME'",
            "pi --print 'hello'",
        ] {
            let agent = if command.starts_with("pi") {
                "pi"
            } else {
                "claude"
            };
            let launch = prepare("sd_term_test", agent, command);
            assert_eq!(launch.command, command);
            assert!(launch.path.is_none());
        }
    }

    #[test]
    fn direct_custom_launchers_receive_scoped_adapters_without_rewriting_wrappers() {
        let root = std::env::temp_dir().join(format!("sd-adapter-test-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        for agent in ["claude", "pi", "opencode", "openclaw"] {
            let command = format!(
                "'/opt/tools/{agent}' {}",
                if agent == "openclaw" { "tui" } else { "" }
            );
            let launch =
                prepare_with_root("sd_term_test", "custom-test", &command, Some(root.clone()));
            let metadata = read(
                launch
                    .path
                    .as_ref()
                    .expect("custom direct launch has adapter"),
            )
            .unwrap();
            assert_eq!(metadata.agent, agent);
            assert_eq!(metadata.launcher, "custom-test");
            assert!(launch.command.contains("SD_HARNESS_PID"));
            if agent == "claude" {
                assert!(launch.command.contains(r#""tui":"default""#), "{}", launch.command);
            }
        }
        for command in [
            "'/opt/tools/wrapper' claude",
            "claude --settings custom.json",
            "custom-test",
            "bash -c claude",
        ] {
            let launch =
                prepare_with_root("sd_term_test", "custom-test", command, Some(root.clone()));
            assert_eq!(launch.command, command);
            assert!(launch.path.is_none());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn adapter_files_are_rewritten_only_when_they_differ() {
        use std::os::unix::fs::MetadataExt;
        let root = std::env::temp_dir().join(format!("sd-adapter-install-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        install(&root).unwrap();
        let names = [
            "report.mjs",
            "pi.mjs",
            "opencode.mjs",
            "openclaw.mjs",
            "openclaw.plugin.json",
            "openclaw/index.mjs",
            "openclaw/report.mjs",
            "openclaw/openclaw.plugin.json",
            "openclaw/package.json",
        ];
        let inodes = || names.map(|name| fs::metadata(root.join(name)).unwrap().ino());
        let first = inodes();
        assert_eq!(
            fs::read(root.join("openclaw/index.mjs")).unwrap(),
            include_bytes!("../assets/harness/openclaw.mjs")
        );
        install(&root).unwrap();
        assert_eq!(inodes(), first, "unchanged files are left in place");
        fs::write(root.join("openclaw/package.json"), "{}").unwrap();
        install(&root).unwrap();
        assert!(fs::read_to_string(root.join("openclaw/package.json")).unwrap().contains("super-desktop-metadata"));
        assert_eq!(fs::read_dir(root.join("openclaw")).unwrap().count(), 4, "no temporary files remain");
        fs::remove_dir_all(root).unwrap();
    }

    /// What a native launch runs and writes, with this run's paths replaced
    /// by placeholders: the command, its metadata file and, for OpenClaw,
    /// the gateway link.
    fn launch_snapshot(root: &Path, agent: &str, command: &str) -> String {
        let launch = prepare_with_root("sd_term_snap", agent, command, Some(root.to_path_buf()));
        let meta = launch.path.clone().expect("native launch has metadata");
        let exe = event_exe(std::env::current_exe().unwrap());
        let normalize = |text: &str| {
            text.replace(&meta.display().to_string(), "<meta>")
                .replace(&root.display().to_string(), "<root>")
                .replace(&exe.display().to_string(), "<exe>")
        };
        let mut written = vec![meta.clone()];
        if agent == "openclaw" {
            written.push(root.join("sd_term_snap.link.json"));
        }
        let mut out = format!("{}\n", normalize(&launch.command));
        for path in written {
            out += &format!("{}: {}\n", normalize(&path.display().to_string()), normalize(&fs::read_to_string(&path).unwrap()));
        }
        out
    }

    #[test]
    fn native_launches_write_the_same_command_and_files() {
        let root = std::env::temp_dir().join(format!("sd-launch-snapshot-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut agents = vec![("claude", "claude"), ("pi", "pi"), ("openclaw", "openclaw tui")];
        // A config the launching shell already holds is merged in; that has
        // its own test.
        if std::env::var_os("OPENCODE_CONFIG_CONTENT").is_none() {
            agents.push(("opencode", "opencode"));
        }
        // A fresh root, then the same root with the adapters already there.
        for pass in ["fresh", "existing"] {
            for (agent, command) in &agents {
                let got = launch_snapshot(&root, agent, command);
                let want = match *agent {
                    "claude" => CLAUDE_SNAPSHOT,
                    "pi" => PI_SNAPSHOT,
                    "openclaw" => OPENCLAW_SNAPSHOT,
                    _ => OPENCODE_SNAPSHOT,
                };
                assert_eq!(got, want, "{agent} launch on a {pass} root");
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn opencode_config_adds_the_plugin_to_the_shells_config() {
        let plugin = Path::new("/state/harness/opencode.mjs");
        assert_eq!(opencode_config(None, plugin).as_deref(), Some(r#"{"plugin":["file:///state/harness/opencode.mjs"]}"#));
        assert_eq!(
            opencode_config(Some(r#"{"theme":"dark","plugin":["mine"]}"#), plugin).as_deref(),
            Some(r#"{"plugin":["mine","file:///state/harness/opencode.mjs"],"theme":"dark"}"#)
        );
        assert_eq!(
            opencode_config(Some(r#"{"model":"x"}"#), plugin).as_deref(),
            Some(r#"{"model":"x","plugin":["file:///state/harness/opencode.mjs"]}"#)
        );
        for unusable in ["not json", "[]", r#""text""#, r#"{"plugin":"mine"}"#] {
            assert_eq!(opencode_config(Some(unusable), plugin), None, "{unusable}");
        }
    }

    const CLAUDE_SNAPSHOT: &str = "env 'SD_HARNESS_FILE=<meta>' 'SD_HARNESS_EXE=<exe>' 'SD_HARNESS_AGENT=claude' sh -c 'export SD_HARNESS_PID=$$; printf '\\''{}'\\'' | \"$SD_HARNESS_EXE\" harness-event init; exec \"$@\"' super-desktop-harness 'claude' '--settings' '{\"hooks\":{\"Notification\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}],\"PermissionRequest\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}],\"PostCompact\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}],\"PostModelSwitch\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}],\"PostToolUse\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}],\"PostToolUseFailure\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}],\"PreCompact\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}],\"PreToolUse\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}],\"SessionEnd\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}],\"SessionStart\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}],\"Stop\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}],\"StopFailure\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}],\"UserPromptSubmit\":[{\"hooks\":[{\"command\":\"'\\''<exe>'\\'' harness-event claude\",\"timeout\":3,\"type\":\"command\"}]}]},\"tui\":\"default\"}'\n<meta>: {\"version\":1,\"agent\":\"claude\",\"launcher\":\"claude\",\"native_session\":\"\",\"title\":\"\",\"prompt\":\"\",\"status\":\"unknown\",\"model\":\"\",\"pid\":0,\"process_start\":\"\",\"emitter\":0,\"observed_at_ms\":0,\"completion_supported\":false,\"completion_id\":null,\"claude_turn\":0,\"claude_turn_active\":false,\"transcript\":\"\"}\n";
    const PI_SNAPSHOT: &str = "env 'SD_HARNESS_FILE=<meta>' 'SD_HARNESS_EXE=<exe>' 'SD_HARNESS_AGENT=pi' sh -c 'export SD_HARNESS_PID=$$; printf '\\''{}'\\'' | \"$SD_HARNESS_EXE\" harness-event init; exec \"$@\"' super-desktop-harness 'pi' '--extension' '<root>/pi.mjs'\n<meta>: {\"version\":1,\"agent\":\"pi\",\"launcher\":\"pi\",\"native_session\":\"\",\"title\":\"\",\"prompt\":\"\",\"status\":\"unknown\",\"model\":\"\",\"pid\":0,\"process_start\":\"\",\"emitter\":0,\"observed_at_ms\":0,\"completion_supported\":false,\"completion_id\":null,\"claude_turn\":0,\"claude_turn_active\":false,\"transcript\":\"\"}\n";
    const OPENCLAW_SNAPSHOT: &str = "env 'SD_HARNESS_FILE=<meta>' 'SD_HARNESS_EXE=<exe>' 'SD_HARNESS_AGENT=openclaw' sh -c 'export SD_HARNESS_PID=$$; printf '\\''{}'\\'' | \"$SD_HARNESS_EXE\" harness-event init; exec \"$@\"' super-desktop-harness 'openclaw' 'tui' '--session' 'sd_term_snap'\n<meta>: {\"version\":1,\"agent\":\"openclaw\",\"launcher\":\"openclaw\",\"native_session\":\"\",\"title\":\"\",\"prompt\":\"\",\"status\":\"unknown\",\"model\":\"\",\"pid\":0,\"process_start\":\"\",\"emitter\":0,\"observed_at_ms\":0,\"completion_supported\":false,\"completion_id\":null,\"claude_turn\":0,\"claude_turn_active\":false,\"transcript\":\"\"}\n<root>/sd_term_snap.link.json: {\"exe\":\"<exe>\",\"path\":\"<meta>\"}\n";
    const OPENCODE_SNAPSHOT: &str = "env 'SD_HARNESS_FILE=<meta>' 'SD_HARNESS_EXE=<exe>' 'SD_HARNESS_AGENT=opencode' 'OPENCODE_CONFIG_CONTENT={\"plugin\":[\"file://<root>/opencode.mjs\"]}' sh -c 'export SD_HARNESS_PID=$$; printf '\\''{}'\\'' | \"$SD_HARNESS_EXE\" harness-event init; exec \"$@\"' super-desktop-harness 'opencode'\n<meta>: {\"version\":1,\"agent\":\"opencode\",\"launcher\":\"opencode\",\"native_session\":\"\",\"title\":\"\",\"prompt\":\"\",\"status\":\"unknown\",\"model\":\"\",\"pid\":0,\"process_start\":\"\",\"emitter\":0,\"observed_at_ms\":0,\"completion_supported\":false,\"completion_id\":null,\"claude_turn\":0,\"claude_turn_active\":false,\"transcript\":\"\"}\n";
}
