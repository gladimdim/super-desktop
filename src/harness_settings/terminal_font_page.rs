use super::*;
use crate::state::{
    TerminalAntialias, TerminalContrast, TerminalCursorBlink, TerminalCursorShape,
    TerminalFontConfig, TerminalFontWeight, TerminalHintStyle,
};
use crate::terminal_font::{
    active_monitor_key, apply_config_to_vte, apply_vte_colors_for_config, diff_summary,
    find_snapped_font_size, list_monospace_families, measure_pixel_snap, widget_surface_scale,
    DEFAULT_FONT_SIZE, DEFAULT_PADDING_PX, FONT_SIZE_STEP, MAX_CELL_HEIGHT, MAX_CELL_WIDTH,
    MAX_FONT_SIZE, MAX_PADDING_PX, MAX_WEIGHT_VARIATION, MIN_CELL_HEIGHT, MIN_CELL_WIDTH,
    MIN_FONT_SIZE, MIN_PADDING_PX, MIN_WEIGHT_VARIATION, WEIGHT_VARIATION_STEP,
};
use vte4::prelude::*;

const PREVIEW_SAMPLE: &[u8] = b"\x1b[38;2;115;111;107m// src/terminal_font.rs\x1b[0m\r\n\
\x1b[1;38;2;186;157;202mpub fn\x1b[0m \x1b[38;2;132;172;210mrender\x1b[0m\
(px: \x1b[38;2;232;196;132mf64\x1b[0m) -> \x1b[38;2;158;194;146mbool\x1b[0m {\r\n\
  px >= 1.0 && 0O1lI != 10\r\n\
}\r\n\
\x1b[38;2;114;186;197m\xe2\x94\x8c\xe2\x94\x80\xe2\x94\xac\xe2\x94\x80\xe2\x94\x90\x1b[0m \
\x1b[1;32m\xe2\x9c\x93 1003 passed\x1b[0m\r\n\
\x1b[38;2;114;186;197m\xe2\x94\x94\xe2\x94\x80\xe2\x94\xb4\xe2\x94\x80\xe2\x94\x98\x1b[0m \
\xd0\x9f\xd1\x80\xd0\xb8\xd0\xb2\xd1\x96\xd1\x82 4K!";

fn build_preview_vte(class: &str) -> (Box, vte4::Terminal) {
    let frame = Box::new(Orientation::Vertical, 0);
    frame.add_css_class("term-preview-box");
    frame.set_hexpand(true);

    let term = vte4::Terminal::new();
    term.add_css_class("term-vte");
    term.add_css_class(class);
    term.set_size(34, 6);
    term.set_scrollback_lines(0);
    term.set_input_enabled(false);
    term.set_can_focus(false);
    term.set_focusable(false);
    term.set_cursor_blink_mode(vte4::CursorBlinkMode::Off);
    term.feed(PREVIEW_SAMPLE);

    let scroll = gtk4::ScrolledWindow::new();
    scroll.set_policy(gtk4::PolicyType::External, gtk4::PolicyType::External);
    scroll.set_min_content_width(240);
    scroll.set_min_content_height(112);
    scroll.set_hexpand(true);
    scroll.set_child(Some(&term));
    frame.append(&scroll);
    (frame, term)
}

fn caption_with_diff(parent: &Box, caption: &str, diff_class: &str) -> Label {
    let row = Box::new(Orientation::Horizontal, 8);
    let label = Label::new(Some(caption));
    label.add_css_class("launcher-status-text");
    label.set_xalign(0.0);
    label.set_hexpand(true);
    row.append(&label);

    let diff = Label::new(None);
    diff.add_css_class("terminal-setting-diff");
    diff.add_css_class(diff_class);
    diff.set_xalign(1.0);
    diff.set_visible(false);
    row.append(&diff);

    parent.append(&row);
    diff
}

