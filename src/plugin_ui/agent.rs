//! Opens an AI agent's card in a plugin folder and, when asked, types the
//! user's request into it once the agent is ready, through the same path a
//! prompt from the phone takes. The request is never put on the command
//! line: a card's command is reused when it is resumed later.
use std::time::{Duration, Instant};

const READY_TIMEOUT: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(400);
/// For an agent whose prompt box cannot be read: the screen has to be still
/// for this long, and at least `QUIET_START` after launch.
const QUIET: Duration = Duration::from_millis(1500);
const QUIET_START: Duration = Duration::from_secs(4);

/// Opens `harness` in `folder`; types `request` when given. Returns at once.
pub fn open(harness: &str, folder: &std::path::Path, request: Option<String>) -> Result<(), String> {
    if matches!(harness, "shell" | "herder") {
        return Err("Plugins can only be edited or reviewed by an AI coding agent, not a raw shell.".into());
    }
    let hooks = super::api::hooks().ok_or("SUPER DESKTOP is still starting")?;
    let folder = folder.to_str().ok_or("the plugin folder's path is not UTF-8")?;
    let session = (hooks.open_card)(harness, folder)?;
    if let Some(request) = request.filter(|r| !r.trim().is_empty()) {
        let harness = harness.to_owned();
        std::thread::Builder::new()
            .name("sd-plugin-request".into())
            .spawn(move || {
                if let Err(e) = type_when_ready(&session, &harness, &request) {
                    eprintln!("SUPER DESKTOP: the plugin request was not typed into {session}: {e}");
                }
            })
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Harnesses that support a verified read-only sandbox for reviewing untrusted plugins.
pub const READONLY_REVIEW_HARNESSES: &[&str] = &["claude", "codex"];

/// Returns the preferred installed/offered harness that supports verified read-only review.
pub fn preferred_readonly_reviewer() -> Option<String> {
    let offered: Vec<String> = super::api::hooks()
        .map(|h| (h.harnesses)())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|h| h["id"].as_str().map(str::to_owned))
        .collect();
    for candidate in READONLY_REVIEW_HARNESSES {
        if offered.iter().any(|id| id == candidate) {
            return Some((*candidate).to_owned());
        }
    }
    READONLY_REVIEW_HARNESSES
        .iter()
        .copied()
        .find(|bin| crate::tmux::which(bin).is_some())
        .map(str::to_owned)
}

/// Opens a read-only plugin review card with strict read-only/no-MCP flags.
/// Fails closed for harnesses that lack a verified read-only review mode so
/// untrusted plugin code can never trigger unrestricted agent execution.
pub fn open_readonly_review(harness: &str, folder: &std::path::Path, request: String) -> Result<(), String> {
    let readonly_cmd = match harness {
        "claude" => {
            "claude --permission-mode plan --allowedTools Read,Glob,Grep --setting-sources \"\" --strict-mcp-config"
        }
        "codex" => {
            "codex --sandbox read-only --ask-for-approval on-request --ignore-user-config --ignore-rules -c mcp_servers={}"
        }
        _ => {
            return Err(
                "Read-only plugin review requires Claude Code or Codex so untrusted plugin files cannot run commands."
                    .into(),
            );
        }
    };
    let folder_str = folder.to_str().ok_or("the plugin folder's path is not UTF-8")?;
    let session = match super::api::open_custom_card(harness, folder_str, Some(readonly_cmd)) {
        Some(res) => res?,
        None => return Err("SUPER DESKTOP is still starting".into()),
    };
    let harness = harness.to_owned();
    std::thread::Builder::new()
        .name("sd-plugin-review".into())
        .spawn(move || {
            if let Err(e) = type_when_ready(&session, &harness, &request) {
                eprintln!("SUPER DESKTOP: the plugin review request was not typed into {session}: {e}");
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn type_when_ready(session: &str, harness: &str, request: &str) -> Result<(), String> {
    let start = Instant::now();
    let mut control: Option<crate::tmux_control::Control> = None;
    let mut last = String::new();
    let mut still_since = Instant::now();
    loop {
        if start.elapsed() > READY_TIMEOUT {
            return Err("the agent did not become ready in time".into());
        }
        std::thread::sleep(POLL);
        if !crate::tmux::session_exists(session) {
            continue;
        }
        let status = crate::tmux::inspect_status(session, harness);
        if status.status == "EXITED" {
            return Err("the agent exited".into());
        }
        if control.is_none() {
            control = crate::tmux_control::Control::open(session).ok();
        }
        let Some(screen) = control.as_mut().and_then(|c| c.capture().ok()) else {
            control = None;
            continue;
        };
        let ready = match crate::prompt_attachments::composer_has_draft(&status.cmd, &screen) {
            // An empty prompt box. (A trust question or a menu reads as a
            // draft: wait for the user to answer it.)
            Some(false) => true,
            Some(true) => false,
            None => {
                if screen != last {
                    last = screen;
                    still_since = Instant::now();
                }
                !last.trim().is_empty() && start.elapsed() > QUIET_START && still_since.elapsed() > QUIET
            }
        };
        if ready {
            drop(control);
            let request_id = format!("plugin-{}", start.elapsed().as_nanos());
            return crate::prompt_attachments::submit(session, "plugin-create", request, &request_id, &[], || true);
        }
    }
}
