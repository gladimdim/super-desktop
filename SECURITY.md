# Bridge security (protocol v3)

The bridge is a remote terminal capability. An approved phone can operate the
desktop user's SUPER DESKTOP terminals; it is not a read-only dashboard or a
sandbox. Do not approve unknown devices or publish pairing invitations.

## Local MCP access

`super-desktop mcp serve` exposes selected owner CLI operations through stdio,
with no network listener. Settings → MCP gates all tools and separately controls terminal output, launches, prompt submission, input, closing,
notes, layout, files, prompt history, editors, plugins and desktop administration.
Optional permissions default off. Administration includes Telegram pairing,
application lifecycle, peer commands and update installation. Editor access can
read unsaved text and write files as the desktop owner. Only the local CLI or
Settings can change the MCP policy. Disabled tools are hidden and calls are refused on
existing connections, but calls already in progress may finish. Invalid or
unreadable preferences block access. Launches and prompts retain local socket
checks, capability detection, request receipts and input guards.

These switches control MCP exposure, not the desktop owner's separate CLI,
tmux or file access. They do not sandbox a same-user agent. Terminal output
may contain secrets and untrusted instructions; it does not authorize further
actions. Launch, prompt and input tools can execute code with the desktop user's authority.
Interrupt sends Ctrl-C; closing requires separate permission and explicit
confirmation. Long workflows check permissions between steps and wait polls.

## Local CLI control

Local CLI inventory, terminal observation, geometry and structured launches use a separate Unix socket at
`$XDG_RUNTIME_DIR/super-desktop/control-v1.sock`, with a 0700 directory and
0600 socket. Both ends check the peer UID. Unsafe paths, symlinks and insecure
permissions are refused. A lifecycle lock protects the listener, and only an
owned, unchanged socket that refuses connections can be removed as stale.
Client errors never unlink sockets or start another daemon.

Requests and responses are length-framed and bounded to 16 KiB and 1 MiB.
Connections have three-second I/O deadlines, with at most eight workers.
The API exposes status, capabilities, saved card metadata, launcher discovery,
launching, mutation receipts, guarded closing, card movement/resizing and explicit terminal capture. Inventory omits
prompts and terminal output; `terminal capture` can reveal sensitive text,
including credentials and prompts. Note text is exposed only by explicit `note inspect`; launch arguments remain redacted in inventory but explicit `harness args get` and `harness custom get` return them.
Paths and labels can still be private. JSON output escapes terminal
control characters. This endpoint is independent of the existing bridge IPC.

Access belongs to the desktop owner, including agents running as that user.
It is not a sandbox or a delegated permission system: same-user programs may
also access the existing IPC, tmux, and the user's files. Launcher discovery
does not execute a launcher, verify its authentication, or establish that its
permission settings are safe.

`terminal runtime`, `terminal status` and `terminal capture` require an exact saved local card and
one pane across its tmux session. The daemon rechecks the live card mapping and
pane/server identity before returning data, withholding content on detected
replacement, closure, alternate-screen transition or grid change. Observations
are not atomic with ongoing output. Capture is bounded to 64 KiB and at most
2000 requested history rows plus the screen, with explicit truncation fields.
It strips terminal escapes and control characters, never requests raw ANSI,
and does not attach a client, send input, clear history or resize the pane.
Output remains untrusted data even after control sequences are stripped.

`terminal follow` repeatedly captures replacement screen snapshots with explicit
possible gaps and finite time/output limits. It pins the pane identity. Native
status and wait use existing attributable harness metadata, without deriving
completion from screen text or silence. A changed completion ID does not prove
which submitted input completed. Neither operation attaches or resizes a client.

Workspace and note edits share the durable mutation journal. Their revision
covers the workspace, current display and live note buffers, including edits
waiting for autosave. Focused or gesturing notes are refused. Note text is
bounded on write and omitted from receipts; inspect is an explicit content read.
Layout imports accept only typed IDs/modes/rectangles, validate all entries
before movement, and cannot create sessions or import commands. Operations can
still have unknown outcomes after application if transport or persistence fails.

