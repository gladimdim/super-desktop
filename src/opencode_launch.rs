//! Launch option compatibility and normalization for OpenCode CLI.

use std::{
    collections::HashMap,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
};

const OPTIONS_WITH_VALUES: &[&str] = &[
    "-s",
    "--session",
    "-p",
    "--prompt",
    "-m",
    "--model",
    "--agent",
    "--server",
    "--log-level",
    "--replay-limit",
    "--completions",
    "--port",
    "--hostname",
    "--cors",
    "--title",
    "-f",
    "--file",
];

const NON_INTERACTIVE_SUBCOMMANDS: &[&str] = &[
    "upgrade",
    "update",
    "uninstall",
    "acp",
    "api",
    "debug",
    "auth",
    "login",
    "mcp",
    "plugin",
    "models",
    "stats",
    "run",
    "session",
    "service",
    "reload",
    "machine",
    "pair",
    "serve",
    "attach",
    "web",
    "export",
    "import",
    "completion",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Capabilities {
    pub root_mini_flag: bool,
    pub root_fork_flag: bool,
    pub root_model_flag: bool,
    pub mini_subcommand: bool,
}

fn is_launcher(agent: &str) -> bool {
    agent == "opencode"
}

fn option_width(arg: &str) -> usize {
    if OPTIONS_WITH_VALUES.contains(&arg) { 2 } else { 1 }
}

/// Whether `words` (executable + arguments) invokes the `mini` subcommand.
pub(crate) fn has_mini_subcommand(words: &[String]) -> bool {
    let mut i = 1;
    while i < words.len() {
        let arg = words[i].as_str();
        if arg == "--" {
            break;
        }
        if arg.starts_with('-') {
            i += option_width(arg);
        } else {
            return arg == "mini";
        }
    }
    false
}

/// Whether `command` launches OpenCode's minimal main-screen UI (`mini`
/// subcommand or legacy `--mini` flag).
pub(crate) fn is_mini_command(command: &str) -> bool {
    let words: Vec<String> = shlex::split(command)
        .unwrap_or_else(|| command.split_whitespace().map(str::to_string).collect());
    if has_mini_subcommand(&words) {
        return true;
    }
    let mut i = 1;
    while i < words.len() {
        let arg = words[i].as_str();
        if arg == "--" {
            break;
        }
        if arg == "--mini" {
            return true;
        }
        i += if arg.starts_with('-') { option_width(arg) } else { 1 };
    }
    false
}

/// Recognize a direct interactive OpenCode CLI invocation without altering
/// shell wrappers or non-interactive subcommands.
fn interactive_args(command: &str) -> Option<Vec<String>> {
    if command.contains(['$', '`', '\n', ';', '|', '&', '<', '>', '#', '\\']) {
        return None;
    }
    let args = shlex::split(command)?;
    let executable = Path::new(args.first()?).file_name()?.to_str()?;
    if !is_launcher(executable) {
        return None;
    }
    let mut i = 1;
    let mut checked_positional = false;
    while i < args.len() {
        let arg = args[i].as_str();
        let flag = arg.split('=').next().unwrap_or_default();
        if matches!(flag, "-h" | "--help" | "-v" | "--version" | "--") {
            return None;
        }
        if !arg.starts_with('-') && !checked_positional {
            checked_positional = true;
            if NON_INTERACTIVE_SUBCOMMANDS.contains(&arg) {
                return None;
            }
        }
        i += option_width(arg);
    }
    Some(args)
}

pub(crate) fn parse_help_capabilities(help: &str) -> Option<Capabilities> {
    if !help.contains("--continue")
        && !help.contains("--session")
        && !help.to_ascii_lowercase().contains("opencode")
    {
        return None;
    }
    let mut caps = Capabilities::default();
    let mut in_subcommands = false;
    for line in help.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let upper = trimmed.trim_end_matches(':').to_ascii_uppercase();
        if matches!(upper.as_str(), "SUBCOMMANDS" | "COMMANDS") {
            in_subcommands = true;
            continue;
        }
        if matches!(
            upper.as_str(),
            "FLAGS" | "GLOBAL FLAGS" | "OPTIONS" | "ARGUMENTS" | "USAGE" | "DESCRIPTION" | "EXAMPLES" | "ENVIRONMENT"
        ) {
            in_subcommands = false;
            continue;
        }
        if trimmed.starts_with('-') {
            for token in trimmed.split_whitespace() {
                if !token.starts_with('-') {
                    break;
                }
                let flag = token.trim_end_matches(',').split('=').next().unwrap_or_default();
                match flag {
                    "--mini" => caps.root_mini_flag = true,
                    "--fork" => caps.root_fork_flag = true,
                    "-m" | "--model" => caps.root_model_flag = true,
                    _ => {}
                }
            }
        } else if in_subcommands && trimmed.split_whitespace().next() == Some("mini") {
            caps.mini_subcommand = true;
        }
    }
    Some(caps)
}

