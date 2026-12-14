//! The harness launch bar: one implementation for the local workspace and for a
//! remote PC's workspace. Only the source differs.
//!
//! The bar owns the buttons, their labels, logos and tooltips, the order they
//! appear in, and the one line under them that explains why a click was refused.
//! Whoever owns the harnesses supplies the list, what a click means (launch
//! here, or ask that PC to launch), and whether a click is accepted at all.
//! Nothing here decides how a harness starts: the machine that runs it does.
use crate::desktop_protocol::WorkspaceSnapshot;
use crate::peer_client::Peer;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Display name and icon of one harness. Derived from `tmux::registry` so
/// local HUD, remote host bar, and launcher settings share one source of truth.
pub fn harness_label(key: &str) -> (&'static str, &'static str) {
    let cfg = crate::tmux::get_agent_config(key);
    (cfg.short_label, cfg.icon)
}

/// What launching this harness does. Derived from `tmux::registry` so tooltips
/// stay in sync with launcher definitions.
pub fn harness_tooltip(key: &str) -> &'static str {
    crate::tmux::get_agent_config(key).tooltip
}

/// Launch one harness on whichever machine owns it.
type LaunchAction = Rc<dyn Fn(&str)>;
/// Every launcher's key, offered or not, in the order the user dragged them to.
type ReorderAction = Rc<dyn Fn(Vec<String>)>;
/// Attach a hover card to one harness button, and report whether it did: a
/// button with one keeps the native tooltip off, so the two never render on top
/// of each other.
type HoverCard = Rc<dyn Fn(&gtk4::Button, &str) -> bool>;

/// One launch target's state: the keys to offer, in the order to offer them,
/// and whether a click is accepted right now.
#[derive(Clone, Debug, PartialEq)]
pub struct HarnessState {
    pub keys: Vec<String>,
    pub custom: Vec<CustomButton>,
    pub ready: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CustomButton { pub id: String, pub name: String, pub icon: String }

impl From<&crate::custom_harness::CustomHarness> for CustomButton {
    fn from(value: &crate::custom_harness::CustomHarness) -> Self {
        Self { id: value.id.clone(), name: value.name.clone(), icon: value.icon.clone() }
    }
}

impl HarnessState {
    /// Nothing to launch: used before a host has said what it can run.
    pub fn none() -> Self {
        Self {
            keys: Vec::new(),
            custom: Vec::new(),
            ready: false,
        }
    }

    /// The keys a host's snapshot reports it can run, in `HARNESS_KEYS` order.
    pub fn of_snapshot(snapshot: &WorkspaceSnapshot, ready: bool) -> Self {
        Self {
            keys: crate::tmux::HARNESS_KEYS.iter()
                .filter(|key| snapshot.local.visible_harnesses.iter().any(|offered| offered == **key))
                .map(|key| (*key).to_string())
                .chain(snapshot.local.visible_harnesses.iter()
                    .filter(|key| key.starts_with("custom-")).cloned())
                .collect(),
            custom: snapshot.local.harness_types.iter()
                .filter(|item| item.id.starts_with("custom-") && snapshot.local.visible_harnesses.contains(&item.id))
                .map(|item| CustomButton { id: item.id.clone(), name: item.name.clone(),
                    icon: item.icon.clone().unwrap_or_else(|| "💻".into()) }).collect(),
            ready,
        }
    }
}

/// What one launcher says next to (or instead of) its icon.
struct Caption {
    label: gtk4::Label,
    /// The name, with its emoji when the button has no logo image.
    full: String,
    /// What is left when the names are hidden: the emoji, or nothing for a
    /// button whose logo image already stands for it.
    short: String,
}

impl Caption {
    fn of(label: gtk4::Label, full: String, short: String) -> Self {
        Self { label, full, short }
    }

