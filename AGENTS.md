# SUPER DESKTOP contributor instructions

<!-- super-desktop-code-mcp:start -->
## Codebase Navigation (Super Desktop Code MCP)

When `super-desktop-code` MCP is enabled in this terminal, query it **before** calling `read_file`, `grep`, or `rg` on source files (if it reports disabled or not enabled for this terminal, skip it and use normal tools without retrying or running the CLI fallback). Replace `rg`/`grep` with `code_search` (grouped by enclosing symbol) and replace full-file `read_file` with `code_outline` + batched `code_slice`. This repository's index is strictly isolated in `.codegraphtool/index.sqlite`. Call these exact signatures directly (no need to read schema JSON files first):
- `code_explore`: `{"query": "<keywords/symbol/path/route>", "mode": "outline|full", "budget_lines": 160, "max_tokens": 2500}`
- `code_search`: `{"pattern": "<regex|literal>", "path": "<subdir/>", "expand": false, "max_tokens": 2500}`
- `code_slice`: `{"targets": ["Type::method", "file:L1-L40"], "max_lines": 220, "max_tokens": 2500}`
- `code_outline`: `{"file": "<path>", "max_symbols": 120}`
- `code_impact`: `{"symbol": "<symbol|file|/api/v1/...>", "depth": 2}`
- `code_trace`: `{"source": "<from>", "target": "<to>", "max_hops": 5}`
- `code_diff_context`: `{"base": "HEAD", "staged": false, "max_tokens": 2500}`
- CLI fallback (only when enabled): `super-desktop code-mcp explore "<query>"`
<!-- super-desktop-code-mcp:end -->

When a change in this repository adds, changes, or removes a feature exposed to
the Android companion, update the maintained Android feature inventory in the
sibling `OmarchyAILauncher` repository at `designs/ANDROID_FEATURES.md` in the
same work. Document the user entry point, behavior, bridge dependency, and
meaningful limits. Keep planned features out of the implemented inventory.

The Android repository's own `AGENTS.md` has the full Android feature and build
instructions. Changes only to PC-to-PC or Linux-only behavior do not require an
Android feature inventory update.

## Bridge protocol compatibility (released PCs and released phones)

The phone bridge (`PROTOCOL.md` in the private repository, wire version 3)
connects SUPER DESKTOP on a PC to the Android app. The two are updated
independently: PCs through Settings → Updates or the install command, phones
through Google Play. Any released desktop build must keep working with any
released Android build, in both directions. Never assume both sides update
together.

- **Before changing the bridge in any way, ask the user and wait for a yes.**
  That covers every endpoint, message, field, header, pairing, auth or
  discovery change, additive or not. Say what changes, why, and how old phones
  and old PCs keep working. Do not start the change on a maybe.
- Change the bridge only additively: new optional fields, endpoints and
  headers. Never remove, rename or retype a field, change a unit or meaning,
  tighten validation, or reuse an old name for new behavior. A breaking wire
  change needs the user's agreement first.
- An old phone on this new PC must keep working unchanged, and a new phone on
  an old PC must degrade cleanly. Keep every existing response shape, status
  code and route, and keep ignoring unknown request fields.
- A change to the bridge is made together with the matching Android work in
  `../OmarchyAILauncher` and published together: publish the desktop release
  first, then the app, after testing this build against the latest released
  Android app and the new app against this build. Do not release the bridge
  side alone unless the change is additive and verified against the released app.
- State the minimum version each side needs in the commit message and in the
  notes (`designs/ANDROID_FEATURES.md` and `PROTOCOL.md` in the private
  repository).
- Keep the compatibility paths and their tests; remove one only after the user
  confirms that no supported release still uses it.

## Releases (git tags)

A release is an annotated git tag `vX.Y.Z` on the commit whose `Cargo.toml`
version is X.Y.Z, plus a GitHub Release. People use it to install an exact
version (`SUPER_DESKTOP_VERSION=vX.Y.Z` with `install.sh`, see `guides/INSTALL.md`'s
"Installing a specific version"), for example to match an older phone app.
Make one only when the user says to release; never tag on your own. The
version changes only for a release, so every version is a release.

When the user asks for a release:

1. Start from a clean `master` that is pushed, with the tests passing. Read the
   last tag (`git tag --sort=-v:refname | head -1`) and the current version,
   and get the new version from the user.
2. Write the changelog from `git log <last tag>..HEAD` in plain language, in
   groups: what users see, bridge changes, fixes. Public rules apply: shipped
   behavior only, no links to the private notes, no unreleased plans.