type ProbeStamp = Option<(u64, i64, i64)>;
type ProbeCache = HashMap<PathBuf, (ProbeStamp, Option<Capabilities>)>;

fn probe_capabilities(executable: &str) -> Option<Capabilities> {
    static CACHE: Mutex<Option<ProbeCache>> = Mutex::new(None);
    let resolved = crate::tmux::which(executable)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(executable));
    let stamp = std::fs::metadata(&resolved)
        .ok()
        .map(|meta| (meta.len(), meta.mtime(), meta.mtime_nsec()));
    {
        let guard = CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(map) = guard.as_ref() {
            if let Some((cached_stamp, caps)) = map.get(&resolved) {
                if *cached_stamp == stamp {
                    return *caps;
                }
            }
        }
    }

    let mut probe = Command::new("sh");
    probe
        .args([
            "-c",
            "exec \"$1\" --help 2>&1",
            "super-desktop-opencode",
            executable,
        ])
        .stdin(Stdio::null());
    let caps = crate::workspace_model::bounded_output(probe)
        .and_then(|output| parse_help_capabilities(&String::from_utf8_lossy(&output)));

    let mut guard = CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    if map.len() >= 32 {
        map.clear();
    }
    map.insert(resolved, (stamp, caps));
    caps
}

/// Normalize an OpenCode launch command to match the installed OpenCode CLI
/// version (v1.x flags vs v2.x `mini` subcommand and flag removals).
pub fn launch_command(agent: &str, command: &str) -> String {
    normalize_with(agent, command, probe_capabilities)
}

fn normalize_with(
    agent: &str,
    command: &str,
    probe: impl FnOnce(&str) -> Option<Capabilities>,
) -> String {
    if !is_launcher(agent) && !agent.starts_with("custom-") {
        return command.into();
    }
    let Some(args) = interactive_args(command) else {
        return command.into();
    };
    let Some(caps) = probe(&args[0]) else {
        return command.into();
    };

    let mut is_mini_sub = false;
    let mut has_mini_flag = false;
    let mut has_auto_flag = false;
    let mut has_mini_only_user_flag = false;
    let mut checked_positional = false;
    let mut i = 1;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg.starts_with('-') {
            let flag = arg.split('=').next().unwrap_or_default();
            if flag == "--mini" {
                has_mini_flag = true;
            }
            if matches!(
                flag,
                "--auto" | "--yolo" | "--dangerously-skip-permissions"
            ) {
                has_auto_flag = true;
            }
            if matches!(
                flag,
                "-m" | "--model" | "--agent" | "--replay" | "--no-replay" | "--replay-limit"
            ) {
                has_mini_only_user_flag = true;
            }
            i += option_width(arg);
        } else {
            if !checked_positional {
                checked_positional = true;
                is_mini_sub = arg == "mini";
            }
            i += 1;
        }
    }

    let out: Vec<String> = if caps.root_mini_flag {
        if is_mini_sub && !caps.mini_subcommand {
            let mut replaced_mini = false;
            let mut next = Vec::with_capacity(args.len());
            next.push(args[0].clone());
            let mut j = 1;
            while j < args.len() {
                let arg = args[j].as_str();
                if arg.starts_with('-') {
                    let end = (j + option_width(arg)).min(args.len());
                    next.extend(args[j..end].iter().cloned());
                    j = end;
                } else if !replaced_mini && arg == "mini" {
                    replaced_mini = true;
                    next.push("--mini".into());
                    j += 1;
                } else {
                    next.push(args[j].clone());
                    j += 1;
                }
            }
            next
        } else {
            return command.into();
        }
    } else {
        let use_mini = caps.mini_subcommand
            && (is_mini_sub
                || (!caps.root_model_flag && has_mini_only_user_flag)
                || (has_mini_flag && !has_auto_flag));
        let mut next = Vec::with_capacity(args.len() + 1);
        next.push(args[0].clone());
        if use_mini {
            next.push("mini".into());
        }
        let mut skipped_mini_sub = false;
        let mut j = 1;
        while j < args.len() {
            let arg = args[j].as_str();
            if arg.starts_with('-') {
                let end = (j + option_width(arg)).min(args.len());
                let flag = arg.split('=').next().unwrap_or_default();
                let drop = if use_mini {
                    matches!(
                        flag,
                        "--mini" | "--auto" | "--yolo" | "--dangerously-skip-permissions"
                    )
                } else {
                    flag == "--mini" || (!caps.root_fork_flag && flag == "--fork")
                };
                if !drop {
                    next.extend(args[j..end].iter().cloned());
                }
                j = end;
            } else if use_mini && !skipped_mini_sub && arg == "mini" {
                skipped_mini_sub = true;
                j += 1;
            } else {
                next.push(args[j].clone());
                j += 1;
            }
        }
        next
    };

    if out == args {
        return command.into();
    }
    out.iter()
        .map(|word| crate::launch_args::quote(word))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const V2_HELP: &str = r#"DESCRIPTION
  OpenCode command line interface