    fn paint(&self, compact: bool) {
        let text = if compact { self.short.as_str() } else { self.full.as_str() };
        if self.label.text() != text {
            self.label.set_text(text);
        }
        self.label.set_visible(!text.is_empty());
    }
}

/// The full launcher caption already includes its emoji when there is no logo.
#[derive(Clone)]
pub struct Launcher {
    pub key: String,
    pub caption: String,
    pub logo: Option<gtk4::gdk::Paintable>,
}

/// Harness buttons for one workspace, local or remote.
pub struct HarnessBar {
    /// The launch group, centered in a top bar exactly like the local one.
    pub group: gtk4::Box,
    /// One line under the group. Empty and hidden unless it has something to
    /// say: a launch in flight, a refusal, or a host that cannot be launched
    /// into yet.
    pub note: gtk4::Label,
    buttons: RefCell<Vec<(String, gtk4::Button)>>,
    /// Non-launcher widgets (such as the Local AI monitor pill) appended to
    /// `group` so they can be dragged and reordered alongside the launchers
    /// without being managed by `apply` / `paint_sensitivity`.
    extras: RefCell<Vec<(String, gtk4::Widget)>>,
    reorder_row: RefCell<Option<crate::toolbar_reorder::ReorderRow>>,
    /// Each launcher's text, keyed like `buttons`, so a bar that does not fit
    /// its display can show icons alone and bring the names back later.
    captions: RefCell<Vec<(String, Caption)>>,
    /// Icons only: the bar is on a display too narrow for the names.
    compact: Cell<bool>,
    /// Logo images, so a theme switch can swap them like the local bar does.
    images: Rc<RefCell<Vec<(gtk4::Image, String)>>>,
    on_launch: LaunchAction,
    /// A hover card for one harness, when this source has one (this PC's usage
    /// numbers only: another PC's usage is not this machine's business).
    on_hover: HoverCard,
    /// Whether this workspace can be launched into right now.
    ready: Cell<bool>,
    busy: Cell<bool>,
    /// A refusal is explained until the user tries again.
    failed: Cell<bool>,
    /// Set when the user may drag launchers into another order (the local
    /// bar only): told the new order once a drag ends.
    on_reordered: RefCell<Option<ReorderAction>>,
    /// Bumped by every new line, so a self-dismissing notice only clears the
    /// line it put there.
    note_generation: Cell<u64>,
}

impl HarnessBar {
    /// `on_hover` returns whether it attached a hover card of its own: a
    /// harness with one keeps the native tooltip off, so the two never render
    /// on top of each other.
    pub fn new(
        on_launch: LaunchAction,
        on_hover: HoverCard,
    ) -> Rc<Self> {
        let group = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        group.add_css_class("hud-launchers");
        group.set_halign(gtk4::Align::Center);
        group.set_valign(gtk4::Align::Center);
        let note = gtk4::Label::new(None);
        note.add_css_class("term-preview-text");
        note.set_halign(gtk4::Align::Center);
        note.set_visible(false);

        let light_theme = crate::theme::current_theme().mode == "light";
        let mut buttons = Vec::new();
        let mut captions = Vec::new();
        let images = Rc::new(RefCell::new(Vec::new()));
        for key in crate::tmux::HARNESS_KEYS.iter().copied() {
            let (name, emoji) = harness_label(key);
            let button = gtk4::Button::new();
            button.add_css_class("hud-button");
            if let Some(logo) = crate::brand::logo_path(key, light_theme) {
                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
                let image = gtk4::Image::from_file(&logo);
                image.set_pixel_size(crate::brand::BRAND_ICON_SIZE);
                row.append(&image);
                let label = gtk4::Label::new(Some(name));
                row.append(&label);
                button.set_child(Some(&row));
                images.borrow_mut().push((image, key.to_string()));
                captions.push((key.to_string(), Caption::of(label, name.to_string(), String::new())));
            } else {
                let label = gtk4::Label::new(Some(&format!("{emoji} {name}")));
                button.set_child(Some(&label));
                captions.push((key.to_string(), Caption::of(label, format!("{emoji} {name}"), emoji.to_string())));
            }
            // Built once and shown or hidden, so the layout never jumps while
            // the user is aiming at a button.
            button.set_visible(false);
            button.set_sensitive(false);
            buttons.push((key.to_string(), button.clone()));
            group.append(&button);
        }

        let bar = Rc::new(Self {
            group,
            note,
            buttons: RefCell::new(buttons),
            extras: RefCell::new(Vec::new()),
            reorder_row: RefCell::new(None),
            captions: RefCell::new(captions),
            compact: Cell::new(false),
            images,
            on_launch,
            on_hover,
            ready: Cell::new(false),
            busy: Cell::new(false),
            failed: Cell::new(false),
            on_reordered: RefCell::new(None),
            note_generation: Cell::new(0),
        });
        for (key, button) in bar.buttons.borrow().iter() {
            let weak = Rc::downgrade(&bar);
            let launched = key.clone();
            button.connect_clicked(move |_| {
                if let Some(bar) = weak.upgrade() {
                    (bar.on_launch)(&launched);
                }
            });
            if !(bar.on_hover)(button, key.as_str()) {
                button.set_tooltip_text(Some(harness_tooltip(key)));
            }
        }
        bar
    }

