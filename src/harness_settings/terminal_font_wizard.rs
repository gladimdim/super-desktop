use super::*;
use crate::state::{
    TerminalAntialias, TerminalContrast, TerminalCursorBlink, TerminalFontConfig,
    TerminalFontWeight, TerminalHintStyle,
};
use crate::terminal_font::{apply_config_to_vte, apply_vte_colors_for_config};
use vte4::prelude::*;

const WIZARD_SAMPLE: &[u8] = b"\x1b[38;2;115;111;107m// A/B eye calibration\x1b[0m\r\n\
\x1b[1;38;2;186;157;202mpub fn\x1b[0m \x1b[38;2;132;172;210mfocus\x1b[0m\
(px: \x1b[38;2;232;196;132mf64\x1b[0m) -> \x1b[38;2;158;194;146mbool\x1b[0m {\r\n\
  0O1lI != 10 && px >= 1.0\r\n\
}\r\n\
\x1b[1;32m\xe2\x9c\x93 1003 passed\x1b[0m \xc2\xb7 \xd0\x9f\xd1\x80\xd0\xb8\xd0\xb2\xd1\x96\xd1\x82 4K";

/// Inline 3-step A/B eye calibration widget inside Settings → Terminal font.
pub(in crate::harness_settings) struct EyeTestWizard {
    pub root: Box,
    pub open: Rc<dyn Fn(TerminalFontConfig)>,
    pub close: Rc<dyn Fn()>,
}

fn build_wizard_vte(class: &str) -> (Box, vte4::Terminal) {
    let frame = Box::new(Orientation::Vertical, 0);
    frame.add_css_class("term-preview-box");
    frame.set_hexpand(true);

    let term = vte4::Terminal::new();
    term.add_css_class("term-vte");
    term.add_css_class(class);
    term.set_size(28, 5);
    term.set_scrollback_lines(0);
    term.set_input_enabled(false);
    term.set_can_focus(false);
    term.set_focusable(false);
    term.set_cursor_blink_mode(vte4::CursorBlinkMode::Off);
    term.feed(WIZARD_SAMPLE);

    let scroll = gtk4::ScrolledWindow::new();
    scroll.set_policy(gtk4::PolicyType::External, gtk4::PolicyType::External);
    scroll.set_min_content_width(220);
    scroll.set_min_content_height(112);
    scroll.set_hexpand(true);
    scroll.set_child(Some(&term));
    frame.append(&scroll);
    (frame, term)
}

#[derive(Clone)]
struct WizardStepSpec {
    title: &'static str,
    label_a: &'static str,
    label_b: &'static str,
    label_c: Option<&'static str>,
    opt_a: fn(&TerminalFontConfig) -> TerminalFontConfig,
    opt_b: fn(&TerminalFontConfig) -> TerminalFontConfig,
    opt_c: Option<fn(&TerminalFontConfig) -> TerminalFontConfig>,
}

const STEPS: [WizardStepSpec; 3] = [
    WizardStepSpec {
        title: "A/B Eye Test · Step 1 of 3 — Hinting & Pixel Grid",
        label_a: "A: Slight Hint (balanced)",
        label_b: "B: Full Hint (sharpest grid)",
        label_c: Some("Use Unhinted (2× Retina)"),
        opt_a: |c| TerminalFontConfig {
            hint_style: TerminalHintStyle::Slight,
            hint_metrics: true,
            enable_shaping: true,
            ..c.clone()
        },
        opt_b: |c| TerminalFontConfig {
            hint_style: TerminalHintStyle::Full,
            hint_metrics: true,
            enable_shaping: true,
            ..c.clone()
        },
        opt_c: Some(|c| TerminalFontConfig {
            hint_style: TerminalHintStyle::None,
            hint_metrics: false,
            enable_shaping: true,
            ..c.clone()
        }),
    },
    WizardStepSpec {
        title: "A/B Eye Test · Step 2 of 3 — Edge Smoothing",
        label_a: "A: Grayscale (OLED / 4K)",
        label_b: "B: Subpixel RGB (IPS / VA LCD)",
        label_c: None,
        opt_a: |c| TerminalFontConfig {
            antialias: TerminalAntialias::Gray,
            ..c.clone()
        },
        opt_b: |c| TerminalFontConfig {
            antialias: TerminalAntialias::SubpixelRgb,
            ..c.clone()
        },
        opt_c: None,
    },
    WizardStepSpec {
        title: "A/B Eye Test · Step 3 of 3 — Dark-Mode Comfort",
        label_a: "A: Crisp 100% + Regular",
        label_b: "B: Soft OLED + Medium + Blink Off",
        label_c: None,
        opt_a: |c| TerminalFontConfig {
            contrast: TerminalContrast::Crisp,
            font_weight: TerminalFontWeight::Regular,
            cursor_blink: TerminalCursorBlink::System,
            ..c.clone()
        },
        opt_b: |c| TerminalFontConfig {
            contrast: TerminalContrast::SoftOled,
            font_weight: TerminalFontWeight::Medium,
            cursor_blink: TerminalCursorBlink::Off,
            ..c.clone()
        },
        opt_c: None,
    },
];