3. Work out the protocol version (`PROTOCOL.md` in the private repository) and
   the phone app versions it works with: the oldest and the newest Android app,
   from `../OmarchyAILauncher/designs/ANDROID_FEATURES.md`, the app's
   `versionName` and Play release history, and a real check with each
   supported app build where you can. Say plainly what was tested and what was
   not. If the release changes the bridge, name the minimum version each side
   needs.
4. Show the user the changelog and those versions, and publish only after they
   agree.
5. Raise the version in `Cargo.toml` and `Cargo.lock` in one release commit
   ("Release X.Y.Z") and push it. Then tag and publish that commit:
   `git tag -a vX.Y.Z -m "SUPER DESKTOP X.Y.Z" <commit>`,
   `git push origin vX.Y.Z`, then `gh release create vX.Y.Z --title
   "SUPER DESKTOP X.Y.Z" --notes-file <notes>`. The notes start with three
   lines: Protocol, Android app (oldest to newest), and Install
   (`SUPER_DESKTOP_VERSION=vX.Y.Z` command), then the changelog. Leave the
   Android line out, and name no app version anywhere, until the user says the
   Android app is public.
6. Add a row to the compatibility table in `guides/INSTALL.md` (a normal commit; the release
   tag stays on the release commit). Then check the command in a scratch
   clone (`git clone --branch vX.Y.Z`), never on the user's own install, and
   open the Release page.
7. Never move, delete or re-tag a published tag. A mistake is fixed with a new
   release. Tell the user to release the matching Android build in the same
   window when the bridge changed.

## Docs and plans live in the private OmarchyAILauncher repository

This repository is public. Its plans, design notes, protocol notes,
performance measurements and implementation write-ups are kept secret in the
private sibling repository, at `../OmarchyAILauncher/desktop-docs/` (index:
`desktop-docs/README.md`). It holds the PC-to-PC plan and protocol, harness
integrations and logos, completion notifications, file previews, phone prompt attachments,
mobile terminal output and Linux performance notes.

- Read the relevant `desktop-docs/` file before changing that area, and update
  it in the same work when behavior, limits or plans change. Commit and push
  that update in the OmarchyAILauncher repository.
- Write every new plan, design document, investigation or measurement there,
  and add it to the index. Never add one to this repository, including under
  `docs/`, which is the public website.
- Public files (README, SECURITY.md, the website, code comments, test
  docstrings, commit messages) must not link to or quote those notes, or
  describe unreleased plans. Describe shipped, user-facing behavior only.
- This repository's Markdown is limited to README.md, CLI.md (the public command
  reference), SECURITY.md, these
  instructions, `guides/*.md` (public shipped user guides split out of README.md),
  `assets/logos/` attribution and licenses,
  `docs/screenshots/README.md`, and the plugin skill under `skills/`.
- If `../OmarchyAILauncher` is not checked out, ask for it instead of writing
  the notes here.

## Plugins (QML surfaces) and their skill

A plugin is a folder in `~/.config/super-desktop/plugins/<id>/` with a
`plugin.json` and QML. `sd-qml-host` (`qml-host/`, C++/Qt Quick, built by
`scripts/build-qml-host.sh`) renders each surface off screen and the overlay
shows its frames (`src/plugins/` without GTK, `src/plugin_ui/` with it).
`skills/super-desktop-plugin/` is the skill agents follow to write plugins;
it is built into the binary and copied into every plugin folder, so it is
the public contract of the plugin API.

- Any change to the plugin API (manifest fields, slots, the `sd` object,
  `sd.call` methods, errors, limits, the `super-desktop plugin` commands)
  updates `SKILL.md`, the examples and the tests in the same commit.
- Plugin API 1 only grows: new optional fields, slots and methods. Never
  remove, rename or retype anything, or tighten validation. A breaking change
  is API 2 and needs the user's agreement first.
- The host protocol between the overlay and `sd-qml-host` grows the same way:
  unknown messages and fields are ignored on both sides.
- Keep the examples valid (`cargo test plugins_`) and keep `plugin check` and
  `plugin snapshot` working without a running overlay: they are how agents
  see their own work.
- Plugins never change the bridge or the PC-to-PC protocol, and never feed a
  card title or a harness prompt.
- The plugin host never opens a window: it runs on Qt's offscreen platform.
  Tests point `SD_PLUGINS_DIR` and `SD_PLUGINS_STATE_DIR` at the private test
  root (`src/test_isolation.rs`).

## The version changes only for a release