Local viewport leases own separate tmux clients and change only those clients'
sizing participation. They require exact pane identity and current card guards,
refuse linked/split windows and non-latest sizing policies, and expire after at
most 300 requested seconds plus an in-flight command's cleanup delay. At most
four clients are retained. Lease expiry, release and detected pane replacement
detach the client without killing the harness. Leases do not imply exclusive
control of the shared grid or restrict another owner's tmux access.

Local CLI file commands use a separate bounded catalog and the existing
workspace-relative descriptor traversal checks. Explicit reads return bounded
base64 chunks; exports create only a user-named new file, with mode 0600 and
no overwrite. Markdown saves compare the listed file version before opening
for write, share durable mutation receipts, and report unknown on possible
partial writes. Removing a reference never deletes its file; other views or
later output may rediscover it. Existing bridge file routes and formats remain
unchanged. CLI file content is not stored in receipts.

Settings mutations accept only typed, allowlisted keys. Launcher configuration
can select executables and permission-bypass arguments for future starts; it
does not confine the configured program. Argument-bearing configuration is
returned only by explicit get operations and omitted from mutation receipts.
CLI setting changes refuse an open Settings panel to avoid replacing UI edits.

Structured launches use configured executables and arguments; explicit one-shot argument arrays require unsafe acknowledgement and do not change saved defaults. Recognized
permission-bypass flags, argument overrides saved in Settings, and custom
launchers require `--allow-unsafe-harness`; built-in package-runner fallbacks
require `--allow-download`. These are per-request acknowledgements, not
restrictions on an executable's own behavior, startup files or network access.
Launches require an absolute existing directory and never submit a prompt.

Before a structured launch, move, resize, mode change, input or close the daemon durably records the
request ID, a hash of its parameters and a target or reserved card ID in an
owner-only state directory.
Receipts and the journal lock have mode 0600; symlink paths are refused.
Saved results can include launch directories and geometry, so receipts are private data.
Matching IDs return the recorded result; changed payloads conflict; incomplete
or unreadable receipts are never replayed. The journal holds up to 4096 entries
without automatic pruning. Removing it removes duplicate protection. A timeout
or lost connection after sending a mutation means an unknown outcome: inspect
the request and terminal inventory before taking further action. Unknown may
include a launched process whose card could not be added. No automatic cleanup
kills such a process, and a receipt does not establish ongoing process liveness.

Shortcut preview/apply is Linux-local and separate from bridge operations.
Preview exposes the configuration being reviewed. Apply binds a hash to the
existing file, proposed contents and runtime bindings, plus workspace revision
guards; key/modifier validation excludes injected Lua. It keeps a private backup,
validates reload/configerrors and attempts rollback without overwriting a detected
intervening edit. External writers are not locked, so a final-check race remains.
A lost acknowledgement or failed state save can leave a changed binding and an
unknown receipt; inspect it before choosing another operation.

Structured application lifecycle is owner-client orchestration over existing
local IPC, with private parent-directory validation, socket ownership/type
checks and peer UID checks. It uses the shared durable receipt journal, which is
also available to the GTK-free client. Stop waits for the observed process start
identity to disappear; restart never resends an uncertain shutdown. Startup is
explicit, logs to a new0600 file, and does not imply desktop readiness. No bridge
route or existing IPC contract is changed.

Update checks run explicit background jobs and never install. Installation
requires an unconsumed successful check, exact reviewed version/commit and an
explicit acknowledgement. The worker rechecks the branch, tracked changes and
upstream commit, and merges the immutable commit before invoking the existing
rebuild script. Pinned/detached installs are refused. Queue receipts survive;
job progress does not survive daemon replacement, and failures may leave the
source clone fast-forwarded. Job replies omit credentials and raw process errors.