pub(in crate::harness_settings) fn build_eye_test_wizard(
    on_complete: Rc<dyn Fn(TerminalFontConfig)>,
) -> EyeTestWizard {
    let root = Box::new(Orientation::Vertical, 8);
    root.add_css_class("term-preview-box");
    root.add_css_class("terminal-eye-test-wizard");
    root.set_margin_top(6);
    root.set_visible(false);

    let step_label = Label::new(None);
    step_label.add_css_class("launcher-status-text");
    step_label.set_xalign(0.0);
    root.append(&step_label);

    let pair = Box::new(Orientation::Horizontal, 10);
    pair.set_homogeneous(true);

    let col_a = Box::new(Orientation::Vertical, 4);
    let title_a = Label::new(None);
    title_a.add_css_class("terminal-preview-pane-title");
    title_a.set_xalign(0.0);
    let (frame_a, vte_a) = build_wizard_vte("terminal-eye-test-vte-a");
    col_a.append(&title_a);
    col_a.append(&frame_a);

    let col_b = Box::new(Orientation::Vertical, 4);
    let title_b = Label::new(None);
    title_b.add_css_class("terminal-preview-pane-title");
    title_b.set_xalign(0.0);
    let (frame_b, vte_b) = build_wizard_vte("terminal-eye-test-vte-b");
    col_b.append(&title_b);
    col_b.append(&frame_b);

    pair.append(&col_a);
    pair.append(&col_b);
    root.append(&pair);

    let actions = Box::new(Orientation::Horizontal, 8);
    actions.add_css_class("launcher-actions");
    let btn_pick_a = Button::with_label("Pick A");
    btn_pick_a.add_css_class("launcher-btn");
    btn_pick_a.add_css_class("terminal-eye-test-pick-a");
    let btn_pick_b = Button::with_label("Pick B");
    btn_pick_b.add_css_class("launcher-btn");
    btn_pick_b.add_css_class("terminal-eye-test-pick-b");
    let btn_pick_c = Button::with_label("Unhinted");
    btn_pick_c.add_css_class("launcher-btn");
    btn_pick_c.add_css_class("terminal-eye-test-pick-c");
    let btn_cancel = Button::with_label("Cancel");
    btn_cancel.add_css_class("launcher-btn");
    actions.append(&btn_pick_a);
    actions.append(&btn_pick_b);
    actions.append(&btn_pick_c);
    actions.append(&btn_cancel);
    root.append(&actions);

    let step_idx = Rc::new(Cell::new(0usize));
    let working = Rc::new(RefCell::new(TerminalFontConfig::default()));

    let render_step: Rc<dyn Fn()> = Rc::new({
        let step_idx = Rc::clone(&step_idx);
        let working = Rc::clone(&working);
        let step_label = step_label.clone();
        let title_a = title_a.clone();
        let title_b = title_b.clone();
        let btn_pick_c = btn_pick_c.clone();
        let vte_a = vte_a.clone();
        let vte_b = vte_b.clone();
        move || {
            let spec = &STEPS[step_idx.get().min(STEPS.len() - 1)];
            let base = working.borrow().normalized();
            let cfg_a = (spec.opt_a)(&base);
            let cfg_b = (spec.opt_b)(&base);
            let theme = crate::theme::current_theme();

            step_label.set_text(spec.title);
            title_a.set_text(spec.label_a);
            title_b.set_text(spec.label_b);
            if let Some(c_label) = spec.label_c {
                btn_pick_c.set_label(c_label);
                btn_pick_c.set_visible(true);
            } else {
                btn_pick_c.set_visible(false);
            }

            apply_config_to_vte(&vte_a, &cfg_a, false, false, &theme);
            apply_vte_colors_for_config(&vte_a, &theme, &cfg_a);
            apply_config_to_vte(&vte_b, &cfg_b, false, false, &theme);
            apply_vte_colors_for_config(&vte_b, &theme, &cfg_b);
        }
    });

    let choose = |choice: usize| {
        let root_ref = root.clone();
        let step_idx = Rc::clone(&step_idx);
        let working = Rc::clone(&working);
        let render_step = Rc::clone(&render_step);
        let on_complete = Rc::clone(&on_complete);
        move |_: &Button| {
            let idx = step_idx.get();
            let spec = &STEPS[idx.min(STEPS.len() - 1)];
            let next_cfg = {
                let base = working.borrow().normalized();
                match choice {
                    0 => (spec.opt_a)(&base),
                    1 => (spec.opt_b)(&base),
                    _ => spec.opt_c.map_or_else(|| base.clone(), |f| f(&base)),
                }
            };
            *working.borrow_mut() = next_cfg.clone();
            if idx + 1 >= STEPS.len() {
                root_ref.set_visible(false);
                on_complete(next_cfg);
            } else {
                step_idx.set(idx + 1);
                render_step();
            }
        }
    };

    btn_pick_a.connect_clicked(choose(0));
    btn_pick_b.connect_clicked(choose(1));
    btn_pick_c.connect_clicked(choose(2));
    btn_cancel.connect_clicked({
        let root_ref = root.clone();
        move |_| root_ref.set_visible(false)
    });

    let open: Rc<dyn Fn(TerminalFontConfig)> = Rc::new({
        let root_ref = root.clone();
        let step_idx = Rc::clone(&step_idx);
        let working = Rc::clone(&working);
        let render_step = Rc::clone(&render_step);
        move |seed: TerminalFontConfig| {
            *working.borrow_mut() = seed.normalized();
            step_idx.set(0);
            render_step();
            root_ref.set_visible(true);
        }
    });

    let close: Rc<dyn Fn()> = Rc::new({
        let root_ref = root.clone();
        move || root_ref.set_visible(false)
    });

    EyeTestWizard { root, open, close }
}
