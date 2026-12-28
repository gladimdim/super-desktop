use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, OnceLock};

/// User-selectable scale for the full-width top dock. Large deliberately
/// matches the toolbar's original control sizing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TopBarSize {
    Small,
    Medium,
    Large,
}

impl Default for TopBarSize {
    fn default() -> Self {
        Self::Large
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolbarEdge {
    #[default]
    Top,
    Bottom,
    Left,
    Right,
}

impl ToolbarEdge {
    pub const ALL: [Self; 4] = [Self::Top, Self::Bottom, Self::Left, Self::Right];

    pub fn label(self) -> &'static str {
        match self {
            Self::Top => "Top",
            Self::Bottom => "Bottom",
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }

    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalFontWeight {
    #[default]
    Regular,
    Medium,
    Semibold,
    Bold,
}

impl TerminalFontWeight {
    pub const ALL: [Self; 4] = [Self::Regular, Self::Medium, Self::Semibold, Self::Bold];

    pub fn label(self) -> &'static str {
        match self {
            Self::Regular => "Regular",
            Self::Medium => "Medium",
            Self::Semibold => "Semibold",
            Self::Bold => "Bold",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalHintStyle {
    #[default]
    Slight,
    Medium,
    Full,
    None,
    System,
}

impl TerminalHintStyle {
    pub const ALL: [Self; 5] = [Self::Slight, Self::Medium, Self::Full, Self::None, Self::System];

    pub fn label(self) -> &'static str {
        match self {
            Self::Slight => "Slight",
            Self::Medium => "Medium",
            Self::Full => "Full",
            Self::None => "None",
            Self::System => "System",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalAntialias {
    #[default]
    Gray,
    SubpixelRgb,
    SubpixelBgr,
    SubpixelVrgb,
    SubpixelVbgr,
    System,
}

impl TerminalAntialias {
    #[allow(dead_code)]
    pub const ALL: [Self; 6] = [
        Self::Gray,
        Self::SubpixelRgb,
        Self::SubpixelBgr,
        Self::SubpixelVrgb,
        Self::SubpixelVbgr,
        Self::System,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Gray => "Grayscale",
            Self::SubpixelRgb => "Subpixel RGB",
            Self::SubpixelBgr => "Subpixel BGR",
            Self::SubpixelVrgb => "Subpixel VRGB",
            Self::SubpixelVbgr => "Subpixel VBGR",
            Self::System => "System",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalContrast {
    #[default]
    Crisp,
    SoftOled,
    LowGlareWarm,
}

impl TerminalContrast {
    pub const ALL: [Self; 3] = [Self::Crisp, Self::SoftOled, Self::LowGlareWarm];

    pub fn label(self) -> &'static str {
        match self {
            Self::Crisp => "Crisp 100%",
            Self::SoftOled => "Soft OLED",
            Self::LowGlareWarm => "Warm",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalCursorShape {
    #[default]
    Block,
    Ibeam,
    Underline,
}

impl TerminalCursorShape {
    pub const ALL: [Self; 3] = [Self::Block, Self::Ibeam, Self::Underline];

    pub fn label(self) -> &'static str {
        match self {
            Self::Block => "Block",
            Self::Ibeam => "I-Beam",
            Self::Underline => "Underline",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TerminalCursorBlink {
    #[default]
    System,
    Off,
    On,
}

impl TerminalCursorBlink {
    pub const ALL: [Self; 3] = [Self::System, Self::Off, Self::On];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Off => "Off",
            Self::On => "On",
        }
    }
}

fn default_terminal_font_size() -> f64 {
    10.0
}

fn default_cell_scale() -> f64 {
    1.0
}

fn default_terminal_padding_px() -> u8 {
    2
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalFontConfig {
    pub font_family: Option<String>,
    pub fallback_font_family: Option<String>,
    #[serde(default = "default_terminal_font_size")]
    pub font_size: f64,
    pub expanded_font_size: Option<f64>,
    pub font_weight: TerminalFontWeight,
    pub weight_variation: Option<u16>,
    pub hint_style: TerminalHintStyle,
    pub antialias: TerminalAntialias,
    #[serde(default = "default_true")]
    pub hint_metrics: bool,
    pub contrast: TerminalContrast,
    pub cursor_shape: TerminalCursorShape,
    pub cursor_blink: TerminalCursorBlink,
    #[serde(default = "default_terminal_padding_px")]
    pub padding_px: u8,
    #[serde(default = "default_cell_scale")]
    pub cell_height_scale: f64,
    #[serde(default = "default_cell_scale")]
    pub cell_width_scale: f64,
    #[serde(default = "default_true")]
    pub enable_shaping: bool,
    pub bold_is_bright: bool,
}

impl Default for TerminalFontConfig {
    fn default() -> Self {
        Self {
            font_family: None,
            fallback_font_family: None,
            font_size: default_terminal_font_size(),
            expanded_font_size: None,
            font_weight: TerminalFontWeight::Regular,
            weight_variation: None,
            hint_style: TerminalHintStyle::Slight,
            antialias: TerminalAntialias::Gray,
            hint_metrics: true,
            contrast: TerminalContrast::Crisp,
            cursor_shape: TerminalCursorShape::Block,
            cursor_blink: TerminalCursorBlink::System,
            padding_px: default_terminal_padding_px(),
            cell_height_scale: default_cell_scale(),
            cell_width_scale: default_cell_scale(),
            enable_shaping: true,
            bold_is_bright: false,
        }
    }
}

impl TerminalFontConfig {
    pub fn normalized(&self) -> Self {
        let clamp_finite = |value: f64, min: f64, max: f64, fallback: f64| -> f64 {
            if value.is_finite() {
                value.clamp(min, max)
            } else {
                fallback
            }
        };
        Self {
            font_family: self
                .font_family
                .as_deref()
                .and_then(crate::theme::sanitize_font_family),
            fallback_font_family: self
                .fallback_font_family
                .as_deref()
                .and_then(crate::theme::sanitize_font_family),
            font_size: (clamp_finite(self.font_size, 6.0, 32.0, 10.0) * 10.0).round() / 10.0,
            expanded_font_size: self
                .expanded_font_size
                .filter(|v| v.is_finite())
                .map(|v| (v.clamp(6.0, 32.0) * 10.0).round() / 10.0),
            font_weight: self.font_weight,
            weight_variation: self.weight_variation.map(|w| w.clamp(300, 700)),
            hint_style: self.hint_style,
            antialias: self.antialias,
            hint_metrics: self.hint_metrics,
            contrast: self.contrast,
            cursor_shape: self.cursor_shape,
            cursor_blink: self.cursor_blink,
            padding_px: self.padding_px.min(24),
            cell_height_scale: (clamp_finite(self.cell_height_scale, 1.0, 1.5, 1.0) * 100.0).round() / 100.0,
            cell_width_scale: (clamp_finite(self.cell_width_scale, 0.85, 1.3, 1.0) * 100.0).round() / 100.0,
            enable_shaping: self.enable_shaping,
            bold_is_bright: self.bold_is_bright,
        }
    }

    pub fn is_system_rendering(&self) -> bool {
        matches!(self.hint_style, TerminalHintStyle::System)
            && matches!(self.antialias, TerminalAntialias::System)
    }

    pub fn crisp_4k(&self) -> Self {
        Self {
            hint_style: TerminalHintStyle::Slight,
            antialias: TerminalAntialias::Gray,
            hint_metrics: true,
            enable_shaping: true,
            ..self.clone()
        }
    }

    pub fn qd_oled(&self) -> Self {
        Self {
            hint_style: TerminalHintStyle::Slight,
            antialias: TerminalAntialias::Gray,
            hint_metrics: true,
            enable_shaping: true,
            contrast: TerminalContrast::SoftOled,
            font_weight: TerminalFontWeight::Medium,
            cursor_blink: TerminalCursorBlink::Off,
            ..self.clone()
        }
    }

    pub fn ips_lcd(&self) -> Self {
        Self {
            hint_style: TerminalHintStyle::Slight,
            antialias: TerminalAntialias::SubpixelRgb,
            hint_metrics: true,
            enable_shaping: true,
            contrast: TerminalContrast::Crisp,
            ..self.clone()
        }
    }

    pub fn retina_4k(&self) -> Self {
        Self {
            hint_style: TerminalHintStyle::None,
            antialias: TerminalAntialias::Gray,
            hint_metrics: false,
            enable_shaping: true,
            contrast: TerminalContrast::Crisp,
            ..self.clone()
        }
    }

    pub fn sharp_grid(&self) -> Self {
        Self {
            hint_style: TerminalHintStyle::Full,
            antialias: TerminalAntialias::Gray,
            hint_metrics: true,
            enable_shaping: true,
            ..self.clone()
        }
    }

    #[allow(dead_code)]
    pub fn lcd_subpixel(&self) -> Self {
        Self {
            hint_style: TerminalHintStyle::Slight,
            antialias: TerminalAntialias::SubpixelRgb,
            hint_metrics: true,
            enable_shaping: true,
            ..self.clone()
        }
    }

    #[allow(dead_code)]
    pub fn smooth_retina(&self) -> Self {
        self.retina_4k()
    }

    pub fn system_default(&self) -> Self {
        Self {
            hint_style: TerminalHintStyle::System,
            antialias: TerminalAntialias::System,
            hint_metrics: true,
            enable_shaping: true,
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoteData {
    pub id: String,
    pub text: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub color: String,
    pub updated_at: f64,
    /// Group color tag: 0 = none, 1..=8 = palette index (see crate::tag).
    #[serde(default)]
    pub tag: u8,
}

fn default_term_width() -> i32 {
    380
}

fn default_term_height() -> i32 {
    240
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalData {
    pub id: String,
    pub session_name: String,
    pub agent_type: String,
    pub command: String,
    pub x: i32,
    pub y: i32,
    #[serde(default = "default_term_width")]
    pub width: i32,
    #[serde(default = "default_term_height")]
    pub height: i32,
    #[serde(default = "default_term_width")]
    pub restored_width: i32,
    #[serde(default = "default_term_height")]
    pub restored_height: i32,
    #[serde(default)]
    pub iconified: bool,
    /// Where the 128×128 icon form sits, kept separate from `x`/`y` (the
    /// expanded card position) so minimizing returns the card to its own
    /// remembered spot and restoring returns it to the card position.
    /// `None` = the icon was never moved yet → fall back to `x`/`y`.
    #[serde(default)]
    pub icon_x: Option<i32>,
    #[serde(default)]
    pub icon_y: Option<i32>,
    pub created_at: f64,
    /// Group color tag: 0 = none, 1..=8 = palette index (see crate::tag).
    #[serde(default)]
    pub tag: u8,
    /// Persisted agent-side session id (e.g. opencode `ses_...`).
    /// Used on reboot to resume THIS card's conversation with
    /// `opencode --session <id>` instead of `--continue` (which would make
    /// every card share the single latest session for the cwd).
    #[serde(default)]
    pub agent_session_id: Option<String>,
    /// Working directory this card's harness was launched in, captured from
    /// the top bar's workspace field at creation time.
    ///
    /// Stored per card, not read from the field at resume time, because every
    /// harness scopes its own resume/history lookup to the cwd (`claude
    /// --continue`, `opencode --continue`, `codex resume --last`, reasonix
    /// sessions): a card restored after a daemon restart must come back in the
    /// directory it was working in, whatever the field says by then.
    ///
    /// `None` = a card created before this field existed → the app-wide
    /// folder, i.e. the pre-existing behaviour.
    #[serde(default)]
    pub workspace_dir: Option<String>,
    /// Per-terminal opt-in override for Code Graph MCP (`None` = use project Auto-ON).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_graph_opt_in: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppState {
    pub notes: Vec<NoteData>,
    pub terminals: Vec<TerminalData>,
    #[serde(default)]
    pub custom_harnesses: Vec<crate::custom_harness::CustomHarness>,
    /// Starting parameters saved for built-in harnesses, by harness key. A
    /// key without an entry starts with its built-in defaults; an empty list
    /// starts it with none (see `launch_args`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub harness_args: std::collections::BTreeMap<String, Vec<String>>,
    /// Terminal card IDs, back to front. Missing legacy entries are appended
    /// in creation order; notes retain their existing independent stacking.
    #[serde(default)]
    pub terminal_order: Vec<String>,
    /// Harness keys (see `tmux::HARNESS_KEYS`) the user wants as launch
    /// buttons in the overlay's top bar, chosen in the ⚙ Settings panel.
    ///
    /// `None` = never configured → every built-in harness detected on this
    /// machine and every available custom launcher is shown. Older state files
    /// (written before this field existed) deserialize to.
    #[serde(default)]
    pub visible_harnesses: Option<Vec<String>>,
    /// Key combination that shows/hides the overlay, in Hyprland's spelling
    /// ("SUPER + SHIFT + K"), recorded in the ⚙ Settings panel.
    ///
    /// `None` = never changed → `crate::shortcut::DEFAULT_COMBO`, which is also
    /// what older state files (written before this field existed) deserialize
    /// to. The binding Hyprland actually acts on lives in
    /// `~/.config/hypr/bindings.lua`; this is the copy the UI reads.
    #[serde(default)]
    pub toggle_shortcut: Option<String>,
    /// Directory new harness sessions start in — the top bar's workspace
    /// field. `None` = never set → the home directory.
    ///
    /// On a machine with `$HOME` as the default, every harness is started at
    /// `~`, and `~` is an ancestor of every project below it: Reasonix's
    /// workspace write lease keys on the process cwd, so a `~`-rooted session
    /// collides with every project session. Pointing this at the project
    /// folder is what keeps parallel harnesses from blocking each other.
    #[serde(default)]
    pub workspace_dir: Option<String>,
    /// Folders used before, newest first — the combobox history under the
    /// field. Capped at [`RECENT_DIRS_MAX`] and deduplicated by
    /// [`push_recent_dir`].
    #[serde(default)]
    pub recent_dirs: Vec<String>,
    /// Every folder ever used for a harness, newest first. Unlike
    /// `recent_dirs`, this is not the visible dropdown: it is the persistent
    /// search index used when the user types any part of a folder name.
    #[serde(default)]
    pub used_dirs: Vec<String>,
    /// Scale of the full-width top dock. Missing in older state files means
    /// Large, preserving the size those users already had.
    #[serde(default)]
    pub top_bar_size: TopBarSize,
    #[serde(default)]
    pub toolbar_edge: ToolbarEdge,
    /// Prevent suspend while external power is connected. Off by default.
    #[serde(default)]
    pub sleep_lock_on_ac: bool,
    /// Start the daemon at login on this PC (Settings → System launch). Off
    /// by default; when on, owns one systemd user unit, see `boot_autostart`.
    #[serde(default)]
    pub boot_autostart: bool,
    /// The top bar's ✎ SD Editor button is turned off (Settings → SD
    /// Editor). Shown by default.
    #[serde(default)]
    pub editor_button_hidden: bool,
    /// The top bar's Local AI monitor widget is turned off (Settings → Local AI).
    /// Shown by default when a local server is detected (or always when auto-hide is off).
    #[serde(default)]
    pub local_ai_widget_hidden: bool,
    /// Automatically hide the Local AI toolbar widget when no local AI server
    /// is running. Enabled by default.
    #[serde(default = "default_true")]
    pub local_ai_auto_hide: bool,
    /// Optional extra `http(s)://host:port` endpoints to probe for local AI
    /// servers in addition to auto-discovery.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_ai_endpoints: Vec<String>,
    /// Retired harness keys already swapped for their successor in
    /// `visible_harnesses` (see `retire_harnesses`), so a user who turns the
    /// retired one back on keeps it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retired_harness_swaps: Vec<String>,
    /// Label colour (a `crate::tag` index) per project folder: new cards in a
    /// folder take its colour, and a colour picked on a card becomes it. See
    /// `crate::folder_colors`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub folder_tags: std::collections::BTreeMap<String, u8>,
    /// Where the user last dragged the ⚙ Settings card (its top-left), or
    /// `None` for centered. Kept on screen whatever the display is now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_panel_pos: Option<(i32, i32)>,
    /// The size the user last dragged the ⚙ Settings card to, or `None` for
    /// [`crate::harness_settings::SETTINGS_PANEL_DEFAULT_SIZE`]. Fitted to the
    /// display in use, so a size from a larger screen still opens whole here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_panel_size: Option<(i32, i32)>,
    /// The workspace size, in logical pixels, the cards' places were last
    /// laid out for. When the overlay opens on a display of another size
    /// (another output, or after a restart there) every card is moved to fit
    /// it. `None` in older state files: the next display keeps every card
    /// where it is and brings back only those hanging past an edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_size: Option<(i32, i32)>,
    /// The top bar's launch buttons (harness keys and custom launcher ids),
    /// in the order the user dragged them to. Empty = never rearranged: the
    /// built-in order. Launchers it does not name follow those it does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub launcher_order: Vec<String>,
    /// Plugin toolbar items (`plugin:<id>/<surface>`), in the order the user
    /// dragged them to. Empty = never rearranged: plugin id order. Items it
    /// does not name follow those it does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub toolbar_item_order: Vec<String>,
    /// Whether the welcome tour has been shown. Only a fresh install starts
    /// with `false` (see `fresh_install_state`); a state file from before the
    /// tour existed loads as `true`, so people upgrading never get it.
    #[serde(default = "tour_already_seen")]
    pub welcome_tour_seen: bool,
    #[serde(default)]
    pub terminal_font: TerminalFontConfig,
    #[serde(default)]
    pub terminal_font_per_monitor: bool,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub monitor_terminal_fonts: std::collections::BTreeMap<String, TerminalFontConfig>,
}

fn tour_already_seen() -> bool {
    true
}

fn default_true() -> bool {
    true
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            notes: vec![NoteData {
                id: "welcome_note".to_string(),
                text: format!("✨ Welcome to SUPER DESKTOP (Rust Edition)!\n\n• Shortcut: {} to show / hide (change it in ⚙ Settings).\n• Drag: Grab any header to reposition smoothly!\n• Click 📝 + in the top bar to create a new sticky note.\n• Double-click a terminal card to expand it to 80% inside the overlay.\n• Double-click the header (or 🗕) to collapse it back.\n• ⚙ Settings picks the toggle shortcut and which harnesses show up in the top bar.\n• Built in Rust for maximum 240Hz responsiveness.", crate::shortcut::DEFAULT_COMBO),
                x: 80,
                y: 140,
                width: 300,
                height: 230,
                color: "omarchy".to_string(),
                updated_at: 0.0,
                tag: 0,
            }],
            terminals: Vec::new(),
            custom_harnesses: Vec::new(),
            harness_args: std::collections::BTreeMap::new(),
            terminal_order: Vec::new(),
            visible_harnesses: None,
            toggle_shortcut: None,
            workspace_dir: None,
            recent_dirs: Vec::new(),
            used_dirs: Vec::new(),
            top_bar_size: TopBarSize::Large,
            toolbar_edge: ToolbarEdge::Top,
            sleep_lock_on_ac: false,
            boot_autostart: false,
            editor_button_hidden: false,
            local_ai_widget_hidden: false,
            local_ai_auto_hide: true,
            local_ai_endpoints: Vec::new(),
            retired_harness_swaps: Vec::new(),
            folder_tags: std::collections::BTreeMap::new(),
            settings_panel_pos: None,
            settings_panel_size: None,
            layout_size: None,
            launcher_order: Vec::new(),
            toolbar_item_order: Vec::new(),
            welcome_tour_seen: true,
            terminal_font: TerminalFontConfig::default(),
            terminal_font_per_monitor: false,
            monitor_terminal_fonts: std::collections::BTreeMap::new(),
        }
    }
}

/// The user's home directory, as an absolute path. Never falls back to `/tmp`:
/// tries `$HOME`, then POSIX `getpwuid_r(geteuid())`, then the owner runtime dir.
pub fn home_dir() -> PathBuf {
    get_home_dir().unwrap_or_else(crate::control::runtime_dir)
}

pub fn home_dir_string() -> String {
    home_dir().to_string_lossy().into_owned()
}

/// Shorten `/home/me/GitHub/super-desktop` to `~/GitHub/super-desktop` for
/// display only — never for storage, so the state file stays machine-readable.
pub fn display_dir(path: &str) -> String {
    let home = home_dir_string();
    match path.strip_prefix(&home) {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// How many folders the top bar's ▾ history remembers. It shows
/// [`RECENT_DIRS_VISIBLE`] rows at once and scrolls through the rest.
pub const RECENT_DIRS_MAX: usize = 30;

/// Rows of the ▾ history visible before it scrolls.
pub const RECENT_DIRS_VISIBLE: usize = 8;

/// How many recent folders go to phones, other PCs and plugins
/// (`recentDirectories`, `recent`): the seven every released client has
/// always received, so a longer local history changes nothing on the wire.
pub const RECENT_DIRS_SHARED: usize = 7;

/// The recent folders shared outside this desktop; see [`RECENT_DIRS_SHARED`].
pub fn shared_recent_dirs(state: &AppState) -> &[String] {
    &state.recent_dirs[..state.recent_dirs.len().min(RECENT_DIRS_SHARED)]
}

/// The folder new harness sessions start in: the configured one when it is
/// still a usable directory, otherwise the home directory.
///
/// A stored folder can disappear (deleted checkout, unmounted drive); falling
/// back to `~` keeps `add-term` working instead of failing to create a session.
pub fn effective_workspace_dir(state: &AppState) -> String {
    state
        .workspace_dir
        .as_deref()
        .and_then(clean_dir)
        .unwrap_or_else(home_dir_string)
}

/// `Some(absolute directory)` when `input` names one, else `None`.
///
/// Accepts what a person types: a leading `~`, surrounding spaces, a trailing
/// slash. Symlinks are resolved, so two spellings of the same folder share one
/// combobox entry (and one workspace lease).
pub fn clean_dir(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let expanded = match trimmed {
        "~" => home_dir_string(),
        _ => match trimmed.strip_prefix("~/") {
            Some(rest) => format!("{}/{}", home_dir_string(), rest),
            None => trimmed.to_string(),
        },
    };
    let path = PathBuf::from(&expanded);
    if !path.is_dir() {
        return None;
    }
    Some(
        fs::canonicalize(&path)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned(),
    )
}

/// Record `dir` as the most recently used folder: move it to the front,
/// drop any duplicate, and trim the tail to [`RECENT_DIRS_MAX`].
pub fn push_recent_dir(recent: &mut Vec<String>, dir: &str) {
    recent.retain(|d| d != dir);
    recent.insert(0, dir.to_string());
    recent.truncate(RECENT_DIRS_MAX);
}

/// Remember a folder for future substring autocomplete. This history is kept
/// independently from the ▾ history so an older project remains
/// discoverable after it falls out of the recent list.
pub fn push_used_dir(used: &mut Vec<String>, dir: &str) {
    used.retain(|d| d != dir);
    used.insert(0, dir.to_string());
}

/// Record one workspace in both the short dropdown and the complete search
/// history.
pub fn remember_workspace_dir(state: &mut AppState, dir: &str) {
    push_recent_dir(&mut state.recent_dirs, dir);
    push_used_dir(&mut state.used_dirs, dir);
}

/// Upgrade history written by older versions. Capture every formerly recent,
/// current, or still-open card directory before trimming the history to
/// [`RECENT_DIRS_MAX`], so an update never makes an older workspace undiscoverable.
fn normalize_workspace_history(state: &mut AppState) -> bool {
    let before_recent = state.recent_dirs.clone();
    let before_used = state.used_dirs.clone();
    let mut known = state.recent_dirs.clone();
    if let Some(dir) = state.workspace_dir.clone() {
        known.push(dir);
    }
    known.extend(
        state
            .terminals
            .iter()
            .filter_map(|terminal| terminal.workspace_dir.clone()),
    );
    for dir in known {
        if !state.used_dirs.iter().any(|used| used == &dir) {
            state.used_dirs.push(dir);
        }
    }
    state.recent_dirs.truncate(RECENT_DIRS_MAX);
    state.recent_dirs != before_recent || state.used_dirs != before_used
}

/// Repair missing, duplicate and deleted IDs without moving valid entries.
pub fn normalize_terminal_order(state: &mut AppState) -> bool {
    let before = state.terminal_order.clone();
    let known: std::collections::HashSet<_> = state.terminals.iter().map(|t| t.id.as_str()).collect();
    let mut seen = std::collections::HashSet::new();
    state.terminal_order.retain(|id| known.contains(id.as_str()) && seen.insert(id.clone()));
    for card in &state.terminals {
        if seen.insert(card.id.clone()) { state.terminal_order.push(card.id.clone()); }
    }
    before != state.terminal_order
}

/// What the workspace field's text means: [`clean_dir`] for an absolute or
/// `~` path, plus the two convenient readings of a bare name — relative to the
/// folder in use, then relative to the home directory. So `super-desktop`,
/// `GitHub/super-desktop` and `~/GitHub/super-desktop` all resolve.
///
/// `None` = no such folder anywhere, which the field reports instead of
/// silently keeping the old one.
pub fn resolve_workspace_input(input: &str, current: &str) -> Option<String> {
    if let Some(dir) = clean_dir(input) {
        return Some(dir);
    }
    if input.trim().starts_with('/') {
        return None;
    }
    for base in [current, &home_dir_string()] {
        if let Some(dir) = clean_dir(&format!("{}/{input}", base.trim_end_matches('/'))) {
            return Some(dir);
        }
    }
    None
}

fn get_home_dir() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(home));
    }
    #[cfg(unix)]
    {
        use std::ffi::CStr;
        use std::os::unix::ffi::OsStrExt;
        let uid = unsafe { libc::geteuid() };
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut buf = vec![0u8; 4096];
        let mut res: *mut libc::passwd = std::ptr::null_mut();
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr() as *mut libc::c_char,
                buf.len(),
                &mut res,
            )
        };
        if rc == 0 && !res.is_null() {
            let dir = unsafe { CStr::from_ptr((*res).pw_dir) };
            let bytes = dir.to_bytes();
            if !bytes.is_empty() {
                return Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)));
            }
        }
    }
    None
}

pub fn get_state_path() -> PathBuf {
    let mut path = std::env::var_os("SD_STATE_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            let mut p = home_dir();
            p.push(".config");
            p.push("super-desktop");
            p
        });
    let _ = crate::control::ensure_private_dir(&path);
    path.push("state.json");
    path
}

pub fn load_state() -> AppState {
    let path = get_state_path();
    if path.exists() {
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(mut state) = serde_json::from_str::<AppState>(&content) {
                let changed_history = normalize_workspace_history(&mut state);
                let changed_order = normalize_terminal_order(&mut state);
                let changed_harnesses = retire_harnesses(&mut state, |key| {
                    crate::tmux::detect_harness_command(key).is_some()
                });
                if changed_history || changed_order || changed_harnesses {
                    // Persist the migration immediately. Otherwise the eighth
                    // old dropdown entry would only live in memory and could
                    // be lost if the daemon exits before another UI change.
                    save_state(&state);
                }
                return state;
            }
        }
    }
    let default_state = fresh_install_state(&crate::tmux::detect_harnesses());
    save_state(&default_state);
    default_state
}

/// Save the initial choice explicitly, so rescanning does not grow the toolbar
/// and existing installations (including legacy `None` selections) keep theirs.
fn fresh_install_state(detected: &[crate::tmux::HarnessInfo]) -> AppState {
    AppState {
        visible_harnesses: Some(
            detected
                .iter()
                .filter(|h| crate::tmux::retired_successor(h.key).is_none())
                .take(3)
                .map(|h| h.key.to_string())
                .collect(),
        ),
        welcome_tour_seen: false,
        ..AppState::default()
    }
}

/// Once per retired harness: in the saved top bar, replace it with its
/// successor at the same position, as soon as the successor is installed.
/// Until then nothing changes, so the bar never loses a working launcher.
fn retire_harnesses(state: &mut AppState, installed: impl Fn(&str) -> bool) -> bool {
    let mut changed = false;
    for (old, new) in crate::tmux::RETIRED_HARNESSES {
        if state.retired_harness_swaps.iter().any(|done| done == old) {
            continue;
        }
        let Some(visible) = state.visible_harnesses.as_mut() else { continue };
        let Some(at) = visible.iter().position(|key| key == old) else { continue };
        if !installed(new) {
            continue;
        }
        if visible.iter().any(|key| key == new) {
            visible.remove(at);
        } else {
            visible[at] = new.to_string();
        }
        state.retired_harness_swaps.push(old.to_string());
        changed = true;
    }
    changed
}

pub fn save_state(state: &AppState) {
    save_state_async(state.clone());
    flush_state_saves();
}

static STATE_WRITER: OnceLock<StateWriter> = OnceLock::new();

/// The caller snapshots the state; serialization and disk I/O use one worker.
/// Pending snapshots coalesce, so a burst never creates threads or a backlog
/// of obsolete writes. The single writer also prevents older saves winning
/// the rename race and overwriting newer edits.
pub fn save_state_async(state: AppState) {
    STATE_WRITER
        .get_or_init(|| StateWriter::new(get_state_path()))
        .submit(state);
    // Every persisted edit (layout, create, close, stacking, folder, harness
    // list) passes through here, which makes it the workspace's change signal:
    // live desktop event subscribers fetch one snapshot instead of polling.
    crate::workspace_model::notify_changed();
}

/// Wait for queued state writes and report failures to mutation callers.
pub(crate) fn flush_state_saves_checked() -> Result<(), String> {
    STATE_WRITER.get().map_or(Ok(()), |writer| writer.flush())
}

/// Only used at shutdown and by the synchronous initialization path.
pub fn flush_state_saves() {
    if let Some(writer) = STATE_WRITER.get() {
        if let Err(error) = writer.flush() {
            eprintln!("SUPER DESKTOP: saving state failed: {error}");
        }
    }
}

#[derive(Default)]
struct SaveQueue {
    pending: Option<(u64, AppState)>,
    submitted: u64,
    completed: u64,
    error: Option<String>,
    closed: bool,
}

struct StateWriter {
    queue: Arc<(Mutex<SaveQueue>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl StateWriter {
    fn new(path: PathBuf) -> Self {
        Self::with_writer(move |state| {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            if let Some(parent) = path.parent() {
                let _ = crate::control::ensure_private_dir(parent);
            }
            let nonce = crate::control::random_hex(8)
                .unwrap_or_else(|_| format!("{}", std::process::id()));
            // A different process loading state must not share our temp file.
            let temp = path.with_extension(format!("{nonce}.tmp"));
            let file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(&temp)?;
            let mut file = std::io::BufWriter::new(file);
            if let Err(e) = serde_json::to_writer_pretty(&mut file, state)
                .map_err(std::io::Error::other)
                .and_then(|()| file.flush())
                .and_then(|()| file.get_ref().sync_all())
                .and_then(|()| fs::rename(&temp, &path))
            {
                let _ = fs::remove_file(&temp);
                return Err(e);
            }
            Ok(())
        })
    }

    fn with_writer(
        mut write: impl FnMut(&AppState) -> std::io::Result<()> + Send + 'static,
    ) -> Self {
        let queue = Arc::new((Mutex::new(SaveQueue::default()), Condvar::new()));
        let worker_queue = Arc::clone(&queue);
        let thread = std::thread::Builder::new()
            .name("state-writer".into())
            .spawn(move || {
                let (lock, ready) = &*worker_queue;
                loop {
                    let mut queue = lock.lock().unwrap();
                    while queue.pending.is_none() && !queue.closed {
                        queue = ready.wait(queue).unwrap();
                    }
                    let Some((generation, state)) = queue.pending.take() else {
                        break;
                    };
                    drop(queue);
                    let error = write(&state).err().map(|e| e.to_string());
                    if let Some(error) = &error {
                        eprintln!("SUPER DESKTOP: saving state failed: {error}");
                    }
                    let mut queue = lock.lock().unwrap();
                    queue.completed = generation;
                    queue.error = error;
                    ready.notify_all();
                }
            })
            .expect("start state writer");
        Self {
            queue,
            thread: Some(thread),
        }
    }

    fn submit(&self, state: AppState) {
        let (lock, ready) = &*self.queue;
        let mut queue = lock.lock().unwrap();
        queue.submitted += 1;
        queue.pending = Some((queue.submitted, state));
        ready.notify_all();
    }

    fn flush(&self) -> Result<(), String> {
        let (lock, ready) = &*self.queue;
        let mut queue = lock.lock().unwrap();
        let target = queue.submitted;
        while queue.completed < target {
            queue = ready.wait(queue).unwrap();
        }
        queue.error.clone().map_or(Ok(()), Err)
    }
}

impl Drop for StateWriter {
    fn drop(&mut self) {
        let (lock, ready) = &*self.queue;
        lock.lock().unwrap().closed = true;
        ready.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    #[test]
    fn saves_coalesce_and_shutdown_flushes_the_latest_snapshot() {
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let saved = Arc::new(Mutex::new(Vec::new()));
        let output = Arc::clone(&saved);
        let writer = StateWriter::with_writer(move |state| {
            if output.lock().unwrap().is_empty() {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            }
            output.lock().unwrap().push(state.notes[0].text.clone());
            Ok(())
        });
        let mut state = AppState::default();
        state.notes[0].text = "first".into();
        writer.submit(state.clone());
        started_rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
        for n in 0..1000 {
            state.notes[0].text = n.to_string();
            writer.submit(state.clone());
        }
        release_tx.send(()).unwrap();
        writer.flush().unwrap();
        assert_eq!(*saved.lock().unwrap(), ["first", "999"]);
        state.notes[0].text = "on shutdown".into();
        writer.submit(state);
        drop(writer);
        assert_eq!(saved.lock().unwrap().last().unwrap(), "on shutdown");
    }

    #[test]
    fn state_writer_publishes_complete_json_and_reports_write_errors() {
        let path = env::temp_dir().join(format!("sd-save-{}.json", std::process::id()));
        let writer = StateWriter::new(path.clone());
        let mut state = AppState::default();
        for n in 0..100 {
            state.notes[0].text = format!("{n}: {}", "🦀".repeat(4096));
            writer.submit(state.clone());
        }
        writer.flush().unwrap();
        let read: AppState = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(read.notes[0].text, state.notes[0].text);
        drop(writer);
        fs::remove_file(path).unwrap();

        let writer = StateWriter::with_writer(|_| Err(std::io::Error::other("disk full")));
        writer.submit(state);
        assert_eq!(writer.flush().unwrap_err(), "disk full");
    }

    #[test]
    fn test_state_without_visible_harnesses_reads_as_unconfigured() {
        // state.json written before the ⚙ settings panel existed has no such
        // key; it must deserialize to `None` (= "show everything detected")
        // rather than dropping the user's notes/terminals or all buttons.
        let legacy = r#"{
            "notes": [],
            "terminals": [{
                "id": "sd_term_1_aa",
                "session_name": "sd_term_1_aa",
                "agent_type": "claude",
                "command": "/usr/bin/claude",
                "x": 0, "y": 0, "created_at": 1.0
            }]
        }"#;
        let state: AppState = serde_json::from_str(legacy).expect("legacy state must load");
        assert_eq!(state.visible_harnesses, None);
        assert_eq!(state.terminals.len(), 1);
        // And it round-trips: the panel writes the chosen keys explicitly.
        let saved = serde_json::to_string(&state).unwrap();
        assert!(saved.contains("\"visible_harnesses\":null"), "got: {saved}");

        let mut picked = state.clone();
        picked.visible_harnesses = Some(vec!["claude".to_string()]);
        let reloaded: AppState =
            serde_json::from_str(&serde_json::to_string(&picked).unwrap()).unwrap();
        assert_eq!(reloaded.visible_harnesses, Some(vec!["claude".to_string()]));
    }

    #[test]
    fn test_default_state_starts_unconfigured() {
        assert_eq!(AppState::default().visible_harnesses, None);
        assert_eq!(AppState::default().top_bar_size, TopBarSize::Large);
    }

    fn harness_infos(keys: &[&'static str]) -> Vec<crate::tmux::HarnessInfo> {
        keys.iter()
            .map(|&key| crate::tmux::HarnessInfo { key, name: key, icon: "", command: key.to_string() })
            .collect()
    }

    #[test]
    fn fresh_install_never_picks_a_retired_harness() {
        let state = fresh_install_state(&harness_infos(&["gemini", "claude", "codex", "shell"]));
        assert_eq!(state.visible_harnesses, Some(vec!["claude".into(), "codex".into(), "shell".into()]));
    }

    #[test]
    fn retired_gemini_is_swapped_for_antigravity_once() {
        let mut state = AppState {
            visible_harnesses: Some(vec!["claude".into(), "gemini".into(), "shell".into()]),
            ..AppState::default()
        };
        // Successor not installed yet: keep the working Gemini button.
        assert!(!retire_harnesses(&mut state, |_| false));
        assert_eq!(state.visible_harnesses.as_deref().unwrap(), ["claude", "gemini", "shell"]);
        // Installed: Antigravity takes Gemini's place, recorded once.
        assert!(retire_harnesses(&mut state, |key| key == "antigravity"));
        assert_eq!(state.visible_harnesses.as_deref().unwrap(), ["claude", "antigravity", "shell"]);
        assert_eq!(state.retired_harness_swaps, ["gemini"]);
        // A user who turns Gemini back on keeps it.
        state.visible_harnesses.as_mut().unwrap().push("gemini".into());
        assert!(!retire_harnesses(&mut state, |_| true));
        assert!(state.visible_harnesses.as_ref().unwrap().contains(&"gemini".to_string()));
        let saved: AppState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(saved.retired_harness_swaps, ["gemini"]);
    }

    #[test]
    fn retiring_gemini_does_not_duplicate_a_visible_antigravity() {
        let mut state = AppState {
            visible_harnesses: Some(vec!["antigravity".into(), "gemini".into()]),
            ..AppState::default()
        };
        assert!(retire_harnesses(&mut state, |_| true));
        assert_eq!(state.visible_harnesses.as_deref().unwrap(), ["antigravity"]);
    }

    #[test]
    fn only_a_fresh_install_gets_the_welcome_tour() {
        let fresh = fresh_install_state(&harness_infos(&["claude"]));
        assert!(!fresh.welcome_tour_seen);
        let saved: AppState = serde_json::from_str(&serde_json::to_string(&fresh).unwrap()).unwrap();
        assert!(!saved.welcome_tour_seen, "a fresh install that has not opened yet keeps it");
        // A state file from before the tour existed: an upgrade, not a new user.
        let legacy: AppState = serde_json::from_str(r#"{"notes": [], "terminals": []}"#).unwrap();
        assert!(legacy.welcome_tour_seen);
        let mut seen = fresh;
        seen.welcome_tour_seen = true;
        let saved: AppState = serde_json::from_str(&serde_json::to_string(&seen).unwrap()).unwrap();
        assert!(saved.welcome_tour_seen);
    }

    #[test]
    fn fresh_install_selects_at_most_three_detected_harnesses() {
        let detected: Vec<_> = ["claude", "codex", "opencode", "gemini", "shell"]
            .into_iter()
            .map(|key| crate::tmux::HarnessInfo {
                key,
                name: key,
                icon: "",
                command: key.to_string(),
            })
            .collect();
        for count in 0..=detected.len() {
            let state = fresh_install_state(&detected[..count]);
            let expected: Vec<_> = detected[..count.min(3)]
                .iter().map(|h| h.key.to_string()).collect();
            assert_eq!(state.visible_harnesses, Some(expected.clone()));
            let saved = serde_json::to_string(&state).unwrap();
            let restored: AppState = serde_json::from_str(&saved).unwrap();
            assert_eq!(restored.visible_harnesses, Some(expected));
        }
    }

    #[test]
    fn test_legacy_state_leaves_workspace_unset() {
        // A state.json written before the workspace field existed has neither
        // key: it must load with the pre-existing behaviour (start harnesses
        // in $HOME) instead of failing to parse and silently resetting the
        // user's notes and terminals to the welcome defaults.
        let legacy = r#"{
            "notes": [],
            "terminals": [{
                "id": "sd_term_9_ff",
                "session_name": "sd_term_9_ff",
                "agent_type": "reasonix",
                "command": "reasonix code",
                "x": 0, "y": 0, "created_at": 1.0
            }],
            "toggle_shortcut": "SUPER + SHIFT + Q"
        }"#;
        let state: AppState = serde_json::from_str(legacy).expect("legacy state must load");
        assert_eq!(state.top_bar_size, TopBarSize::Large);
        assert_eq!(state.toolbar_edge, ToolbarEdge::Top);
        assert!(!state.local_ai_widget_hidden);
        assert!(state.local_ai_auto_hide);
        assert!(state.local_ai_endpoints.is_empty());
        assert_eq!(state.workspace_dir, None);
        assert!(state.recent_dirs.is_empty());
        assert!(state.used_dirs.is_empty());
        assert_eq!(state.terminals.len(), 1);
        assert_eq!(state.terminals[0].workspace_dir, None);
        assert_eq!(
            effective_workspace_dir(&state),
            fs::canonicalize(home_dir()).unwrap_or_else(|_| home_dir())
                .to_string_lossy()
                .into_owned(),
            "an unset field must fall back to the home directory"
        );

        // Both new fields survive a round trip once they are set.
        let mut picked = state.clone();
        picked.workspace_dir = Some("/tmp".to_string());
        picked.recent_dirs = vec!["/tmp".to_string()];
        picked.used_dirs = vec!["/tmp".to_string(), "/var/tmp".to_string()];
        picked.top_bar_size = TopBarSize::Small;
        picked.toolbar_edge = ToolbarEdge::Right;
        let reloaded: AppState =
            serde_json::from_str(&serde_json::to_string(&picked).unwrap()).unwrap();
        assert_eq!(reloaded.workspace_dir.as_deref(), Some("/tmp"));
        assert_eq!(reloaded.recent_dirs, vec!["/tmp".to_string()]);
        assert_eq!(reloaded.used_dirs, vec!["/tmp", "/var/tmp"]);
        assert_eq!(reloaded.top_bar_size, TopBarSize::Small);
        assert_eq!(reloaded.toolbar_edge, ToolbarEdge::Right);
    }

    #[test]
    fn test_effective_workspace_dir_falls_back_when_the_folder_is_gone() {
        let mut state = AppState::default();
        let gone = format!("{}/sd-workspace-gone-{}", env::temp_dir().display(), std::process::id());
        state.workspace_dir = Some(gone);
        // A deleted checkout / unmounted drive must not break `add-term`.
        assert_eq!(
            effective_workspace_dir(&state),
            fs::canonicalize(home_dir()).unwrap_or_else(|_| home_dir())
                .to_string_lossy()
                .into_owned()
        );
    }

    #[test]
    fn test_clean_dir_accepts_what_a_person_types() {
        let dir = env::temp_dir().join(format!("sd-clean-dir-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let dir_s = fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();

        assert_eq!(clean_dir(&dir_s).as_deref(), Some(dir_s.as_str()));
        assert_eq!(clean_dir(&format!("  {dir_s}/  ")).as_deref(), Some(dir_s.as_str()));

        // `~` and `~/` both mean the home directory.
        let home = fs::canonicalize(home_dir()).unwrap_or_else(|_| home_dir());
        let home_s = home.to_string_lossy().into_owned();
        assert_eq!(clean_dir("~").as_deref(), Some(home_s.as_str()));
        assert_eq!(clean_dir("~/").as_deref(), Some(home_s.as_str()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_clean_dir_rejects_non_directories() {
        assert_eq!(clean_dir(""), None);
        assert_eq!(clean_dir("   "), None);
        assert_eq!(clean_dir("/definitely/not/a/folder/xyz"), None);
        // An existing file is not a workspace.
        assert_eq!(clean_dir("/etc/hostname"), None);
    }

    #[test]
    fn test_push_recent_dir_keeps_mru_order_without_duplicates() {
        let mut recent = Vec::new();
        for d in ["/a", "/b", "/c"] {
            push_recent_dir(&mut recent, d);
        }
        assert_eq!(recent, vec!["/c", "/b", "/a"]);

        // Re-using a folder moves it back to the front instead of adding a
        // second row for it.
        push_recent_dir(&mut recent, "/a");
        assert_eq!(recent, vec!["/a", "/c", "/b"]);

        // The history is bounded.
        for i in 0..RECENT_DIRS_MAX * 2 {
            push_recent_dir(&mut recent, &format!("/dir-{i}"));
        }
        assert_eq!(recent.len(), RECENT_DIRS_MAX);
        assert_eq!(recent[0], format!("/dir-{}", RECENT_DIRS_MAX * 2 - 1));
    }

    #[test]
    fn test_complete_workspace_history_outlives_the_dropdown_history() {
        let mut state = AppState::default();
        let total = RECENT_DIRS_MAX + 5;
        for i in 0..total {
            remember_workspace_dir(&mut state, &format!("/project-{i}"));
        }
        assert_eq!(state.recent_dirs.len(), RECENT_DIRS_MAX);
        assert_eq!(state.used_dirs.len(), total);
        assert_eq!(state.recent_dirs[0], format!("/project-{}", total - 1));
        // Phones, other PCs and plugins still get the seven they always did.
        assert_eq!(shared_recent_dirs(&state), &state.recent_dirs[..RECENT_DIRS_SHARED]);
        assert!(state.used_dirs.contains(&"/project-0".to_string()));

        // Re-use moves a directory to the front of both lists without
        // duplicating it or discarding any autocomplete history.
        remember_workspace_dir(&mut state, "/project-0");
        assert_eq!(state.recent_dirs[0], "/project-0");
        assert_eq!(state.used_dirs[0], "/project-0");
        assert_eq!(state.used_dirs.len(), total);
    }

    #[test]
    fn test_history_migration_preserves_entries_trimmed_from_old_dropdowns() {
        let mut state = AppState::default();
        let total = RECENT_DIRS_MAX + 2;
        state.recent_dirs = (0..total).map(|i| format!("/old-{i}")).collect();
        assert!(normalize_workspace_history(&mut state));
        assert_eq!(state.recent_dirs.len(), RECENT_DIRS_MAX);
        assert_eq!(state.used_dirs.len(), total);
        assert!(state.used_dirs.contains(&format!("/old-{}", total - 1)));
    }

    #[test]
    fn test_display_dir_shortens_only_the_home_prefix() {
        let home = home_dir_string();
        assert_eq!(display_dir(&home), "~");
        assert_eq!(display_dir(&format!("{home}/GitHub/x")), "~/GitHub/x");
        // A folder that merely starts with the same characters is left alone.
        assert_eq!(display_dir("/tmp"), "/tmp");
        assert_eq!(display_dir(&format!("{home}suffix")), format!("{home}suffix"));
    }

    #[test]
    fn test_terminal_font_config_defaults_and_normalization() {
        let legacy: AppState = serde_json::from_str(r#"{"notes": [], "terminals": []}"#).unwrap();
        assert_eq!(legacy.terminal_font, TerminalFontConfig::default());
        assert_eq!(legacy.terminal_font.font_size, 10.0);
        assert!(legacy.terminal_font.hint_metrics);
        assert!(legacy.terminal_font.enable_shaping);

        let dirty = TerminalFontConfig {
            font_family: Some("Bad\"; } * { color: red;".to_string()),
            fallback_font_family: Some("Bad\"; }".to_string()),
            font_size: f64::NAN,
            expanded_font_size: Some(f64::INFINITY),
            weight_variation: Some(900),
            padding_px: 99,
            cell_height_scale: 4.0,
            cell_width_scale: 0.1,
            ..TerminalFontConfig::default()
        };
        let clean = dirty.normalized();
        assert_eq!(clean.font_family, None);
        assert_eq!(clean.fallback_font_family, None);
        assert_eq!(clean.font_size, 10.0);
        assert_eq!(clean.expanded_font_size, None);
        assert_eq!(clean.weight_variation, Some(700));
        assert_eq!(clean.padding_px, 24);
        assert_eq!(clean.cell_height_scale, 1.5);
        assert_eq!(clean.cell_width_scale, 0.85);

        let high = TerminalFontConfig {
            font_family: Some("  JetBrainsMono Nerd Font  ".to_string()),
            fallback_font_family: Some("  Adwaita Mono ".to_string()),
            font_size: 99.0,
            expanded_font_size: Some(15.26),
            weight_variation: Some(120),
            cell_height_scale: f64::INFINITY,
            cell_width_scale: f64::NEG_INFINITY,
            ..TerminalFontConfig::default()
        }
        .normalized();
        assert_eq!(high.font_family.as_deref(), Some("JetBrainsMono Nerd Font"));
        assert_eq!(high.fallback_font_family.as_deref(), Some("Adwaita Mono"));
        assert_eq!(high.font_size, 32.0);
        assert_eq!(high.expanded_font_size, Some(15.3));
        assert_eq!(high.weight_variation, Some(300));
        assert_eq!(high.cell_height_scale, 1.0);
        assert_eq!(high.cell_width_scale, 1.0);

        assert!(!legacy.terminal_font_per_monitor);
        assert!(legacy.monitor_terminal_fonts.is_empty());
    }
}