Audit list/export expose only local receipt metadata, with bounded pages and
revision checks; full results require request inspect. Exports create a new
0600 file and retain partial output on failure. Resource events are finite
polled replacement snapshots with explicit gap/resync markers; they are not an
audit log. Access inspection exposes owner UID/modes, not bridge credentials,
and offers no delegated sandbox or grant/revoke facility.

Moves and resizes require the epoch and opaque revision from a current geometry
read. The daemon validates them on the GTK thread against the current card and
logical output, and refuses an active gesture. Expanded cards cannot be moved
or resized; minimized cards cannot be resized. Bounds adjustments require
`--clamp`. A move can raise a card and a resize can naturally change its VTE grid;
neither command starts a harness or explicitly focuses it. Receipts include
historical geometry and target IDs, and replay never overwrites later edits.

Card mode commands use the same revision and gesture guards. Expanding refuses
another expanded card rather than implicitly changing it. Restore/expand attach
only to an exact existing session name and never execute the saved launcher or
respawn an exited pane. Attachment is asynchronous and can change the cell grid;
a successful mode receipt does not establish attachment or process identity.
No mode command explicitly shows or focuses the overlay. Expansion is transient.

Structured input additionally requires the observed pane identity. It rechecks
card ownership and runtime identity, then uses a synchronous tmux condition and
per-operation marker to send to the exact observed pane. Copy mode, exited and
ambiguous/shared panes are refused. Text travels over stdin as hexadecimal bytes,
not in subprocess arguments, receipt contents or temporary files. Named keys are
allowlisted. Input is code execution as the owner; multiline text can execute
without an appended Enter. Composer checks cannot exclude concurrent GUI/phone
input. Acknowledged delivery is not verified submission or completion. Unknown
outcomes are never replayed. A harmless input marker may remain after refusal.

CLI prompt attachments accept only checked CLI asset IDs, revalidate the file
version, and stage separate 0600 copies under a 0700 directory. The four-file,
16 MiB prompt limit and 512 MiB/1024-request store cap apply. Delivery uses path
references with existing composer and pane guards; native image confirmation
is not implied. Staged copies may remain after a refused submission and are
not pruned automatically. Receipts omit both file contents and prompt text.

Local terminal attachment uses a single-use 0600 socket in the owner-only
runtime directory, peer-UID checks at both ends and a random token handshake.
Streams have a five-second admission window, at most 300 seconds and about
16 MiB of output, bounded frames and read/write deadlines. Read-only JSONL is
the default; raw rendering and interactive input require explicit flags.
Interactive input requires a TTY, is identity-checked and shares the local
preparation lock. It can execute arbitrary owner commands; concurrent GUI or
phone input is still possible. There is no automatic replay after disconnect.
Cleanup detaches only this client, never the harness, and takes no grid lease.

Terminal restart/resume reuse exact-session close guards, then launch into a
new reserved identity under one receipt. The saved command/workspace and widget
identity are rechecked before destruction. Unsafe acknowledgement covers that
saved command, including its potential downloads. Resume appends only a validated
explicit native selector to a supported direct executable; it never guesses the
latest conversation. A failure after close is partial/unknown and never replayed.
Forget only removes the card under geometry/preparation guards and never kills
or launches a session, including when the old session is missing.

Structured close requires the current card epoch/revision and live pane identity.
The worker serializes against pending preparation; GTK rechecks the exact card
and widget before canceling attachment and removing it. Tmux destruction uses an
exact session ID behind checks of session/pane IDs, PIDs, name, single unlinked
window/pane and a random per-operation session marker. A second process-identity
probe follows marker installation, and a restarted server cannot inherit the
marker. There is no prefix matching or name-based cleanup fallback. Missing
panes, foreign names, active geometry gestures and ambiguous/shared layouts are refused. A harmless marker
may remain after refusal. Owner-controlled hooks and direct tmux commands are
outside these guards; this is not a same-user sandbox.