Do not raise the version in `Cargo.toml` and `Cargo.lock` in ordinary commits.
It changes only when the user tells you to release a new version, and then to
the version they name (ask which if they did not): a release commit edits both
files together, and that commit is tagged (see "Releases (git tags)"). Installs
follow the release tags, not `master`: `install.sh` checks out the newest
`vX.Y.Z` tag, and Settings → Updates offers an update when the newest tag's
Cargo.toml is newer than the running build. A release reaches users only once
its tag is pushed. Both record what a clone follows in its git config
(`superdesktop.channel`: `releases`, `pinned` or `branch`); keep
`install.sh` and `src/updates.rs` in step. The checked-in `.githooks/pre-commit` never changes a version; it
refuses a commit whose `Cargo.toml` and `Cargo.lock` versions differ. Enable it
once per clone with `git config core.hooksPath .githooks`, and do not bypass it
(`--no-verify`). A rebase or merge conflict in the version line resolves to the
higher version.

## Responsive toolbar invariant

The local and remote top bars must fit the current display's allocated logical
width, including after output, scale, and window-size changes. Never size the
toolbar from physical pixels, a minimum desktop resolution, saved card extents,
or an inactive workspace's preferred size.

Arrange, Settings, and Hide must remain visible, right-aligned within the bar's
padding, and clickable. Keep these actions outside scrolling containers. Let
launchers and folder controls shrink or scroll, and hide optional brand/shortcut
labels on narrow displays before sacrificing the actions. Off-screen, restored,
dragged, or animating cards must not enlarge the overlay window.

Any change to toolbar layout, sizing, contents, or workspace containers must
preserve and run `cargo test toolbar_`. Regression coverage must include all
three toolbar sizes, narrow and wide logical widths, repeated shrinking and
growing, empty and overflowing launcher lists, long folder paths, off-screen
cards, and a mapped window with hit tests for every right-side action. Exercise
the production sizing callback; a manually allocated standalone widget alone
is not sufficient. Run the full test suite before rebuilding the installed app,
and report any unrelated failures or excluded tests explicitly.

## Card titles (regressed three times)

A card's title, and the phone's `lastPrompt`, must only ever show a prompt the
user submitted to that card's own harness. Never derive it from terminal
output, assistant text, tool results, or turns the harness injects itself.
Claude Code, for example, writes background-task results (`<task-notification>`),
slash-command echoes, `!` shell input/output, reminders and auto-continuations
as "user" turns, and sends them to the `UserPromptSubmit` hook.

- Every prompt stored in or read from harness metadata must pass
  `harness_record::is_user_prompt`: in `apply`, `apply_claude`, the Claude
  transcript reader, and `harness_metadata::inspect_option` (the single read
  path for desktop cards, the phone list and the phone terminal header). A new
  prompt source must use the same check; do not bypass it.
- In Claude transcripts, skip user records with `promptSource: "system"` or an
  `origin.kind` of `task-notification`/`auto-continuation`. When Claude Code
  adds a new injected kind, extend the filter and the tests together.