    /// Offer this set of harnesses. Called by the local workspace whenever the
    /// user changes the setting, and by a remote view on every snapshot.
    pub fn apply(self: &Rc<Self>, state: &HarnessState) {
        let builtins = crate::tmux::HARNESS_KEYS;
        let stale = self.buttons.borrow().iter()
            .filter(|(key, _)| !builtins.contains(&key.as_str()) && !state.custom.iter().any(|item| item.id == *key))
            .map(|(key, _)| key.clone()).collect::<Vec<_>>();
        for key in stale {
            if let Some((_, button)) = self.buttons.borrow_mut().iter().find(|(id, _)| id == &key).cloned() {
                self.group.remove(&button);
            }
            self.buttons.borrow_mut().retain(|(id, _)| id != &key);
            self.captions.borrow_mut().retain(|(id, _)| id != &key);
        }
        let compact = self.compact.get();
        for item in &state.custom {
            let full = format!("{} {}", item.icon, item.name);
            if let Some((_, button)) = self.buttons.borrow().iter().find(|(key, _)| key == &item.id).cloned() {
                if let Some((_, caption)) = self.captions.borrow_mut().iter_mut().find(|(key, _)| key == &item.id) {
                    caption.full = full;
                    caption.short = item.icon.clone();
                    caption.paint(compact);
                }
                button.set_tooltip_text(Some(&format!("Launch {}", item.name)));
                continue;
            }
            let label = gtk4::Label::new(Some(&full));
            label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            label.set_max_width_chars(18);
            let button = gtk4::Button::new();
            button.set_child(Some(&label));
            button.add_css_class("hud-button");
            button.set_tooltip_text(Some(&format!("Launch {}", item.name)));
            let caption = Caption::of(label, full, item.icon.clone());
            caption.paint(compact);
            self.captions.borrow_mut().push((item.id.clone(), caption));
            let key = item.id.clone();
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(bar) = weak.upgrade() { (bar.on_launch)(&key); }
            });
            self.group.append(&button);
            self.buttons.borrow_mut().push((item.id.clone(), button));
        }
        for (key, button) in self.buttons.borrow().iter() {
            button.set_visible(state.keys.iter().any(|offered| offered == key));
        }
        self.ready.set(state.ready);
        self.paint_sensitivity();
    }

    /// Let the user drag launchers into another order (`toolbar_reorder`):
    /// pressing one and moving it rearranges instead of launching.
    /// `on_reordered` gets every key, offered or not, in the new order when
    /// the drag ends.
    pub fn enable_reorder(self: &Rc<Self>, on_reordered: ReorderAction) {
        *self.on_reordered.borrow_mut() = Some(on_reordered);
        let weak = Rc::downgrade(self);
        let row = crate::toolbar_reorder::attach(&self.group, Rc::new(move || {
            let Some(bar) = weak.upgrade() else { return };
            let shown = crate::toolbar_reorder::children(&bar.group);
            bar.buttons.borrow_mut().sort_by_key(|(_, button)| shown.iter().position(|w| w == button));
            let callback = bar.on_reordered.borrow().clone();
            if let Some(on_reordered) = callback {
                on_reordered(bar.order());
            }
        }));
        *self.reorder_row.borrow_mut() = Some(row);
    }

    pub fn reorder_row(&self) -> Option<crate::toolbar_reorder::ReorderRow> {
        self.reorder_row.borrow().clone()
    }

    /// Append a non-launcher widget to the reorderable row so it can be
    /// dragged and persisted alongside the harness launchers under `key`.
    pub fn add_extra_item(&self, key: &str, widget: &impl IsA<gtk4::Widget>) {
        let widget = widget.as_ref().clone();
        self.group.append(&widget);
        self.extras.borrow_mut().push((key.to_string(), widget));
    }

    /// Register an extra widget already moved into `self.group` by `toolbar_reorder`.
    pub fn adopt_extra_item(&self, key: &str, widget: &gtk4::Widget) {
        let mut extras = self.extras.borrow_mut();
        if !extras.iter().any(|(k, _)| k == key) {
            extras.push((key.to_string(), widget.clone()));
        }
        drop(extras);
        let children = crate::toolbar_reorder::children(&self.group);
        self.buttons.borrow_mut().sort_by_key(|(_, button)| {
            children.iter().position(|w| w == button).unwrap_or(usize::MAX)
        });
    }

    /// Remove an extra widget registration after `toolbar_reorder` moved it out.
    pub fn detach_extra_item(&self, key: &str) {
        self.extras.borrow_mut().retain(|(k, _)| k != key);
    }

    fn key_of(&self, widget: &gtk4::Widget) -> Option<String> {
        if let Some((key, _)) = self
            .buttons
            .borrow()
            .iter()
            .find(|(_, b)| b.upcast_ref::<gtk4::Widget>() == widget)
        {
            return Some(key.clone());
        }
        self.extras
            .borrow()
            .iter()
            .find(|(_, w)| w == widget)
            .map(|(key, _)| key.clone())
    }

    /// Put the launchers in `order`. Keys it does not name (a launcher added
    /// since) follow, in the order they had.
    pub fn set_order(&self, order: &[String]) {
        crate::toolbar_reorder::sort(&self.group, order, |w| self.key_of(w));
        let children = crate::toolbar_reorder::children(&self.group);
        self.buttons.borrow_mut().sort_by_key(|(_, button)| {
            children.iter().position(|w| w == button).unwrap_or(usize::MAX)
        });
    }

    /// Every launcher's key (and any extra item's key), offered or not, in the order shown.
    pub fn order(&self) -> Vec<String> {
        crate::toolbar_reorder::children(&self.group)
            .iter()
            .filter_map(|w| self.key_of(w))
            .collect()
    }

    /// Read the live order after drag-and-drop, including custom launchers.
    /// Compact mode hides the text on the bar only.
    pub fn offered_launchers(&self) -> Vec<Launcher> {
        let buttons = self.buttons.borrow();
        let captions = self.captions.borrow();
        let images = self.images.borrow();
        self.order().into_iter().filter_map(|key| {
            if !buttons.iter().any(|(id, b)| id == &key && b.get_visible()) {
                return None;
            }
            let (_, caption) = captions.iter().find(|(id, _)| id == &key)?;
            let logo = images.iter().find(|(_, id)| id == &key).and_then(|(image, _)| image.paintable());
            Some(Launcher { key, caption: caption.full.clone(), logo })
        }).collect()
    }

    /// Say something under the bar, or clear it with an empty string. A launch
    /// in flight, or a refusal the user has not answered, keeps its own line.
    pub fn note(&self, text: &str) {
        if self.busy.get() || self.failed.get() {
            return;
        }
        self.set_note(text);
    }

    /// One launch is in flight. Another click waits for it instead of making a
    /// second card on a host that is only slow to answer.
    pub fn set_busy(&self, busy: bool) {
        self.busy.set(busy);
        self.paint_sensitivity();
        if !busy {
            return;
        }
        self.set_note("Launching…");
    }

    /// Report one command's result under the bar and let it go by itself.
    ///
    /// Like [`Self::fail`], it holds the line against routine snapshot notes
    /// while shown; when it expires the line clears (unless something newer has
    /// replaced it) and the next snapshot says what it normally says.
    pub fn flash(self: &Rc<Self>, notice: crate::command_feedback::Notice) {
        self.failed.set(true);
        self.set_note(notice.text);
        for class in crate::command_feedback::TONE_CLASSES {
            self.note.remove_css_class(class);
        }
        self.note.add_css_class(notice.tone.css_class());
        let generation = self.note_generation.get();
        let weak = Rc::downgrade(self);
        gtk4::glib::timeout_add_local_once(notice.duration, move || {
            let Some(bar) = weak.upgrade() else {
                return;
            };
            if bar.note_generation.get() == generation && !bar.busy.get() {
                bar.failed.set(false);
                bar.set_note("");
            }
        });
    }

    /// A launch is starting: its own message replaces an older refusal.
    pub fn starting(&self, message: &str) {
        self.failed.set(false);
        self.set_note(message);
    }

    /// Logo images for the theme-swap pass, like the local toolbar's.
    pub fn brand_images(&self) -> Vec<(gtk4::Image, String)> {
        self.images.borrow().clone()
    }

    /// Icons only (`true`) or icons with names (`false`). The top bar asks for
    /// icons when its launchers do not fit the display at full size; the
    /// tooltips and hover cards still name each harness.
    pub fn set_compact(&self, compact: bool) {
        if self.compact.replace(compact) == compact {
            return;
        }
        for (_, caption) in self.captions.borrow().iter() {
            caption.paint(compact);
        }
    }

    #[cfg(test)]
    pub fn compact(&self) -> bool {
        self.compact.get()
    }

    /// The text a launcher shows right now, or `None` when only its logo does.
    #[cfg(test)]
    pub fn caption_text(&self, key: &str) -> Option<String> {
        self.captions.borrow().iter()
            .find(|(id, _)| id == key)
            .filter(|(_, caption)| caption.label.is_visible())
            .map(|(_, caption)| caption.label.text().to_string())
    }

    /// The launch buttons, keyed by harness. Used by tests to click one.
    #[cfg(test)]
    pub fn buttons(&self) -> Vec<(String, gtk4::Button)> {
        self.buttons.borrow().clone()
    }

    fn set_note(&self, text: &str) {
        self.note_generation.set(self.note_generation.get().wrapping_add(1));
        for class in crate::command_feedback::TONE_CLASSES {
            self.note.remove_css_class(class);
        }
        self.note.set_text(text);
        self.note.set_visible(!text.is_empty());
    }

    fn paint_sensitivity(&self) {
        let ready = self.ready.get() && !self.busy.get();
        for (_, button) in self.buttons.borrow().iter() {
            // Use the offered button's own visibility. An overlay/workspace
            // can be hidden during a refresh or launch completion; including
            // its ancestors would leave these buttons disabled on reopening.
            button.set_sensitive(ready && button.get_visible());
        }
    }

    /// Whether this workspace currently offers `key`.
    #[cfg(test)]
    pub fn offered(&self, key: &str) -> bool {
        self.buttons.borrow()
            .iter()
            .find(|(button_key, _)| button_key == key)
            .is_some_and(|(_, button)| button.is_visible())
    }

    #[cfg(test)]
    pub fn sensitive(&self, key: &str) -> bool {
        self.buttons.borrow()
            .iter()
            .find(|(button_key, _)| button_key == key)
            .is_some_and(|(_, button)| button.is_sensitive())
    }
}