Close interrupts work. Card removal and tmux destruction are not atomic: an
unknown outcome can leave a running session without its card. Inspect the
original request receipt before recovery; never retry under a new ID or kill a
replacement by name. Success confirms session destruction and saved card
removal, not the exit of every descendant process. Historical close receipts
never execute again against a recreated session.

## Transport and identity

Port 8759 accepts TLS 1.2/1.3 HTTPS and WSS only, on LAN, Ethernet, or Tailscale.
There is no HTTP fallback. Tailscale is optional. The bridge creates a persistent
self-signed certificate; Android trusts its SHA-256 certificate fingerprint only
after scanning the desktop QR (or pasting the invitation through a trusted
channel). Discovery and IP addresses never establish trust. A changed certificate
requires a fresh, physically verified invitation. HTTP redirects are disabled.

Wi-Fi discovery intentionally discloses the machine name and service address.
The unauthenticated HTTPS ping returns network interface addresses. Neither
endpoint grants terminal access. Android requests detailed metadata only once
it has the desktop's trusted certificate pin.

## Pairing and access

1. Desktop Settings → Connections → Add a device → Pair a phone (or Share this
   PC, for another PC). The page checks the bridge, firewall and network, then
   shows a compact QR (phones only) and a copyable link, both
   `superdesktop://pair?data=<base64url invitation JSON>`.
2. Scan with a camera that supports custom-scheme links and tap Open, or use the
   Android app's Settings → Connections → Add connection, or paste the
   invitation. External links require explicit confirmation and never
   automatically approve a device. Manual address selection can override the
   invitation's LAN route without changing its pin.
3. Android requests approval using the QR's random 192-bit, single-use secret.
   Invitations expire after 300 seconds. Approval requests expire after 120 seconds.
4. Compare the code both devices show and approve in the desktop's connection
   request panel. It opens at once over a visible overlay; otherwise a
   notification with constant text opens it when clicked. Names, device types
   and installation IDs are untrusted labels.
5. The phone receives a separate random 192-bit bearer credential, valid for 90 days.

Desktop state stores SHA-256 credential hashes, not bearer credentials. Android
stores credentials and pins in Keystore-backed encrypted preferences; backups and
preference device transfer are disabled. Old HTTP-era credentials are invalidated
on upgrade and phones must pair again. Certificates persist across restarts.

Desktop approval, invitations, device listing, the rejected-device list and
revocation are available only over an owner-only Unix socket inside a 0700 state
directory. Network localhost
has no authentication bypass. Requests with browser Origin/Sec-Fetch-Site headers
are rejected. Revoke access disconnects the device's active sockets and invalidates
its credential; removing a connection on Android alone does not revoke it.
The desktop's active/registered counter counts distinct devices, not sockets.
Active means an open authenticated connection or authenticated activity within
the last 60 seconds. Expired/revoked devices are never counted active; registered
devices remain visible while the bridge is stopped.

**Reject** also blocks. The bridge remembers the rejected device in its private
state — by the 32-hex installation ID a SUPER DESKTOP PC sends as `deviceId`,
otherwise by name and source address — and answers its later pairing requests
with `403 pairing_blocked` before any desktop prompt and without consuming the
invitation (the invitation is still checked first). This is a nuisance filter,
not an authorization boundary: every value it matches is reported by the device,
so a device that changes them can ask again, and still needs a fresh invitation
and explicit approval. The owner removes entries in Settings → Connections →
Rejected devices (owner-only `GET /api/v1/pair/rejected`, `POST
/api/v1/pair/rejected/remove`); the list is shown from saved state while the
bridge is stopped.