USAGE
  opencode <subcommand> [flags] [<directory>]

ARGUMENTS
  directory string    Directory to start OpenCode in (optional)

FLAGS
  --standalone            Run with a private server instead of the background service
  --server string         Connect to a server URL instead of the background service
  --auto                  Auto-approve permissions that are not explicitly denied
  --continue, -c          Continue the last session
  --session, -s string    Session ID to continue, or to create if it does not exist
  --prompt, -p string     Prompt to use

GLOBAL FLAGS
  --help, -h                                                          Show help information
  --version, -v                                                       Show version information

SUBCOMMANDS
  mini               Start the minimal interactive interface
  run                Run OpenCode with a message
  serve              Start the v2 API and web server
"#;

    const V1_HELP: &str = r#"opencode [directory]

Commands:
  opencode [directory]  start opencode tui
  opencode run [message..]  run opencode with a message

Options:
  -m, --model     model to use in the format of provider/model
  -c, --continue  continue the last session
  -s, --session   session id to continue
      --fork      fork the session when continuing
      --mini      start minimal interface
      --auto      auto-approve permissions
"#;

    #[test]
    fn parses_v2_and_v1_help_capabilities() {
        assert_eq!(
            parse_help_capabilities(V2_HELP),
            Some(Capabilities {
                root_mini_flag: false,
                root_fork_flag: false,
                root_model_flag: false,
                mini_subcommand: true,
            })
        );
        assert_eq!(
            parse_help_capabilities(V1_HELP),
            Some(Capabilities {
                root_mini_flag: true,
                root_fork_flag: true,
                root_model_flag: true,
                mini_subcommand: false,
            })
        );
        assert_eq!(parse_help_capabilities("unrelated output"), None);
    }

    #[test]
    fn normalizes_opencode_v2_launches_across_fresh_saved_custom_and_resume() {
        let v2 = parse_help_capabilities(V2_HELP).unwrap();
        for (input, expected) in [
            ("/usr/bin/opencode --auto", "/usr/bin/opencode --auto"),
            ("/usr/bin/opencode --mini --auto", "/usr/bin/opencode --auto"),
            (
                "/usr/bin/opencode --mini --auto --session ses_abc",
                "/usr/bin/opencode --auto --session ses_abc",
            ),
            (
                "/usr/bin/opencode --auto --continue --fork",
                "/usr/bin/opencode --auto --continue",
            ),
            (
                "/usr/bin/opencode --mini --auto --continue --fork",
                "/usr/bin/opencode --auto --continue",
            ),
            ("/usr/bin/opencode --mini", "/usr/bin/opencode mini"),
            (
                "/usr/bin/opencode --mini --continue --fork",
                "/usr/bin/opencode mini --continue --fork",
            ),
            (
                "/usr/bin/opencode -m strata/qwen",
                "/usr/bin/opencode mini -m strata/qwen",
            ),
            (
                "/usr/bin/opencode --mini --auto -m strata/qwen",
                "/usr/bin/opencode mini -m strata/qwen",
            ),
            ("/usr/bin/opencode mini --auto", "/usr/bin/opencode mini"),
            (
                "/usr/bin/opencode mini --continue --fork",
                "/usr/bin/opencode mini --continue --fork",
            ),
        ] {
            let got = normalize_with("opencode", input, |_| Some(v2));
            assert_eq!(got, expected, "input: {input}");
        }

        // Custom launchers directly running opencode get the same normalization.
        assert_eq!(
            normalize_with("custom-oc", "/usr/bin/opencode -m strata/qwen", |_| Some(v2)),
            "/usr/bin/opencode mini -m strata/qwen"
        );
    }

    #[test]
    fn preserves_opencode_v1_and_translates_mini_subcommand_back() {
        let v1 = parse_help_capabilities(V1_HELP).unwrap();
        for (input, expected) in [
            ("/usr/bin/opencode --mini --auto", "/usr/bin/opencode --mini --auto"),
            (
                "/usr/bin/opencode --auto --continue --fork",
                "/usr/bin/opencode --auto --continue --fork",
            ),
            (
                "/usr/bin/opencode mini -m strata/qwen",
                "/usr/bin/opencode --mini -m strata/qwen",
            ),
        ] {
            assert_eq!(
                normalize_with("opencode", input, |_| Some(v1)),
                expected,
                "input: {input}"
            );
        }
    }

    #[test]
    fn leaves_non_interactive_wrappers_other_agents_and_unprobed_unchanged() {
        let v2 = parse_help_capabilities(V2_HELP).unwrap();
        for command in [
            "opencode run hi",
            "opencode serve --port 8080",
            "opencode --help",
            "sh -c 'opencode --mini'",
            "opencode && echo ok",
        ] {
            assert_eq!(
                normalize_with("opencode", command, |_| panic!("unexpected probe for {command}")),
                command,
                "command: {command}"
            );
        }
        assert_eq!(
            normalize_with("claude", "opencode --mini --auto", |_| panic!("wrong agent probed")),
            "opencode --mini --auto"
        );
        assert_eq!(
            normalize_with("opencode", "opencode --mini --auto", |_| None),
            "opencode --mini --auto"
        );
        // `--prompt mini` must not misdetect `mini` as a subcommand.
        assert!(!has_mini_subcommand(&[
            "opencode".into(),
            "--prompt".into(),
            "mini".into()
        ]));
        assert_eq!(
            normalize_with("opencode", "opencode --auto --prompt mini", |_| Some(v2)),
            "opencode --auto --prompt mini"
        );
        assert!(!is_mini_command("opencode --auto --prompt mini"));
        assert!(!is_mini_command("opencode --auto --prompt --mini"));
        assert!(is_mini_command("opencode mini -m strata/qwen"));
        assert!(is_mini_command("opencode --mini --auto"));
    }

    #[test]
    fn installed_opencode_probe_normalizes_legacy_launches_if_present() {
        let Some(bin) = crate::tmux::which("opencode") else {
            return;
        };
        let normalized = launch_command("opencode", &format!("{bin} --mini --auto"));
        assert!(!normalized.is_empty());
        if probe_capabilities(&bin).is_some_and(|caps| !caps.root_mini_flag && caps.mini_subcommand)
        {
            assert_eq!(normalized, format!("{bin} --auto"));
            assert_eq!(
                launch_command("opencode", &format!("{bin} -m strata/qwen")),
                format!("{bin} mini -m strata/qwen")
            );
            assert_eq!(
                launch_command("opencode", &format!("{bin} --auto --continue --fork")),
                format!("{bin} --auto --continue")
            );
            assert_eq!(
                launch_command("opencode", &format!("{bin} mini --continue --fork")),
                format!("{bin} mini --continue --fork")
            );
        }
    }
}