/// Everything a remote launch needs from the last snapshot: the peer, the epoch
/// the command must name, and the folder that host publishes for new cards.
#[derive(Clone)]
pub struct RemoteTarget {
    pub peer: Peer,
    pub epoch: String,
    pub workspace: String,
}

impl RemoteTarget {
    pub fn of(peer: &Peer, snapshot: &WorkspaceSnapshot) -> Self {
        Self {
            peer: peer.clone(),
            epoch: snapshot.local.epoch.clone(),
            workspace: snapshot.local.workspace.clone(),
        }
    }
}

/// Turn one harness key into the command that launches it on the host. Only a
/// harness this host offers and the folder this host published are ever named.
pub fn create_request(
    target: &RemoteTarget,
    agent_key: &str,
) -> crate::desktop_protocol::CommandRequest {
    crate::peer_client::request(
        &target.peer,
        &target.epoch,
        crate::desktop_protocol::WorkspaceCommand::CreateTerminal {
            agent_type: agent_key.to_string(),
            workspace: target.workspace.clone(),
        },
    )
}

/// One place for the viewer-visible wording of a refused launch. Codes are the
/// protocol's own, so no host text is ever shown here.
pub fn launch_error(error: &str) -> &'static str {
    match error {
        "unsupported_harness" => "That PC does not offer this harness",
        "invalid_workspace" => "That PC's folder changed · try launching again",
        "unsupported_command" | "invalid_command" | "invalid_layout" => {
            "Update SUPER DESKTOP on that PC to launch harnesses there"
        }
        "epoch_changed" | "peer_identity_changed" => "That PC restarted · try again",
        "desktop_unavailable" | "desktop_not_ready" | "remote_desktop_unavailable" => {
            "That PC's desktop is not running"
        }
        "unknown_outcome"
        | "desktop_timeout"
        | "command_outcome_unknown"
        | "peer_response_incomplete"
        | "invalid_desktop_response"
        | "invalid_peer_response" => "Launch status unknown · check that PC and refresh",
        "connection_failed_or_pin_mismatch" | "peer_endpoint_unavailable" => {
            "Cannot reach that PC · nothing launched"
        }
        "peer_revoked_or_expired" => "Pairing required · nothing launched",
        "terminal_unavailable" => "That PC could not start it · check its workspace",
        _ => "Could not launch on that PC",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_harness_the_protocol_can_carry_has_a_label_and_a_tooltip() {
        assert_eq!(harness_label("claude"), ("Claude", "⚡"));
        for key in crate::tmux::HARNESS_KEYS {
            let (name, icon) = harness_label(key);
            assert!(!name.is_empty() && !icon.is_empty(), "{key}");
            assert!(harness_tooltip(key).starts_with("Launch"), "{key}");
        }
        // A key from nowhere is still labelled rather than left blank.
        assert_eq!(harness_label("shell"), ("Shell", "💻"));
        // Only the shell may fall through to the shell's label.
        for key in crate::tmux::HARNESS_KEYS.iter().filter(|key| **key != "shell") {
            assert_ne!(harness_label(key), harness_label("shell"), "{key}");
            assert_ne!(harness_tooltip(key), harness_tooltip("shell"), "{key}");
        }
        assert_eq!(harness_label("dsh"), ("DeepSeek", "🐋"));
        assert_eq!(harness_tooltip("dsh"), "Launch DeepSeek Harness (dsh-tui)");
    }

    #[test]
    fn refusals_are_explained_in_the_viewer_s_own_words() {
        assert!(launch_error("unsupported_harness").contains("does not offer"));
        assert!(launch_error("invalid_workspace").contains("folder changed"));
        assert!(launch_error("unknown_outcome").contains("unknown"));
        // A code from nowhere still gets a sentence, never the raw code.
        assert_eq!(launch_error("shadowy_code"), "Could not launch on that PC");
        assert!(!launch_error("desktop_unavailable").contains("desktop_unavailable"));
    }

    #[test]
    fn one_state_describes_both_a_local_and_a_remote_workspace() {
        let mut snapshot = crate::remote_workspace::fixture();
        snapshot.local.visible_harnesses = vec!["shell".into(), "claude".into()];
        let state = HarnessState::of_snapshot(&snapshot, true);
        // HARNESS_KEYS order, not the order the host happened to list them in.
        assert_eq!(state.keys, vec!["claude".to_string(), "shell".to_string()]);
        assert!(state.ready);
        // A key the host does not offer is not in the state at all.
        assert!(!state.keys.iter().any(|key| key == "aider"));
        // Nor is one this build no longer knows (an older host still offering
        // the removed T3 Code launcher).
        snapshot.local.visible_harnesses = vec!["t3code".into(), "claude".into()];
        assert_eq!(HarnessState::of_snapshot(&snapshot, true).keys, vec!["claude".to_string()]);

        let none = HarnessState::none();
        assert!(none.keys.is_empty() && !none.ready);
    }

    #[test]
    fn a_remote_bar_offers_exactly_what_the_host_offers() {
        crate::gtk_test::run_in_child_process("harness_bar::tests::bar_inner");
    }

    #[test]
    fn toolbar_compact_launchers_keep_their_icons_and_lose_their_names() {
        crate::gtk_test::run_in_child_process("harness_bar::tests::toolbar_compact_inner");
    }

    #[test]
    fn toolbar_compact_inner() {
        if !crate::gtk_test::is_child() {
            return;
        }
        gtk4::init().unwrap();
        let bar = HarnessBar::new(Rc::new(|_| {}), Rc::new(|_, _| false));
        let custom = CustomButton { id: "custom-test".into(), name: "My CLI".into(), icon: "💻".into() };
        let mut state = HarnessState {
            keys: crate::tmux::HARNESS_KEYS.iter().map(|key| key.to_string()).chain(["custom-test".to_string()]).collect(),
            custom: vec![custom.clone()],
            ready: true,
        };
        bar.apply(&state);
        let names = |key: &str| -> String {
            if key == custom.id { custom.name.clone() } else { harness_label(key).0.to_string() }
        };
        for key in &state.keys {
            let caption = bar.caption_text(key).unwrap_or_else(|| panic!("{key} shows its name at full size"));
            assert!(caption.contains(&names(key)), "{key}: {caption}");
        }
        let full_width = bar.group.measure(gtk4::Orientation::Horizontal, -1).1;

        bar.set_compact(true);
        assert!(bar.compact());
        for key in &state.keys {
            let caption = bar.caption_text(key);
            assert!(
                caption.as_deref().is_none_or(|text| !text.contains(&names(key))),
                "{key} must show no name when compact: {caption:?}"
            );
            // Every launcher still has something to recognize it by: a logo
            // image, or its emoji.
            let (_, button) = bar.buttons().into_iter().find(|(id, _)| id == key).unwrap();
            let has_image = crate::gtk_test::find_where(button.upcast_ref(), |w| w.is::<gtk4::Image>() && w.is_visible()).is_some();
            assert!(has_image || caption.as_deref().is_some_and(|text| !text.is_empty()), "{key} has no icon left");
        }
        assert_eq!(bar.caption_text("custom-test").as_deref(), Some("💻"));
        let compact_width = bar.group.measure(gtk4::Orientation::Horizontal, -1).1;
        assert!(compact_width < full_width, "icons alone take less width: {compact_width} vs {full_width}");
        // The tooltip still names a custom harness.
        let (_, button) = bar.buttons().into_iter().find(|(id, _)| id == "custom-test").unwrap();
        assert_eq!(button.tooltip_text().as_deref(), Some("Launch My CLI"));

        // A custom harness added or renamed while compact is compact too.
        state.custom.push(CustomButton { id: "later".into(), name: "Added later".into(), icon: "🧩".into() });
        state.keys.push("later".into());
        state.custom[0].name = "Renamed CLI".into();
        state.custom[0].icon = "🛠".into();
        bar.apply(&state);
        assert_eq!(bar.caption_text("later").as_deref(), Some("🧩"));
        assert_eq!(bar.caption_text("custom-test").as_deref(), Some("🛠"));

        bar.set_compact(false);
        assert_eq!(bar.caption_text("later").as_deref(), Some("🧩 Added later"));
        assert_eq!(bar.caption_text("custom-test").as_deref(), Some("🛠 Renamed CLI"));
        for key in crate::tmux::HARNESS_KEYS {
            assert!(bar.caption_text(key).is_some_and(|text| text.contains(harness_label(key).0)));
        }
        assert!(bar.group.measure(gtk4::Orientation::Horizontal, -1).1 > compact_width, "the names are back");
    }

    #[test]
    fn toolbar_launchers_remain_enabled_after_hidden_refresh() {
        crate::gtk_test::run_in_child_process("harness_bar::tests::toolbar_hidden_refresh_inner");
    }

    #[test]
    fn toolbar_hidden_refresh_inner() {
        if !crate::gtk_test::is_child() {
            return;
        }
        gtk4::init().unwrap();
        let bar = HarnessBar::new(Rc::new(|_| {}), Rc::new(|_, _| false));
        let parent = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        parent.append(&bar.group);
        let state = HarnessState {
            keys: vec!["shell".into(), "claude".into(), "custom-test".into()],
            custom: vec![CustomButton {
                id: "custom-test".into(), name: "My CLI".into(), icon: "💻".into(),
            }],
            ready: true,
        };
        for _ in 0..3 {
            // Theme refreshes and remote snapshots can arrive while the
            // overlay or workspace containing the launchers is hidden.
            parent.set_visible(false);
            bar.apply(&state);
            parent.set_visible(true);
            for key in &state.keys {
                assert!(bar.sensitive(key), "{key} stayed disabled after showing its parent");
            }
            assert!(!bar.sensitive("codex"), "an unoffered launcher stays disabled");

            bar.set_busy(true);
            assert!(!bar.sensitive("shell"));
            parent.set_visible(false);
            bar.set_busy(false);
            parent.set_visible(true);
            assert!(bar.sensitive("shell"), "a hidden launch completion must restore sensitivity");

            parent.set_visible(false);
            bar.apply(&HarnessState { ready: false, ..state.clone() });
            parent.set_visible(true);
            assert!(!bar.sensitive("shell"), "an unavailable target stays disabled");
        }
    }

    #[test]
    fn toolbar_launchers_rearrange_by_dragging() {
        crate::gtk_test::run_in_child_process("harness_bar::tests::toolbar_rearrange_inner");
    }

    #[test]
    fn toolbar_rearrange_inner() {
        if !crate::gtk_test::is_child() {
            return;
        }
        gtk4::init().unwrap();
        let launches = Rc::new(RefCell::new(Vec::<String>::new()));
        let bar = HarnessBar::new(
            Rc::new({
                let launches = Rc::clone(&launches);
                move |key: &str| launches.borrow_mut().push(key.to_string())
            }),
            Rc::new(|_: &gtk4::Button, _: &str| false),
        );
        let custom = CustomButton { id: "custom-test".into(), name: "My CLI".into(), icon: "💻".into() };
        let offered = HarnessState {
            keys: vec!["claude".into(), "codex".into(), "shell".into(), "custom-test".into()],
            custom: vec![custom.clone()],
            ready: true,
        };
        bar.apply(&offered);
        let saved = Rc::new(RefCell::new(None::<Vec<String>>));
        bar.enable_reorder(Rc::new({
            let saved = Rc::clone(&saved);
            move |order| *saved.borrow_mut() = Some(order)
        }));
        let window = gtk4::Window::new();
        window.set_child(Some(&bar.group));
        window.present();
        let button = |key: &str| bar.buttons().into_iter().find(|(k, _)| k == key).unwrap().1;
        let shown = || bar.order().into_iter().filter(|key| bar.offered(key)).collect::<Vec<_>>();
        use crate::toolbar_reorder::{drag_to, press_point, wait_for_layout};
        wait_for_layout(&bar.group);
        assert_eq!(shown(), ["claude", "codex", "shell", "custom-test"]);
        let middle_of = |key: &str| {
            let bounds = button(key).compute_bounds(&bar.group).unwrap();
            f64::from(bounds.x() + bounds.width() / 2.0)
        };

        // A wiggle below the threshold is still a click: nothing moves or shows.
        let (x, _) = press_point(&bar.group, &button("claude"));
        let wiggle = drag_to(&bar.group, &button("claude"), x + 5.0);
        assert!(!wiggle.marked && !wiggle.outlines && wiggle.line.is_none());
        assert_eq!(shown(), ["claude", "codex", "shell", "custom-test"]);
        assert!(saved.borrow().is_none());

        // Nearer the gap after "shell": while dragged, the outlines show and
        // the line stands in that gap; on release Claude goes there, and
        // every key is saved.
        let gap = {
            let shell = button("shell").compute_bounds(&bar.group).unwrap();
            let custom = button("custom-test").compute_bounds(&bar.group).unwrap();
            f64::from(shell.x() + shell.width() + custom.x()) / 2.0 - 1.0
        };
        let drag = drag_to(&bar.group, &button("claude"), middle_of("shell") + 4.0);
        assert!(drag.marked && drag.outlines, "the dragged launcher and the row are marked");
        assert_eq!(drag.line, Some(gap), "the drop line stands between shell and My CLI");
        assert_eq!(shown(), ["codex", "shell", "claude", "custom-test"]);
        let order = saved.borrow().clone().expect("the order is saved when the drag ends");
        assert_eq!(order, bar.order());
        assert_eq!(order.len(), crate::tmux::HARNESS_KEYS.len() + 1, "hidden launchers keep a place too");
        assert!(launches.borrow().is_empty(), "rearranging never launches");

        // Back to the front, past the left edge: the line at the row's start.
        wait_for_layout(&bar.group);
        assert_eq!(drag_to(&bar.group, &button("claude"), -40.0).line, Some(0.0));
        assert_eq!(shown(), ["claude", "codex", "shell", "custom-test"]);
        wait_for_layout(&bar.group);
        drag_to(&bar.group, &button("custom-test"), middle_of("codex") - 4.0);
        assert_eq!(shown(), ["claude", "custom-test", "codex", "shell"]);

        // Dropped next to where it is, nothing moves and nothing is saved.
        wait_for_layout(&bar.group);
        *saved.borrow_mut() = None;
        drag_to(&bar.group, &button("codex"), middle_of("codex") + 20.0);
        assert_eq!(shown(), ["claude", "custom-test", "codex", "shell"]);
        assert!(saved.borrow().is_none());

        // A bar built again takes the saved order; a launcher it does not name
        // (added since) follows.
        let saved_order = bar.order();
        let again = HarnessBar::new(Rc::new(|_| {}), Rc::new(|_: &gtk4::Button, _: &str| false));
        let newer = CustomButton { id: "custom-new".into(), name: "New".into(), icon: "🆕".into() };
        again.apply(&HarnessState {
            keys: vec!["claude".into(), "codex".into(), "shell".into(), "custom-test".into(), "custom-new".into()],
            custom: vec![custom, newer],
            ready: true,
        });
        again.set_order(&saved_order);
        let order = again.order();
        assert_eq!(&order[..order.len() - 1], saved_order.as_slice());
        assert_eq!(order.last().map(String::as_str), Some("custom-new"));
        let mut children = Vec::new();
        let mut child = again.group.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            children.push(widget);
        }
        let buttons: Vec<gtk4::Widget> = again.buttons().into_iter().map(|(_, b)| b.upcast()).collect();
        assert_eq!(children, buttons, "the bar shows the launchers in that order");

        // Extra items added via `add_extra_item` participate in drag/drop and `set_order`
        // without being hidden or removed by `apply`.
        let extra = gtk4::Button::with_label("Local AI");
        extra.set_visible(true);
        again.add_extra_item("local-ai", &extra);
        again.enable_reorder(Rc::new({
            let saved = Rc::clone(&saved);
            move |order| *saved.borrow_mut() = Some(order)
        }));
        let win2 = gtk4::Window::new();
        win2.set_child(Some(&again.group));
        win2.present();
        wait_for_layout(&again.group);
        *saved.borrow_mut() = None;
        assert!(drag_to(&again.group, &extra, -40.0).marked);
        let shown_with_extra = || -> Vec<String> {
            again
                .order()
                .into_iter()
                .filter(|k| again.offered(k) || k == "local-ai")
                .collect()
        };
        assert_eq!(shown_with_extra().first().map(String::as_str), Some("local-ai"));
        assert_eq!(saved.borrow().as_ref(), Some(&again.order()));
        again.apply(&HarnessState {
            keys: vec!["claude".into(), "codex".into()],
            custom: Vec::new(),
            ready: true,
        });
        assert!(extra.get_visible(), "apply must not hide extra items");
        assert_eq!(shown_with_extra(), ["local-ai", "claude", "codex"]);
        win2.close();
        window.close();
    }

    #[test]
    fn bar_inner() {
        if !crate::gtk_test::is_child() {
            return;
        }
        gtk4::init().unwrap();
        let relaunches = Rc::new(RefCell::new(Vec::new()));
        let bar = HarnessBar::new(
            Rc::new({
                let relaunches = Rc::clone(&relaunches);
                move |key: &str| relaunches.borrow_mut().push(key.to_string())
            }),
            Rc::new(|_: &gtk4::Button, _: &str| false),
        );
        // Nothing is offered before a source has said what it can run.
        assert!(!bar.offered("shell") && !bar.sensitive("shell"));

        bar.apply(&HarnessState {
            keys: vec!["shell".into()],
            custom: vec![],
            ready: true,
        });
        assert!(bar.offered("shell") && bar.sensitive("shell"));
        bar.apply(&HarnessState {
            keys: vec!["shell".into(), "custom-test".into()],
            custom: vec![CustomButton { id: "custom-test".into(), name: "My CLI".into(), icon: "🧭".into() }],
            ready: true,
        });
        assert!(bar.offered("custom-test") && bar.sensitive("custom-test"));
        let custom = bar.buttons().into_iter().find(|(key, _)| key == "custom-test").unwrap().1;
        assert_eq!(bar.caption_text("custom-test").as_deref(), Some("🧭 My CLI"));
        custom.emit_clicked();
        assert_eq!(relaunches.borrow().last().map(String::as_str), Some("custom-test"));
        bar.apply(&HarnessState { keys: vec!["shell".into()], custom: vec![], ready: true });
        assert!(!bar.offered("custom-test"));
        // A harness the source does not list is not offered at all.
        assert!(!bar.offered("claude"));

        // One click, one launch, through the source's own callback.
        bar.buttons()
            .iter()
            .find(|(key, _)| key == "shell")
            .unwrap()
            .1
            .emit_clicked();
        assert_eq!(relaunches.borrow().as_slice(), ["custom-test".to_string(), "shell".to_string()]);

        // A source that cannot accept a click keeps the bar inert, and an
        // in-flight launch closes the door on a second one.
        bar.apply(&HarnessState {
            keys: vec!["shell".into()],
            custom: vec![],
            ready: false,
        });
        assert!(bar.offered("shell") && !bar.sensitive("shell"));
        bar.apply(&HarnessState {
            keys: vec!["shell".into()],
            custom: vec![],
            ready: true,
        });
        bar.set_busy(true);
        assert!(!bar.sensitive("shell") && bar.note.text() == "Launching…");
        bar.set_busy(false);
        assert!(bar.sensitive("shell"));

        // A refusal stays visible while it is shown, instead of being wiped by
        // whatever the next snapshot says, and carries its tone's theme class.
        let refusal = crate::command_feedback::for_workspace(
            crate::command_feedback::WorkspaceAction::Create,
            crate::command_feedback::Outcome::Rejected("unsupported_harness"),
        )
        .unwrap();
        bar.flash(refusal);
        bar.note("Update SUPER DESKTOP on that PC");
        assert!(bar.note.text().contains("does not offer"));
        assert!(bar.note.has_css_class("term-notice-error"));
        // The next attempt replaces it, and the tone goes with it.
        bar.starting("Launching Claude…");
        assert!(bar.note.text().contains("Launching"));
        assert!(!bar.note.has_css_class("term-notice-error"));

        // A key without a built-in launcher (the removed "t3code", left in an
        // old selection) gets no button, empty or otherwise.
        let before = bar.buttons().len();
        bar.apply(&HarnessState { keys: vec!["t3code".into(), "shell".into()], custom: vec![], ready: true });
        assert_eq!(bar.buttons().len(), before);
        assert!(!bar.offered("t3code"));
        assert_eq!(bar.buttons().iter().filter(|(_, button)| button.is_visible()).count(), 1);

        // An empty state describes a workspace that offers nothing.
        bar.apply(&HarnessState::none());
        assert!(!bar.offered("shell"));
    }
}