The additive `/api/v1/desktop/capabilities`, `/api/v1/desktop/workspace`,
`/api/v1/desktop/events`, `/api/v1/desktop/commands` and
`/api/v1/desktop/terminals/<card-id>/attach` endpoints require paired-device
authentication and follow the same origin rejection, expiry and revocation
rules. Authorization runs before the method check, so an unpaired caller learns
nothing about a route's shape. The read-only snapshot capability exposes
owned terminal geometry, ordering, folders and cached titles; it excludes notes,
launch commands, local OS settings and credentials. Snapshots come from the
daemon's local in-memory model over Unix IPC, not from a peer it may later be
viewing. Export is capped at 256 cards and 1 MiB of IPC data. Events reuse bridge
connection bounds, write deadlines, stream lifetime and live revocation, are
limited to 4 subscriptions per credential and 16 per bridge (refused with
`subscription_limit` before the upgrade), and never buffer more than four events
per subscriber: a subscriber that falls behind is told to `resync` instead. The
daemon's change feed (`desktop-watch`) is served only on the owner-only Unix
socket, carries no workspace data, and is limited to four readers.

The attach stream carries the bytes of one owned `sd_term_*` session in both
directions. Binary frames from an authenticated viewer are raw terminal input:
the bridge writes them into that session's PTY behind the same per-session
input guard that serializes phone keystrokes and phone attachment prompts. A
busy guard or a PTY that cannot accept the bytes drops them; they are never
queued for a later write. Text frames remain control-only (`grid`). A card id
is resolved against the daemon's own workspace snapshot, so an unowned or
unrelated tmux session is not addressable. Attachments are limited to 8 per
credential and 16 per bridge, are refused with a stable code before the
WebSocket upgrade, are torn down when the credential is revoked or expires,
and end after 30 minutes. The host attaches its own tmux client at the grid it
already owns, which is what prevents a viewer from resizing host panes, and
dropping the stream reaps exactly that client.

The command route is the only remote mutation endpoint, and it accepts one typed
envelope per request: a card id that exists in the daemon's own workspace, a
request id, the daemon epoch the viewer saw, the card revision it based the
change on, and geometry within fixed bounds. Nothing accepts a shell command, a
tmux target, an environment variable, a file path or free-form text; unknown
fields and unknown command variants are refused. The bridge validates shape and
bounds before any owner IPC, and the daemon re-checks epoch, revision and bounds
before it applies anything through the card's own local actions, so a stale
viewer is refused with the daemon's current geometry instead of overwriting a
concurrent edit. Request ids are deduplicated per credential inside one epoch
(16 per device, 256 overall, dropped on an epoch change); a request whose owner
never answered is remembered as uncertain and its retry is refused rather than
applied twice. `workspace-layout-v1` is advertised because every command variant
— `setLayout`, `setExpanded`, `closeTerminal`, `createTerminal` and `setWorkspace`
— has a handler; an unknown variant is refused with `unsupported_command`.

`setExpanded` is presentation only: it is the same expand/collapse the host's own
double-click performs, it writes no saved geometry, and it leaves the host's
layer-shell keyboard mode alone, so a viewer can look into a card without taking
that machine's keyboard. The buttons that send these commands are the host's own
card and bar widgets rendered by the viewer, so a remote console offers exactly
the controls a local one does and nothing more.

A create is the one command that makes something new, so it is bounded by the
host's own snapshot: `agentType` must be one of the harnesses that host lists as
visible, and `workspace` must be one of the folders that host published (`folders`
in the snapshot: the effective one first, then the ones it has used before, capped
at 16). `setWorkspace` — the remote folder picker — is bounded by that same list and
by the workspace revision, so a viewer can move that machine to a folder it already
offered and nothing else, and two viewers cannot silently overwrite each other's
choice. The host then
builds the card through the same path a local launch uses, so the executable, the
sandbox flags, the tmux session name and the card geometry are all decided on the
host, and a card is reported only when its session is alive. A refused create
creates nothing. The host is not forced to show its overlay, and no peer can
choose a command, a flag or a path. Security protocol v3 and existing Android
credentials are unchanged.

## Remote file editor

The remote file editor routes (`POST /api/v1/fs/{tree,search,read,write,mkdir,rename,delete,stat}`)
require certificate-pinned TLS and an approved device's bearer credential,
reject browser `Origin` and `Sec-Fetch-Site` headers, and re-check device
revocation on every call.