fn build_choice_rows<T: Copy + PartialEq + 'static>(
    parent: &Box,
    caption: &str,
    diff_class: &str,
    rows: &[&[(T, &'static str)]],
    on_pick: impl Fn(T) + 'static,
) -> (Rc<Vec<(T, Button)>>, Label) {
    let diff = caption_with_diff(parent, caption, diff_class);
    let on_pick = Rc::new(on_pick);
    let mut all_buttons = Vec::new();
    for chunk in rows {
        let row = Box::new(Orientation::Horizontal, 6);
        row.add_css_class("launcher-actions");
        for &(value, text) in *chunk {
            let button = Button::with_label(text);
            button.add_css_class("launcher-btn");
            row.append(&button);
            let on_pick = Rc::clone(&on_pick);
            button.connect_clicked(move |_| on_pick(value));
            all_buttons.push((value, button));
        }
        parent.append(&row);
    }
    (Rc::new(all_buttons), diff)
}

fn build_switch_row(
    parent: &Box,
    title: &str,
    class: &str,
    diff_class: Option<&str>,
    syncing: &Rc<Cell<bool>>,
    on_toggle: impl Fn(bool) + 'static,
) -> (gtk4::Switch, Option<Label>) {
    let row = Box::new(Orientation::Horizontal, 10);
    let label = Label::new(Some(title));
    label.set_hexpand(true);
    label.set_xalign(0.0);
    label.set_wrap(true);
    row.append(&label);

    let diff = diff_class.map(|dc| {
        let d = Label::new(None);
        d.add_css_class("terminal-setting-diff");
        d.add_css_class(dc);
        d.set_valign(Align::Center);
        d.set_visible(false);
        row.append(&d);
        d
    });

    let toggle = gtk4::Switch::new();
    toggle.add_css_class(class);
    toggle.set_valign(Align::Center);
    row.append(&toggle);
    parent.append(&row);

    let syncing = Rc::clone(syncing);
    toggle.connect_active_notify(move |sw| {
        if syncing.get() {
            return;
        }
        on_toggle(sw.is_active());
    });
    (toggle, diff)
}

fn update_diff(label: &Label, text: Option<String>) {
    match text {
        Some(value) => {
            label.set_text(&value);
            label.set_visible(true);
        }
        None => {
            label.set_text("");
            label.set_visible(false);
        }
    }
}

fn apply_preview_padding(term: &vte4::Terminal, padding_px: u8) {
    let p = i32::from(padding_px.min(MAX_PADDING_PX));
    term.set_margin_top(p);
    term.set_margin_bottom(p);
    term.set_margin_start(p);
    term.set_margin_end(p);
}

type FontEdit = std::boxed::Box<dyn FnOnce(&mut TerminalFontConfig)>;
type PresetBuilder = fn(&TerminalFontConfig) -> TerminalFontConfig;

/// Settings → Terminal font: staged draft editing with side-by-side Current vs After
/// real VTE previews, physical-pixel snap readout, 3-step A/B eye test, panel/eye
/// comfort controls, per-setting `current → after` diffs, and Apply/Discard.
pub(in crate::harness_settings) fn terminal_font_page(
    state: &Rc<RefCell<AppState>>,
    on_change: &Rc<dyn Fn(TerminalFontConfig)>,
) -> (Box, Rc<dyn Fn()>) {
    let page = Box::new(Orientation::Vertical, 0);
    page.add_css_class("harness-page");
    page.set_hexpand(true);
    page.set_vexpand(true);

    let sticky_top = Box::new(Orientation::Vertical, 0);
    sticky_top.add_css_class("terminal-font-sticky-top");
    page.append(&sticky_top);

    let controls_root = settings_page_root();
    controls_root.add_css_class("terminal-font-controls-body");

    let syncing = Rc::new(Cell::new(false));
    let draft = Rc::new(RefCell::new(state.borrow().terminal_font.normalized()));
    let paint_slot: RefreshSlot = Rc::new(RefCell::new(None));

    let edit_draft: Rc<dyn Fn(FontEdit)> = Rc::new({
        let draft = Rc::clone(&draft);
        let paint_slot = Rc::downgrade(&paint_slot);
        move |edit: FontEdit| {
            {
                let mut cfg = draft.borrow_mut();
                edit(&mut cfg);
                *cfg = cfg.normalized();
            }
            run_refresh(&paint_slot);
        }
    });

    // 1. Live preview (sticky at top: Current vs After + pixel snap + A/B Eye Test + Apply / Discard)
    let (_, preview_body) = section_card(&sticky_top, "", "Live preview");
    let preview_pair = Box::new(Orientation::Horizontal, 10);
    preview_pair.add_css_class("terminal-preview-pair");
    preview_pair.set_homogeneous(true);

    let current_col = Box::new(Orientation::Vertical, 4);
    let current_title = Label::new(Some("Current (active)"));
    current_title.add_css_class("terminal-preview-pane-title");
    current_title.set_xalign(0.0);
    let (current_frame, current_vte) = build_preview_vte("terminal-preview-vte-current");
    current_col.append(&current_title);
    current_col.append(&current_frame);

    let after_col = Box::new(Orientation::Vertical, 4);
    let after_title = Label::new(Some("After changes (unchanged)"));
    after_title.add_css_class("terminal-preview-pane-title");
    after_title.set_xalign(0.0);
    let (after_frame, after_vte) = build_preview_vte("terminal-preview-vte-after");
    after_col.append(&after_title);
    after_col.append(&after_frame);

    preview_pair.append(&current_col);
    preview_pair.append(&after_col);
    preview_body.append(&preview_pair);

    let snap_row = Box::new(Orientation::Horizontal, 8);
    snap_row.add_css_class("launcher-actions");
    let snap_readout = Label::new(None);
    snap_readout.add_css_class("launcher-hint");
    snap_readout.add_css_class("terminal-pixel-snap-readout");
    snap_readout.set_xalign(0.0);
    snap_readout.set_hexpand(true);
    let btn_snap_size = Button::with_label("Snap size");
    btn_snap_size.add_css_class("launcher-btn");
    btn_snap_size.add_css_class("terminal-font-snap-btn");
    let btn_eye_test = Button::with_label("A/B Eye Test");
    btn_eye_test.add_css_class("launcher-btn");
    btn_eye_test.add_css_class("terminal-eye-test-open-btn");
    snap_row.append(&snap_readout);
    snap_row.append(&btn_snap_size);
    snap_row.append(&btn_eye_test);
    preview_body.append(&snap_row);

    let eye_wizard = super::terminal_font_wizard::build_eye_test_wizard(Rc::new({
        let edit_draft = Rc::clone(&edit_draft);
        move |picked| {
            edit_draft(std::boxed::Box::new(move |cfg| *cfg = picked));
        }
    }));
    preview_body.append(&eye_wizard.root);

    eye_wizard.root.connect_visible_notify({
        let preview_pair = preview_pair.clone();
        move |wizard| {
            preview_pair.set_visible(!wizard.is_visible());
        }
    });

    btn_eye_test.connect_clicked({
        let draft = Rc::clone(&draft);
        let open = Rc::clone(&eye_wizard.open);
        let close = Rc::clone(&eye_wizard.close);
        let wizard_root = eye_wizard.root.clone();
        move |_| {
            if wizard_root.is_visible() {
                close();
            } else {
                open(draft.borrow().normalized());
            }
        }
    });

    btn_snap_size.connect_clicked({
        let after_vte = after_vte.clone();
        let draft = Rc::clone(&draft);
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            let scale = widget_surface_scale(&after_vte);
            let theme = crate::theme::current_theme();
            let cur = draft.borrow().normalized();
            if let Some(snapped) = find_snapped_font_size(&cur, &theme, scale) {
                edit_draft(std::boxed::Box::new(move |cfg| cfg.font_size = snapped));
            }
        }
    });

    let pending_bar = Box::new(Orientation::Horizontal, 8);
    pending_bar.add_css_class("terminal-pending-bar");
    pending_bar.add_css_class("launcher-actions");

    let pending_summary = Label::new(Some("No pending changes"));
    pending_summary.add_css_class("launcher-hint");
    pending_summary.add_css_class("terminal-pending-summary");
    pending_summary.set_xalign(0.0);
    pending_summary.set_hexpand(true);
    pending_summary.set_wrap(true);
    pending_bar.append(&pending_summary);

    let btn_discard = Button::with_label("Discard");
    btn_discard.add_css_class("launcher-btn");
    btn_discard.add_css_class("terminal-font-discard-btn");
    btn_discard.set_sensitive(false);

    let btn_apply = Button::with_label("Apply");
    btn_apply.add_css_class("launcher-btn");
    btn_apply.add_css_class("terminal-font-apply-btn");
    btn_apply.set_sensitive(false);

    pending_bar.append(&btn_discard);
    pending_bar.append(&btn_apply);
    preview_body.append(&pending_bar);

    btn_discard.connect_clicked({
        let state = Rc::clone(state);
        let draft = Rc::clone(&draft);
        let paint_slot = Rc::downgrade(&paint_slot);
        move |_| {
            *draft.borrow_mut() = state.borrow().terminal_font.normalized();
            run_refresh(&paint_slot);
        }
    });

    btn_apply.connect_clicked({
        let state = Rc::clone(state);
        let draft = Rc::clone(&draft);
        let on_change = Rc::clone(on_change);
        let paint_slot = Rc::downgrade(&paint_slot);
        move |_| {
            let committed = draft.borrow().normalized();
            let is_unchanged = {
                let st = state.borrow();
                diff_summary(&st.terminal_font, &committed, &crate::theme::current_theme())
                    .is_empty()
            };
            if is_unchanged {
                run_refresh(&paint_slot);
                return;
            }
            *draft.borrow_mut() = committed.clone();
            state.borrow_mut().terminal_font = committed.clone();
            on_change(committed);
            run_refresh(&paint_slot);
        }
    });

    // 2. Panel & crispness presets (2 rows of 3)
    let (_, preset_body) = section_card(&controls_root, "", "Panel & crispness presets");
    let preset_groups: [&[(&str, &str, PresetBuilder)]; 2] = [
        &[
            ("Crisp 4K", "terminal-preset-crisp-4k", TerminalFontConfig::crisp_4k),
            ("QD-OLED", "terminal-preset-qd-oled", TerminalFontConfig::qd_oled),
            ("IPS LCD", "terminal-preset-lcd-subpixel", TerminalFontConfig::ips_lcd),
        ],
        &[
            ("4K Retina", "terminal-preset-smooth-retina", TerminalFontConfig::retina_4k),
            ("Sharp Grid", "terminal-preset-sharp-grid", TerminalFontConfig::sharp_grid),
            ("System", "terminal-preset-system", TerminalFontConfig::system_default),
        ],
    ];
    let mut preset_buttons_vec: Vec<(PresetBuilder, Button)> = Vec::new();
    for group in preset_groups {
        let row = Box::new(Orientation::Horizontal, 6);
        row.add_css_class("launcher-actions");
        for &(label, class, builder) in group {
            let btn = Button::with_label(label);
            btn.add_css_class("launcher-btn");
            btn.add_css_class(class);
            row.append(&btn);
            let edit_draft = Rc::clone(&edit_draft);
            btn.connect_clicked(move |_| {
                edit_draft(std::boxed::Box::new(move |cfg| *cfg = builder(cfg)));
            });
            preset_buttons_vec.push((builder, btn));
        }
        preset_body.append(&row);
    }
    let preset_buttons = Rc::new(preset_buttons_vec);
    preset_body.append(&hint(
        "QD-OLED reduces color fringing & halation; IPS LCD uses RGB subpixel edges; Crisp 4K fits mixed 1.25×/1.5× setups.",
    ));

    // 3. Font, fallback & size
    let (_, font_body) = section_card(&controls_root, "", "Font, fallback & size");
    let installed_families = list_monospace_families();

    let diff_family = caption_with_diff(&font_body, "Primary font family", "diff-font-family");
    let mut family_choices: Vec<Option<String>> = vec![None];
    let mut family_labels: Vec<String> = vec![format!(
        "System default ({})",
        crate::theme::current_theme().font_family
    )];
    for fam in &installed_families {
        family_labels.push(fam.clone());
        family_choices.push(Some(fam.clone()));
    }
    let family_refs: Vec<&str> = family_labels.iter().map(String::as_str).collect();
    let family_dropdown = gtk4::DropDown::new(
        Some(gtk4::StringList::new(&family_refs)),
        None::<gtk4::Expression>,
    );
    family_dropdown.add_css_class("terminal-font-family-dropdown");
    font_body.append(&family_dropdown);
    family_dropdown.connect_selected_notify({
        let choices = family_choices.clone();
        let syncing = Rc::clone(&syncing);
        let edit_draft = Rc::clone(&edit_draft);
        move |dd| {
            if syncing.get() {
                return;
            }
            let picked = choices.get(dd.selected() as usize).cloned().flatten();
            edit_draft(std::boxed::Box::new(move |cfg| cfg.font_family = picked));
        }
    });

    let diff_fallback = caption_with_diff(&font_body, "Icon / fallback font", "diff-fallback-family");
    let mut fallback_choices: Vec<Option<String>> = vec![None];
    let mut fallback_labels: Vec<String> = vec!["None (fontconfig fallback)".to_string()];
    for fam in &installed_families {
        fallback_labels.push(fam.clone());
        fallback_choices.push(Some(fam.clone()));
    }
    let fallback_refs: Vec<&str> = fallback_labels.iter().map(String::as_str).collect();
    let fallback_dropdown = gtk4::DropDown::new(
        Some(gtk4::StringList::new(&fallback_refs)),
        None::<gtk4::Expression>,
    );
    fallback_dropdown.add_css_class("terminal-fallback-family-dropdown");
    font_body.append(&fallback_dropdown);
    fallback_dropdown.connect_selected_notify({
        let choices = fallback_choices.clone();
        let syncing = Rc::clone(&syncing);
        let edit_draft = Rc::clone(&edit_draft);
        move |dd| {
            if syncing.get() {
                return;
            }
            let picked = choices.get(dd.selected() as usize).cloned().flatten();
            edit_draft(std::boxed::Box::new(move |cfg| cfg.fallback_font_family = picked));
        }
    });

    let diff_size = caption_with_diff(&font_body, "Card font size", "diff-font-size");
    let size_row = Box::new(Orientation::Horizontal, 8);
    size_row.add_css_class("launcher-actions");
    let btn_size_down = Button::with_label("−");
    btn_size_down.add_css_class("launcher-btn");
    btn_size_down.add_css_class("terminal-font-size-down");
    let size_value = Label::new(None);
    size_value.add_css_class("launcher-status-text");
    size_value.set_hexpand(true);
    size_value.set_xalign(0.5);
    let btn_size_up = Button::with_label("+");
    btn_size_up.add_css_class("launcher-btn");
    btn_size_up.add_css_class("terminal-font-size-up");
    let btn_size_reset = Button::with_label("Reset");
    btn_size_reset.add_css_class("launcher-btn");
    size_row.append(&btn_size_down);
    size_row.append(&size_value);
    size_row.append(&btn_size_up);
    size_row.append(&btn_size_reset);
    font_body.append(&size_row);

    btn_size_down.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| {
                cfg.font_size = (cfg.font_size - FONT_SIZE_STEP).max(MIN_FONT_SIZE);
            }));
        }
    });
    btn_size_up.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| {
                cfg.font_size = (cfg.font_size + FONT_SIZE_STEP).min(MAX_FONT_SIZE);
            }));
        }
    });
    btn_size_reset.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| cfg.font_size = DEFAULT_FONT_SIZE));
        }
    });

    let diff_expanded_size = caption_with_diff(&font_body, "Expanded font size", "diff-expanded-size");
    let exp_row = Box::new(Orientation::Horizontal, 8);
    exp_row.add_css_class("launcher-actions");
    let btn_exp_down = Button::with_label("−");
    btn_exp_down.add_css_class("launcher-btn");
    btn_exp_down.add_css_class("terminal-expanded-size-down");
    let exp_value = Label::new(None);
    exp_value.add_css_class("launcher-status-text");
    exp_value.set_hexpand(true);
    exp_value.set_xalign(0.5);
    let btn_exp_up = Button::with_label("+");
    btn_exp_up.add_css_class("launcher-btn");
    btn_exp_up.add_css_class("terminal-expanded-size-up");
    let btn_exp_auto = Button::with_label("Auto (+1 pt)");
    btn_exp_auto.add_css_class("launcher-btn");
    btn_exp_auto.add_css_class("terminal-expanded-size-auto");
    exp_row.append(&btn_exp_down);
    exp_row.append(&exp_value);
    exp_row.append(&btn_exp_up);
    exp_row.append(&btn_exp_auto);
    font_body.append(&exp_row);
    font_body.append(&hint("Tip: inside any terminal press Ctrl+=, Ctrl+- or Ctrl+0 to zoom live."));

    btn_exp_down.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| {
                let base = cfg
                    .expanded_font_size
                    .unwrap_or_else(|| (cfg.font_size + 1.0).min(MAX_FONT_SIZE));
                cfg.expanded_font_size = Some((base - FONT_SIZE_STEP).max(MIN_FONT_SIZE));
            }));
        }
    });
    btn_exp_up.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| {
                let base = cfg
                    .expanded_font_size
                    .unwrap_or_else(|| (cfg.font_size + 1.0).min(MAX_FONT_SIZE));
                cfg.expanded_font_size = Some((base + FONT_SIZE_STEP).min(MAX_FONT_SIZE));
            }));
        }
    });
    btn_exp_auto.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| cfg.expanded_font_size = None));
        }
    });

    let weight_items: Vec<(TerminalFontWeight, &'static str)> = TerminalFontWeight::ALL
        .iter()
        .map(|&w| (w, w.label()))
        .collect();
    let (weight_buttons, diff_weight) = build_choice_rows(
        &font_body,
        "Font weight",
        "diff-font-weight",
        &[&weight_items],
        {
            let edit_draft = Rc::clone(&edit_draft);
            move |weight| edit_draft(std::boxed::Box::new(move |cfg| cfg.font_weight = weight))
        },
    );

    let diff_wght = caption_with_diff(&font_body, "Variable font weight (wght)", "diff-weight-variation");
    let wght_row = Box::new(Orientation::Horizontal, 8);
    wght_row.add_css_class("launcher-actions");
    let btn_wght_down = Button::with_label("−");
    btn_wght_down.add_css_class("launcher-btn");
    btn_wght_down.add_css_class("terminal-wght-down");
    let wght_value = Label::new(None);
    wght_value.add_css_class("launcher-status-text");
    wght_value.set_hexpand(true);
    wght_value.set_xalign(0.5);
    let btn_wght_up = Button::with_label("+");
    btn_wght_up.add_css_class("launcher-btn");
    btn_wght_up.add_css_class("terminal-wght-up");
    let btn_wght_off = Button::with_label("Off");
    btn_wght_off.add_css_class("launcher-btn");
    wght_row.append(&btn_wght_down);
    wght_row.append(&wght_value);
    wght_row.append(&btn_wght_up);
    wght_row.append(&btn_wght_off);
    font_body.append(&wght_row);

    btn_wght_down.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| {
                let cur = cfg.weight_variation.unwrap_or(450);
                cfg.weight_variation = Some(cur.saturating_sub(WEIGHT_VARIATION_STEP).max(MIN_WEIGHT_VARIATION));
            }));
        }
    });
    btn_wght_up.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| {
                let cur = cfg.weight_variation.unwrap_or(425);
                cfg.weight_variation = Some((cur + WEIGHT_VARIATION_STEP).min(MAX_WEIGHT_VARIATION));
            }));
        }
    });
    btn_wght_off.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| cfg.weight_variation = None));
        }
    });

    // 4. Rendering, subpixel & OLED contrast
    let (_, render_body) = section_card(&controls_root, "", "Rendering, subpixel & OLED contrast");
    let hint_items: Vec<(TerminalHintStyle, &'static str)> = TerminalHintStyle::ALL
        .iter()
        .map(|&h| (h, h.label()))
        .collect();
    let (hint_buttons, diff_hint) = build_choice_rows(
        &render_body,
        "Hinting",
        "diff-hint-style",
        &[&hint_items],
        {
            let edit_draft = Rc::clone(&edit_draft);
            move |hint_style| edit_draft(std::boxed::Box::new(move |cfg| cfg.hint_style = hint_style))
        },
    );

    let aa_row_1 = [
        (TerminalAntialias::Gray, TerminalAntialias::Gray.label()),
        (TerminalAntialias::SubpixelRgb, TerminalAntialias::SubpixelRgb.label()),
        (TerminalAntialias::SubpixelBgr, TerminalAntialias::SubpixelBgr.label()),
    ];
    let aa_row_2 = [
        (TerminalAntialias::SubpixelVrgb, TerminalAntialias::SubpixelVrgb.label()),
        (TerminalAntialias::SubpixelVbgr, TerminalAntialias::SubpixelVbgr.label()),
        (TerminalAntialias::System, TerminalAntialias::System.label()),
    ];
    let (aa_buttons, diff_aa) = build_choice_rows(
        &render_body,
        "Antialiasing & subpixel layout",
        "diff-antialias",
        &[&aa_row_1, &aa_row_2],
        {
            let edit_draft = Rc::clone(&edit_draft);
            move |antialias| edit_draft(std::boxed::Box::new(move |cfg| cfg.antialias = antialias))
        },
    );

    let contrast_items: Vec<(TerminalContrast, &'static str)> = TerminalContrast::ALL
        .iter()
        .map(|&c| (c, c.label()))
        .collect();
    let (contrast_buttons, diff_contrast) = build_choice_rows(
        &render_body,
        "Anti-halation text contrast",
        "diff-contrast",
        &[&contrast_items],
        {
            let edit_draft = Rc::clone(&edit_draft);
            move |contrast| edit_draft(std::boxed::Box::new(move |cfg| cfg.contrast = contrast))
        },
    );

    let (sw_hint_metrics, diff_hint_metrics) = build_switch_row(
        &render_body,
        "Snap metrics to pixel grid (prevents horizontal blur on fractional scales)",
        "terminal-hint-metrics-toggle",
        Some("diff-hint-metrics"),
        &syncing,
        {
            let edit_draft = Rc::clone(&edit_draft);
            move |enabled| edit_draft(std::boxed::Box::new(move |cfg| cfg.hint_metrics = enabled))
        },
    );

    // 5. Cursor, spacing & shaping
    let (_, spacing_body) = section_card(&controls_root, "", "Cursor, spacing & shaping");
    let shape_items: Vec<(TerminalCursorShape, &'static str)> = TerminalCursorShape::ALL
        .iter()
        .map(|&s| (s, s.label()))
        .collect();
    let (cursor_shape_buttons, diff_cursor_shape) = build_choice_rows(
        &spacing_body,
        "Cursor shape",
        "diff-cursor-shape",
        &[&shape_items],
        {
            let edit_draft = Rc::clone(&edit_draft);
            move |shape| edit_draft(std::boxed::Box::new(move |cfg| cfg.cursor_shape = shape))
        },
    );

    let blink_items: Vec<(TerminalCursorBlink, &'static str)> = TerminalCursorBlink::ALL
        .iter()
        .map(|&b| (b, b.label()))
        .collect();
    let (cursor_blink_buttons, diff_cursor_blink) = build_choice_rows(
        &spacing_body,
        "Cursor blink",
        "diff-cursor-blink",
        &[&blink_items],
        {
            let edit_draft = Rc::clone(&edit_draft);
            move |blink| edit_draft(std::boxed::Box::new(move |cfg| cfg.cursor_blink = blink))
        },
    );

    let diff_padding = caption_with_diff(&spacing_body, "Inner terminal padding", "diff-padding-px");
    let pad_row = Box::new(Orientation::Horizontal, 8);
    pad_row.add_css_class("launcher-actions");
    let btn_pad_down = Button::with_label("−");
    btn_pad_down.add_css_class("launcher-btn");
    btn_pad_down.add_css_class("terminal-padding-down");
    let pad_value = Label::new(None);
    pad_value.add_css_class("launcher-status-text");
    pad_value.set_hexpand(true);
    pad_value.set_xalign(0.5);
    let btn_pad_up = Button::with_label("+");
    btn_pad_up.add_css_class("launcher-btn");
    btn_pad_up.add_css_class("terminal-padding-up");
    let btn_pad_reset = Button::with_label("Default");
    btn_pad_reset.add_css_class("launcher-btn");
    pad_row.append(&btn_pad_down);
    pad_row.append(&pad_value);
    pad_row.append(&btn_pad_up);
    pad_row.append(&btn_pad_reset);
    spacing_body.append(&pad_row);

    btn_pad_down.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| {
                cfg.padding_px = cfg.padding_px.saturating_sub(2).max(MIN_PADDING_PX);
            }));
        }
    });
    btn_pad_up.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| {
                cfg.padding_px = (cfg.padding_px + 2).min(MAX_PADDING_PX);
            }));
        }
    });
    btn_pad_reset.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| cfg.padding_px = DEFAULT_PADDING_PX));
        }
    });

    let diff_line = caption_with_diff(&spacing_body, "Line spacing", "diff-cell-height");
    let line_row = Box::new(Orientation::Horizontal, 8);
    line_row.add_css_class("launcher-actions");
    let btn_line_down = Button::with_label("−");
    btn_line_down.add_css_class("launcher-btn");
    let line_value = Label::new(None);
    line_value.add_css_class("launcher-status-text");
    line_value.set_hexpand(true);
    line_value.set_xalign(0.5);
    let btn_line_up = Button::with_label("+");
    btn_line_up.add_css_class("launcher-btn");
    line_row.append(&btn_line_down);
    line_row.append(&line_value);
    line_row.append(&btn_line_up);
    spacing_body.append(&line_row);

    btn_line_down.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| {
                cfg.cell_height_scale = (cfg.cell_height_scale - 0.05).max(MIN_CELL_HEIGHT);
            }));
        }
    });
    btn_line_up.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| {
                cfg.cell_height_scale = (cfg.cell_height_scale + 0.05).min(MAX_CELL_HEIGHT);
            }));
        }
    });

    let diff_width = caption_with_diff(&spacing_body, "Character spacing", "diff-cell-width");
    let width_row = Box::new(Orientation::Horizontal, 8);
    width_row.add_css_class("launcher-actions");
    let btn_width_down = Button::with_label("−");
    btn_width_down.add_css_class("launcher-btn");
    let width_value = Label::new(None);
    width_value.add_css_class("launcher-status-text");
    width_value.set_hexpand(true);
    width_value.set_xalign(0.5);
    let btn_width_up = Button::with_label("+");
    btn_width_up.add_css_class("launcher-btn");
    width_row.append(&btn_width_down);
    width_row.append(&width_value);
    width_row.append(&btn_width_up);
    spacing_body.append(&width_row);

    btn_width_down.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| {
                cfg.cell_width_scale = (cfg.cell_width_scale - 0.05).max(MIN_CELL_WIDTH);
            }));
        }
    });
    btn_width_up.connect_clicked({
        let edit_draft = Rc::clone(&edit_draft);
        move |_| {
            edit_draft(std::boxed::Box::new(|cfg| {
                cfg.cell_width_scale = (cfg.cell_width_scale + 0.05).min(MAX_CELL_WIDTH);
            }));
        }
    });

    let (sw_shaping, diff_shaping) = build_switch_row(
        &spacing_body,
        "HarfBuzz text shaping",
        "terminal-shaping-toggle",
        Some("diff-shaping"),
        &syncing,
        {
            let edit_draft = Rc::clone(&edit_draft);
            move |enabled| edit_draft(std::boxed::Box::new(move |cfg| cfg.enable_shaping = enabled))
        },
    );

    let (sw_bold_bright, diff_bold_bright) = build_switch_row(
        &spacing_body,
        "Render bold text with bright colors",
        "terminal-bold-bright-toggle",
        Some("diff-bold-bright"),
        &syncing,
        {
            let edit_draft = Rc::clone(&edit_draft);
            move |enabled| edit_draft(std::boxed::Box::new(move |cfg| cfg.bold_is_bright = enabled))
        },
    );

    // 6. Per-monitor profiles
    let (_, monitor_body) = section_card(&controls_root, "", "Per-monitor profiles");
    let (sw_per_monitor, _) = build_switch_row(
        &monitor_body,
        "Auto-switch profile per monitor & display scale",
        "terminal-per-monitor-toggle",
        None,
        &syncing,
        |_| {},
    );
    let monitor_status = Label::new(None);
    monitor_status.add_css_class("launcher-hint");
    monitor_status.add_css_class("terminal-per-monitor-status");
    monitor_status.set_xalign(0.0);
    monitor_status.set_wrap(true);
    let btn_clear_monitors = Button::with_label("Clear saved profiles");
    btn_clear_monitors.add_css_class("launcher-btn");
    btn_clear_monitors.add_css_class("terminal-per-monitor-clear");
    let mon_actions = Box::new(Orientation::Horizontal, 8);
    mon_actions.add_css_class("launcher-actions");
    mon_actions.append(&monitor_status);
    monitor_status.set_hexpand(true);
    mon_actions.append(&btn_clear_monitors);
    monitor_body.append(&mon_actions);

    btn_clear_monitors.connect_clicked({
        let state = Rc::clone(state);
        let paint_slot = Rc::downgrade(&paint_slot);
        move |_| {
            state.borrow_mut().monitor_terminal_fonts.clear();
            crate::state::save_state_async(state.borrow().clone());
            run_refresh(&paint_slot);
        }
    });

    sw_per_monitor.connect_active_notify({
        let state = Rc::clone(state);
        let syncing = Rc::clone(&syncing);
        let anchor = btn_clear_monitors.clone();
        let paint_slot = Rc::downgrade(&paint_slot);
        move |sw| {
            if syncing.get() {
                return;
            }
            let enabled = sw.is_active();
            let key = active_monitor_key(&anchor);
            {
                let mut st = state.borrow_mut();
                st.terminal_font_per_monitor = enabled;
                if enabled {
                    let cur = st.terminal_font.normalized();
                    st.monitor_terminal_fonts.entry(key).or_insert(cur);
                }
            }
            crate::state::save_state_async(state.borrow().clone());
            run_refresh(&paint_slot);
        }
    });

    let paint: Rc<dyn Fn()> = Rc::new({
        let state = Rc::clone(state);
        let draft = Rc::clone(&draft);
        let syncing = Rc::clone(&syncing);
        let family_choices = family_choices.clone();
        let fallback_choices = fallback_choices.clone();
        move || {
            syncing.set(true);
            let (active, per_monitor, monitor_count) = {
                let st = state.borrow();
                (
                    st.terminal_font.normalized(),
                    st.terminal_font_per_monitor,
                    st.monitor_terminal_fonts.len(),
                )
            };
            let cfg = draft.borrow().normalized();
            let theme = crate::theme::current_theme();

            let selected_idx = cfg
                .font_family
                .as_ref()
                .and_then(|fam| family_choices.iter().position(|c| c.as_ref() == Some(fam)))
                .unwrap_or(0);
            family_dropdown.set_selected(selected_idx as u32);

            let fb_idx = cfg
                .fallback_font_family
                .as_ref()
                .and_then(|fam| fallback_choices.iter().position(|c| c.as_ref() == Some(fam)))
                .unwrap_or(0);
            fallback_dropdown.set_selected(fb_idx as u32);

            size_value.set_text(&format!("{:.1} pt", cfg.font_size));
            exp_value.set_text(&match cfg.expanded_font_size {
                Some(v) => format!("{v:.1} pt"),
                None => format!("Auto ({:.1} pt)", (cfg.font_size + 1.0).min(MAX_FONT_SIZE)),
            });
            wght_value.set_text(&match cfg.weight_variation {
                Some(w) => format!("wght {w}"),
                None => "Off".to_string(),
            });
            pad_value.set_text(&format!("{} px", cfg.padding_px));
            line_value.set_text(&format!("{:.2}×", cfg.cell_height_scale));
            width_value.set_text(&format!("{:.2}×", cfg.cell_width_scale));

            for (weight, btn) in weight_buttons.iter() {
                paint_size_button(btn, *weight == cfg.font_weight);
            }
            for (hint_style, btn) in hint_buttons.iter() {
                paint_size_button(btn, *hint_style == cfg.hint_style);
            }
            for (aa, btn) in aa_buttons.iter() {
                paint_size_button(btn, *aa == cfg.antialias);
            }
            for (contrast, btn) in contrast_buttons.iter() {
                paint_size_button(btn, *contrast == cfg.contrast);
            }
            for (shape, btn) in cursor_shape_buttons.iter() {
                paint_size_button(btn, *shape == cfg.cursor_shape);
            }
            for (blink, btn) in cursor_blink_buttons.iter() {
                paint_size_button(btn, *blink == cfg.cursor_blink);
            }
            for (builder, btn) in preset_buttons.iter() {
                let target = builder(&cfg);
                paint_size_button(
                    btn,
                    cfg.hint_style == target.hint_style
                        && cfg.antialias == target.antialias
                        && cfg.hint_metrics == target.hint_metrics
                        && cfg.enable_shaping == target.enable_shaping
                        && cfg.contrast == target.contrast,
                );
            }

            if let Some(d) = diff_hint_metrics.as_ref() {
                update_diff(
                    d,
                    (active.hint_metrics != cfg.hint_metrics).then(|| {
                        format!(
                            "{} → {}",
                            if active.hint_metrics { "On" } else { "Off" },
                            if cfg.hint_metrics { "On" } else { "Off" }
                        )
                    }),
                );
            }
            if let Some(d) = diff_shaping.as_ref() {
                update_diff(
                    d,
                    (active.enable_shaping != cfg.enable_shaping).then(|| {
                        format!(
                            "{} → {}",
                            if active.enable_shaping { "On" } else { "Off" },
                            if cfg.enable_shaping { "On" } else { "Off" }
                        )
                    }),
                );
            }
            if let Some(d) = diff_bold_bright.as_ref() {
                update_diff(
                    d,
                    (active.bold_is_bright != cfg.bold_is_bright).then(|| {
                        format!(
                            "{} → {}",
                            if active.bold_is_bright { "On" } else { "Off" },
                            if cfg.bold_is_bright { "On" } else { "Off" }
                        )
                    }),
                );
            }

            sw_hint_metrics.set_active(cfg.hint_metrics);
            sw_shaping.set_active(cfg.enable_shaping);
            sw_bold_bright.set_active(cfg.bold_is_bright);
            sw_per_monitor.set_active(per_monitor);

            // Real side-by-side VTE previews: Current active vs After staged changes.
            apply_config_to_vte(&current_vte, &active, false, false, &theme);
            apply_vte_colors_for_config(&current_vte, &theme, &active);
            apply_preview_padding(&current_vte, active.padding_px);

            apply_config_to_vte(&after_vte, &cfg, false, false, &theme);
            apply_vte_colors_for_config(&after_vte, &theme, &cfg);
            apply_preview_padding(&after_vte, cfg.padding_px);

            let scale = widget_surface_scale(&after_vte);
            let snap = measure_pixel_snap(after_vte.char_width(), after_vte.char_height(), scale);
            if snap.char_w > 0 && snap.char_h > 0 {
                let status = if snap.exact { "exact" } else { "fractional" };
                snap_readout.set_text(&format!(
                    "Cell: {:.2}×{:.2} px @ {:.2}× ({status})",
                    snap.phys_w, snap.phys_h, snap.scale
                ));
            } else {
                snap_readout.set_text(&format!("Display scale: {scale:.2}×"));
            }

            let mon_key = active_monitor_key(&btn_clear_monitors);
            monitor_status.set_text(&format!(
                "Active monitor: {mon_key} · {monitor_count} saved profile(s)"
            ));
            btn_clear_monitors.set_sensitive(monitor_count > 0);

            // Per-setting current -> after diff labels.
            let fmt_fam = |c: &TerminalFontConfig| match &c.font_family {
                Some(f) => f.clone(),
                None => format!("System ({})", theme.font_family),
            };
            let fmt_opt_fam = |f: &Option<String>| f.clone().unwrap_or_else(|| "None".into());
            let fmt_exp = |v: Option<f64>| match v {
                Some(x) => format!("{x:.1} pt"),
                None => "Auto (+1 pt)".into(),
            };
            let fmt_wght = |w: Option<u16>| match w {
                Some(v) => format!("wght {v}"),
                None => "Off".into(),
            };

            update_diff(
                &diff_family,
                (active.font_family != cfg.font_family)
                    .then(|| format!("{} → {}", fmt_fam(&active), fmt_fam(&cfg))),
            );
            update_diff(
                &diff_fallback,
                (active.fallback_font_family != cfg.fallback_font_family).then(|| {
                    format!(
                        "{} → {}",
                        fmt_opt_fam(&active.fallback_font_family),
                        fmt_opt_fam(&cfg.fallback_font_family)
                    )
                }),
            );
            update_diff(
                &diff_size,
                ((active.font_size - cfg.font_size).abs() > 1e-6)
                    .then(|| format!("{:.1} pt → {:.1} pt", active.font_size, cfg.font_size)),
            );
            update_diff(
                &diff_expanded_size,
                (active.expanded_font_size != cfg.expanded_font_size).then(|| {
                    format!(
                        "{} → {}",
                        fmt_exp(active.expanded_font_size),
                        fmt_exp(cfg.expanded_font_size)
                    )
                }),
            );
            update_diff(
                &diff_weight,
                (active.font_weight != cfg.font_weight)
                    .then(|| format!("{} → {}", active.font_weight.label(), cfg.font_weight.label())),
            );
            update_diff(
                &diff_wght,
                (active.weight_variation != cfg.weight_variation).then(|| {
                    format!(
                        "{} → {}",
                        fmt_wght(active.weight_variation),
                        fmt_wght(cfg.weight_variation)
                    )
                }),
            );
            update_diff(
                &diff_hint,
                (active.hint_style != cfg.hint_style)
                    .then(|| format!("{} → {}", active.hint_style.label(), cfg.hint_style.label())),
            );
            update_diff(
                &diff_aa,
                (active.antialias != cfg.antialias)
                    .then(|| format!("{} → {}", active.antialias.label(), cfg.antialias.label())),
            );
            update_diff(
                &diff_contrast,
                (active.contrast != cfg.contrast)
                    .then(|| format!("{} → {}", active.contrast.label(), cfg.contrast.label())),
            );
            update_diff(
                &diff_cursor_shape,
                (active.cursor_shape != cfg.cursor_shape).then(|| {
                    format!(
                        "{} → {}",
                        active.cursor_shape.label(),
                        cfg.cursor_shape.label()
                    )
                }),
            );
            update_diff(
                &diff_cursor_blink,
                (active.cursor_blink != cfg.cursor_blink).then(|| {
                    format!(
                        "{} → {}",
                        active.cursor_blink.label(),
                        cfg.cursor_blink.label()
                    )
                }),
            );
            update_diff(
                &diff_padding,
                (active.padding_px != cfg.padding_px)
                    .then(|| format!("{} px → {} px", active.padding_px, cfg.padding_px)),
            );
            update_diff(
                &diff_line,
                ((active.cell_height_scale - cfg.cell_height_scale).abs() > 1e-6)
                    .then(|| format!("{:.2}× → {:.2}×", active.cell_height_scale, cfg.cell_height_scale)),
            );
            update_diff(
                &diff_width,
                ((active.cell_width_scale - cfg.cell_width_scale).abs() > 1e-6)
                    .then(|| format!("{:.2}× → {:.2}×", active.cell_width_scale, cfg.cell_width_scale)),
            );

            let diffs = diff_summary(&active, &cfg, &theme);
            let has_changes = !diffs.is_empty();
            btn_apply.set_sensitive(has_changes);
            btn_discard.set_sensitive(has_changes);
            if has_changes {
                btn_apply.add_css_class("launcher-btn-primary");
                after_col.add_css_class("terminal-preview-pane-after");
                after_title.set_text("After changes");
                let summary_parts: Vec<String> = diffs
                    .iter()
                    .take(3)
                    .map(|(k, a, b)| format!("{k}: {a} → {b}"))
                    .collect();
                let extra = if diffs.len() > 3 {
                    format!(" (+{} more)", diffs.len() - 3)
                } else {
                    String::new()
                };
                pending_summary.set_text(&format!(
                    "{} pending: {}{extra}",
                    diffs.len(),
                    summary_parts.join(" · ")
                ));
            } else {
                btn_apply.remove_css_class("launcher-btn-primary");
                after_col.remove_css_class("terminal-preview-pane-after");
                after_title.set_text("After changes (unchanged)");
                pending_summary.set_text("No pending changes");
            }

            syncing.set(false);
        }
    });

    *paint_slot.borrow_mut() = Some(Rc::clone(&paint));

    let refresh: Rc<dyn Fn()> = Rc::new({
        let state = Rc::clone(state);
        let draft = Rc::clone(&draft);
        let paint = Rc::clone(&paint);
        let keep_slot = Rc::clone(&paint_slot);
        move || {
            let _ = &keep_slot;
            *draft.borrow_mut() = state.borrow().terminal_font.normalized();
            paint();
        }
    });

    let controls_scroll = gtk4::ScrolledWindow::new();
    controls_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    controls_scroll.set_hexpand(true);
    controls_scroll.set_vexpand(true);
    controls_scroll.add_css_class("launcher-scroll");
    controls_scroll.add_css_class("terminal-font-controls-scroll");
    controls_scroll.set_child(Some(&controls_root));
    page.append(&controls_scroll);

    refresh();
    (page, refresh)
}