- The `UserPromptSubmit` hook input carries only the text, with no origin. Some
  injected turns are plain prose (the usage-limit "Your claude.ai usage limit
  has reset. Continue…" auto-continuation), so the hook's prompt is also
  vetoed when the transcript records the same text as injected, and Stop
  repairs a stored prompt the transcript marks as injected (its record can
  land after the hook). Do not remove either step.
- An injected turn still counts as a turn for status and completion tracking;
  it only must not replace the prompt.
- Any change to prompt/title capture, harness hooks or adapters must preserve
  and run `cargo test card_title_`. Those tests must fail if the filter is
  removed; add a case for every new injected-turn shape you see in the wild.

## Tests never reach the user's live terminals

Tests are often run from inside a card, whose `$TMUX` points at the user's
tmux server (plain `tmux` follows `$TMUX` even when `TMUX_TMPDIR` is set).
`src/test_isolation.rs` runs before any test: it drops `TMUX`, `TMUX_PANE` and
the card's `SD_HARNESS_*` variables, and points `TMUX_TMPDIR` and
`XDG_RUNTIME_DIR` at a private `/tmp/sd-test-<pid>` that is cleaned up on exit.
Every process a test starts inherits that. Do not remove it or work around it
(no hard-coded `/tmp/tmux-<uid>` or `/run/user/<uid>` paths in tests), and keep
`cargo test test_isolation` passing; it fails if the isolation is gone. A test
that re-runs itself in a private root must still clear `TMUX` for every tmux
command it runs in the parent, including cleanup.

## GTK tests never use the user's desktop

Tests must not open windows on the user's screen. Every GTK test runs its
assertions in a child process through `gtk_test::run_in_child_process`, which
starts a private, invisible Broadway display (`gtk4-broadwayd`, one per child,
web viewer bound to 127.0.0.1) and strips `WAYLAND_DISPLAY`, `DISPLAY` and the
Hyprland variables from the child. Without `gtk4-broadwayd` the test is skipped;
it never falls back to the desktop. Do not call `gtk4::init()` outside such a
child, and do not launch GTK probes, screenshots (`grim`) or input injection
(`wtype`) against the real session.

Broadway's screen is fixed at 1024×768, so tests that map larger windows or
need exact window geometry use `run_in_child_process_needing_large_screen` and
are skipped by default (currently the toolbar mapped-window hit tests, the
remote pan/zoom drag, the slide and the outline-resize tests). Run them only
with the user's agreement via `SD_GTK_TESTS_ON_DESKTOP=1`, or once a hidden
large virtual screen (Xvfb) is wired in. Report these skips explicitly. The same
rule covers scripts: `tests/two_pc_matrix.py` runs its GUI phase on Broadway.

## Codebase map & feature recipes

### Crate & process boundaries

- **`src/lib.rs` (GTK-free core, compiles with `--no-default-features`)**:
  Structured CLI (`cli*`), Super Desktop Code MCP engine & server (`code_graph`),
  local control wire protocol (`control`,
  `control_journal`, `control_output`), MCP (`mcp.rs` loaded via `cli.rs`,
  `mcp_operations`, `mcp_client_tools`, `mcp_settings`), shared `platform::*`
  (including `platform::fs` for private `0700`/`0600` atomic I/O, bounded
  `O_NOFOLLOW` reads, and `constant_time_eq`), `plugins::*`, `harness_record`,
  `session_id`, `session_task`, `terminal_text`, and `preload`. Never import
  `desktop`-only dependencies (`gtk4`, `vte4`, `reqwest`, `ring`, `chrono`,
  `shlex`) into `src/lib.rs` modules — CI checks `--no-default-features`.
- **`src/main.rs` (desktop binary `super-desktop`)**: GTK4/LayerShell overlay,
  VTE cards (`mini_terminal/`), remote workspace (`remote_terminal.rs`,
  `peer_*.rs`), editor (`editor/`), settings (`harness_settings/`), plugin UI
  (`plugin_ui/`), phone/PC bridge (`bridge.rs` + `bridge/` + `bridge_*.rs`),
  Telegram bot & Mini App (`telegram/`), and tmux integration (`tmux/`).
- **`src/bin/super-desktop-client.rs`**: Fast GTK-free client entrypoint
  installed as `super-desktop` for CLI/IPC dispatch without loading GTK.
- **`qml-host/main.cpp`**: Offscreen Qt Quick host (`sd-qml-host`) built by
  `scripts/build-qml-host.sh`.
- **Sockets & daemons**: Legacy UI/IPC uses `super-desktop.sock`; structured
  CLI/MCP uses `$XDG_RUNTIME_DIR/super-desktop/control-v1.sock`. Background
  workers are `daemon`, `harness-bridge`, and `telegram-bot`. Note that
  `src/headless.rs` mirrors startup preference init and legacy socket IPC for
  headless runs — keep it in step when changing daemon boot/IPC behavior.

### Where to edit for a new feature

| Task | Primary files | Watch out for |
|---|---|---|
| **New AI harness** | `src/tmux/registry.rs` (`HARNESS_KEYS`, `get_agent_config` — single source of truth for label, icon, tooltip, commands, default args; use `canonical_harness_key` for aliases); `assets/logos/` + `src/brand.rs`; optional: `src/slash_commands.rs`, `src/tmux/resume.rs`, `src/tmux/status.rs`, `src/usage.rs`, `src/prompt_attachments.rs` | `src/harness_bar.rs` derives labels/tooltips from `tmux::registry`; check `cargo test card_title_` if adding prompt/transcript parsing. |
| **New CLI / control / MCP command** | `src/control.rs` (`METHODS` + `Command` variant); `src/cli.rs` (`COMMANDS` + `LIVE` dispatch) + `src/cli_<family>.rs`; `src/main.rs` (`control_handler`) + `src/control_<family>.rs` / `src/window/cli*.rs`; `src/mcp_operations.rs` (schema-derived MCP projection) or `src/mcp.rs`; `CLI.md` | `cli::tests::wire_schema_contains_all_local_methods_and_strict_requests` enforces `Command <-> METHODS` symmetry. Regenerate `docs/cli.html` with `python3 scripts/render-cli-reference.py` after editing `CLI.md`. |
| **New preference or Settings page** | Preference: `src/state.rs` (`AppState` with `#[serde(default)]`), `src/harness_settings/`, `src/window/cli_preferences.rs`, plus `src/main.rs` & `src/headless.rs` if applied on boot. Page: `src/harness_settings/` + `src/harness_settings.rs` (`SettingsPage`) + `src/harness_settings/home_page.rs` | Keep `src/window/cli_preferences.rs` allowlist and live-apply match in sync with `AppState`. |
| **Toolbar or card action** | Local bar: `src/window.rs` + `src/window/top_bar.rs`; remote bar: `src/machine_selector.rs`; cards: `src/mini_terminal.rs` + `src/window/cards.rs` (+ `src/remote_terminal.rs` if remote); CSS: `src/styles.rs` | Always run `cargo test toolbar_` after any toolbar/workspace layout change. |
| **New Telegram command** | `src/telegram/router.rs` (`BOT_COMMANDS` + `handle_command`; `/help` is derived from `BOT_COMMANDS`), `src/telegram/desktop.rs` (`DesktopBackend`), `src/telegram/tests.rs` | Respect `cfg.permissions.*` and secret redaction (`src/telegram/redact.rs`). |
| **New plugin `sd.call` method** | `src/plugin_ui/api.rs` (`call`/`call_async` + `SUPPORTED_METHODS`), `src/window/plugin_hooks.rs` if overlay state is needed, `skills/super-desktop-plugin/SKILL.md` + examples | Plugin API 1 is additive only; run `cargo test plugins_`. |
| **Private files / secrets** | `super_desktop::platform::fs` (`ensure_private_dir`, `verify_private_dir`, `atomic_write_private`, `read_private_bounded`, `constant_time_eq`) | Never write private state with plain `std::fs::write` or fall back to world-writable `/tmp`. |

### Auto-configured harness hooks & Super Desktop Code MCP

- **Daemon startup & launch-time hook setup**: `ensure_harness_integrations()` in
  `src/main.rs` (background thread) and `harness_metadata::prepare()`
  automatically install missing integrations for installed harnesses while
  preserving existing user hooks:
  - **Antigravity (`agy`)**: installs the `super-desktop` `PreInvocation` hook
    in `~/.gemini/config/hooks.json` (enabling conversation UUID tracking,
    titles, prompts, and **Resume conversation**).
  - **Hermes (`hermes`)**: installs the plugin in
    `~/.hermes/plugins/super-desktop/`.
  - **Claude Code / OpenCode / Pi**: wired per launch via `--settings`,
    `OPENCODE_CONFIG_CONTENT`, and `--extension` (no global hook file edits).
- **Super Desktop Code MCP (`src/code_graph/`, MCP key `super-desktop-code`)**:
  when enabled in **Settings → Super Desktop Code MCP**, daemon startup and
  toggling the master switch ON automatically wire
  `super-desktop-client code-mcp serve` (`super-desktop-code`, migrating legacy
  `code-graph` entries) into installed harnesses (Antigravity, OpenCode, Claude
  Code, Codex). Each launched tmux session exports `SD_CODE_GRAPH_SESSION`,
  `SD_CODE_GRAPH_WORKSPACE`, and `SD_CODE_GRAPH_HARNESS`; terminals opt in
  individually (or via per-project Auto-ON) with live Green/Yellow/Red badge
  states and token-savings tracking.

### Runtime pitfalls & verification commands

- **`panic = "abort"` in release builds (`Cargo.toml`)**: Never leave
  `.lock().unwrap()` on shared mutexes in daemon/worker paths (use
  `.unwrap_or_else(|e| e.into_inner())`), and never hold a `RefCell` borrow
  across a synchronous GTK signal callback.
- **`LD_PRELOAD` hygiene (`src/preload.rs`)**: `gtk4-layer-shell` is stripped
  from `LD_PRELOAD` at process start so child terminals do not inherit it, and
  re-applied explicitly when spawning the overlay daemon.
- **Core checks before finishing a change**:
  - `cargo test --locked --no-default-features` (verifies GTK-free `lib` + `super-desktop-client`)
  - `cargo clippy --all-targets`
  - `cargo test --lib` and `cargo test --bin super-desktop`
  - Targeted invariants: `cargo test toolbar_`, `cargo test card_title_`, `cargo test test_isolation`, `cargo test plugins_`
  - After editing `qml-host/`: `scripts/build-qml-host.sh debug`
  - After editing `CLI.md`: `python3 scripts/render-cli-reference.py --check`
  - After editing `install.sh` / `docs/install/*.sh`: `bash tests/install_binary_repo.sh`