Every operation takes a workspace `root` which is expanded, canonicalized, and
checked against SUPER DESKTOP's known workspace roots (the active workspace,
recent/used directories, and active card workspaces, or a subdirectory inside one).
`/`, `$HOME`, system prefixes (`/etc`, `/proc`, `/sys`, `/dev`, `/boot`, `/run`,
`/usr`, `/bin`, `/sbin`, `/lib`, `/lib64`, `/var`, `/root`), and sensitive home
subdirectories (`.ssh`, `.gnupg`, `.aws`, `.kube`, `.docker`, `.pki`,
`.password-store`, `.config/super-desktop`, `.config/android-signing`,
`.config/gcloud`, `.config/gh`, `.local/share/Trash`, `.local/share/keyrings`,
`.local/state/super-desktop`) are always refused (`403 root_not_allowed`).

Relative paths are resolved component by component using `openat(..., O_NOFOLLOW | O_CLOEXEC)`
so symlinks and `..` cannot escape `root`, and hard-linked regular files
(`nlink != 1`) are refused. Reads and writes are capped at `2 MiB` UTF-8 text;
atomic writes preserve `0o0777` mode bits (stripping setuid, setgid, and sticky
bits) and verify `expectedRevision` to reject stale overwrites with `409`;
renames use atomic `renameat2(RENAME_NOREPLACE)`; deletes move items to
FreeDesktop Trash by default (with bounded iterative permanent deletion capped
at depth `32` and `10,000` entries); and directory scans (`10,000` entries)
and content searches (`ripgrep` with `--no-config` and `RIPGREP_CONFIG_PATH`
cleared, `64 KiB` line bounds, `4 s` timeout) are strictly bounded.

## Connecting to another PC

A PC that opens another PC's workspace is a client of that PC's bridge, exactly
like a phone: it pairs with a single-use link and explicit approval on the host,
and receives a bearer credential for that host only, valid for 90 days. Pairing
is never reciprocal: approving A on B lets A open B, not B open A. The viewer
keeps each approved PC — machine ID, label, address, certificate pin, credential
and expiry — in `~/.local/state/super-desktop/peers.json`, 0600 inside a 0700
directory, written atomically under a lock; a symlinked registry is refused and a
corrupt one is preserved rather than overwritten. `peer-list` and the settings
pages never show a credential.

Every viewer request uses the pinned certificate over HTTPS/WSS with no
environment proxies, no redirects, no cookies and no plaintext fallback. A
changed certificate or machine ID is refused (`peer_identity_changed`) and needs
a new link. The viewer never replays a command after an ambiguous failure, and
releases every stream when its overlay is hidden or another PC is selected.
Revoking the viewer on the host (Settings → Connections → PCs) ends its
attachments and event subscriptions within a second; `super-desktop peer-forget`
on the viewer only deletes the local record, so revoke on the host to withdraw
access. A host serves only its own daemon's workspace, never one it is viewing,
so A viewing B while B views C gives A nothing of C.

## Resource bounds

### Private web previews

Paired devices can create a temporary tunnel to one HTTP loopback service on
the PC. Only `localhost`, `127.0.0.1`, `0.0.0.0` (mapped to loopback), `::1` and
`::` (mapped to IPv6 loopback) are accepted, on ports 1024–65535 except the
bridge's own port. Targets are parsed once and never resolved through DNS.
Sessions belong to their creating credential, expire after 30 minutes, and
close on deletion, device revocation or bridge exit. Limits are four sessions
and six tunnels per device, 16 sessions and 24 tunnels globally; existing
network admission limits also apply. Each tunnel carries bounded 16 KiB binary
WebSocket messages with socket backpressure. SD opens no additional PC listener.

Android renders a preview in a WebView with a fresh random localhost origin.
Its phone-loopback proxy checks the exact Host, a private HttpOnly cookie and
browser origin/fetch metadata before opening a tunnel. The proxy removes its
authorization cookie; SD's bearer token and certificate pin stay in native
networking. File/content access, native JavaScript interfaces, popups and
third-party cookies are disabled. Closing or backgrounding the preview destroys
the view and closes its local sockets. Preview access carries the authority
exposed by the selected local service; it is separate from workspace-bounded
file previews.

### Referenced files

File listing/registration, content downloads and PDF page previews require the
same paired-device authentication as terminal access. Asset IDs are not bearer
capabilities. The service serves only registered, supported regular files within
the recorded terminal workspace: no arbitrary-path GET, hidden components,
symlinks, hard links, special files, HTML/SVG, URL fetching or directory scans.
Descriptor-relative opens prevent symlink-swap escapes, and metadata/version
checks reject replaced or changed files. Limits are 16 MiB per file, 512 KiB for
text, 64 references per terminal, 64 terminal catalogs and four jobs per process.
Revocation is checked during chunked content writes. Exported copies cannot be
revoked. PDF rasterization requires a no-network bubblewrap sandbox with CPU,
memory, output and wall-clock bounds; it never falls back to unsandboxed parsing.

64 simultaneous network connections; 12 per source IP; 5-second total initial
TLS/request deadline enforced by a socket reaper; 16 KiB headers and normal bodies;
16 KiB inbound WebSocket frames; 125-byte control frames. A command document is
capped at 8 KiB and its deduplication cache at 16 answers per credential and 256
overall. Two authenticated phone upload routes alone accept larger JSON bodies:
image prompts up to 3 MiB within 30 seconds, and attachment prompts (images and
files) up to about 21.4 MiB within 180 seconds; both share four concurrent jobs
with file previews. Authorization and origin checks happen before accepting the
larger body, and chunked bodies are refused. Images are validated, capped and
re-encoded from their pixels; files are stored as sent. Everything is staged
privately (0700 folders, 0600 files) outside every workspace under names the PC
rebuilds; no client-selected file paths or overwrites. A request ID can be
submitted once, even across restarts, and a full upload folder refuses new
uploads rather than deleting old ones.
Pairing is invitation-
gated and limited to eight pending/recent requests and one per source per 120 seconds.
At most 64 paired devices and 256 rejected devices (the oldest rejection is
dropped first). These bounds mitigate abuse, not volumetric network DoS.

## Trust boundary and recovery

Other programs running as the same desktop user (and root) remain trusted. A
compromised desktop, unlocked/compromised phone, maliciously replaced QR, or stolen
credential is outside transport protection. Avoid Internet port forwarding;
use your firewall to constrain reachability to networks/devices you intend.

State lives in `~/.local/state/omarchy/harness-bridge/`. Keep `tls-identity.json`
private (0600). Loss/replacement requires pairing again. The optional
`SUPER_DESKTOP_BRIDGE_STATE_DIR` isolates state for tests or separate instances.

## Telegram bot (optional, bring-your-own-bot)

When enabled in **Settings → Telegram**, SUPER DESKTOP runs a detached
`super-desktop telegram-bot` worker that connects outbound over HTTPS directly
to `api.telegram.org` using the user's own `@BotFather` bot token:

- **Zero developer relay**: no central server exists in the path; the user's PC
  is the only client polling Telegram. When disabled or unconfigured, no worker
  process runs and no network requests occur.
- **Private credential storage**: `config.json` and `runtime.json` under
  `${XDG_STATE_HOME:-$HOME/.local/state}/super-desktop/telegram/` require an
  owner-only directory (`0700`) and owner-only regular files (`0600`), refusing
  symlinks, loose permissions, or oversized/corrupt files. Bot tokens are masked
  out of error messages and worker status.
- **Desktop-approved single-owner pairing**: pairing uses a single-use 192-bit
  deep-link secret (300 s expiry) followed by an explicit desktop **Approve /
  Reject** confirmation with a 6-digit comparison code (180 s expiry). Only the
  approved numeric `user_id` is authorized; strangers are silently ignored, and
  access can be revoked immediately from Settings.
- **Private 2-member Forum Topics**: `/linkforum` validates that the target
  supergroup has Topics enabled, has no public `@username`, the bot has
  `can_manage_topics`, and the member count is `<= 2` (owner + bot only),
  refusing larger or public groups. Linked forums are periodically re-audited
  and automatically unlinked if privacy invariants fail or on re-pair.
- **Granular permissions & stale-update guard**: notifications and secret
  redaction start enabled; terminal screen capture, harness prompts, control
  keys, shell input, card launch, card close, and file attachments start
  disabled. Card titles, last prompts, ANSI terminal streams, and reference
  links are redacted when `redact_secrets` is enabled. Updates older than 120
  seconds (or predating worker startup) are dropped on reconnect so queued
  commands do not execute unexpectedly after a reboot or outage.
- **Telegram Mini Web App (`super-desktop telegram-bot`)**: when enabled, the
  loopback HTTP/WS server binds `127.0.0.1` only, validates Telegram WebApp
  HMAC-SHA256 `initData` with strict 3600 s hard TTL and `paired_at` binding,
  issues random bearer tokens for `/api/*` and single-use 15-second
  `/api/ws-ticket` WebSocket tickets, enforces per-response CSP nonces, checks
  permissions and `Origin`/`Sec-Fetch-Site` before reading upload bodies or
  upgrading sockets, and invalidates sessions immediately on disable or owner
  revocation.
- **Telegram cloud visibility**: Telegram Bot API does not support secret-chat
  end-to-end encryption. Messages, screenshots/captures, and attachments sent
  through the bot traverse and are stored by Telegram's servers. Best-effort
  secret redaction masks common API keys, tokens, PEM private keys, and `.env`
  secret assignments, but is not a security boundary against arbitrary secrets
  printed in a terminal.

## Agent plugins (`sd-qml-host`)

Plugin folders under `~/.config/super-desktop/plugins/<id>/` require explicit
owner approval before loading or starting QML surfaces. Plugin IDs accept only
lowercase ASCII letters, digits, and internal hyphens (`[a-z0-9][a-z0-9-]*`),
and manifest paths and icon sources refuse path traversal and external
directories via symlink checks. `sd-qml-host` runs offscreen
with resource bounds, QML local file/network read restrictions (`QML_XHR` and
local filesystem reads disabled), `O_NOFOLLOW`/`0700` state/temp directories,
bounded HTTP fetch response sizes, explicit LLM host/consent enforcement, and
owned `sd_term_*` session scoping for any PTY operations.

## Desktop UI, editor & local files

State directories and temporary writes use owner-only (`0700` / `0600`)
`O_NOFOLLOW | O_CLOEXEC` exclusive creates without falling back to shared `/tmp`
directories. Text/image previews and Markdown views enforce size bounds and
non-blocking regular-file checks, reject XML `<!DOCTYPE`/`<!ENTITY` payloads in
SVG image previews, restrict links to validated `http://`/`https://` authorities,
sanitize Omarchy hex colors and font names before CSS generation, escape Pango
markup in desktop notifications, validate Hyprland shortcut combinations and Git
refs against injection, and isolate daemon/bridge logs and process signals to
the current user (`uid`).

## Verification

`cargo test --bin super-desktop`

`cargo build --bin super-desktop && python tests/bridge_security_smoke.py target/debug/super-desktop`

`python3 tests/desktop_terminal_smoke.py target/debug/super-desktop`

The smoke tests use temporary state, an ephemeral port and a private tmux server,
verify TLS rejection, authentication, invitation consumption, desktop-only
approval, live revocation (including mid-stream), oversized requests, malformed
headers, card ownership and that a refused attachment never reaches a session.
They never approve production phones or touch production sessions.
Android has unit tests and an optional `BridgeSecurityInstrumentation` real-device
test (public `host`, `port`, `pin` arguments); it writes no pairing credentials.

This is implementation hardening and regression coverage, not an independent
security certification or penetration test.
