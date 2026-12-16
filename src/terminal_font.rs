//! Terminal typography and crispness controls for GTK4 / Cairo / Pango / VTE.
//!
//! Centralizes VTE `cairo::FontOptions` (hint style, antialias, subpixel order,
//! metric snapping, variable `wght`), cursor shape/blink, anti-halation foreground
//! contrast, HarfBuzz text shaping, font family/fallback/size/weight, cell spacing,
//! fractional-scale physical-pixel snap measurement, per-monitor keys, and
//! matching `gtk4::Settings` overrides.

use crate::state::{
    TerminalAntialias, TerminalContrast, TerminalCursorBlink, TerminalCursorShape,
    TerminalFontConfig, TerminalFontWeight, TerminalHintStyle,
};
use crate::theme::OmarchyTheme;
use gtk4::cairo;
use gtk4::gdk;
use gtk4::pango;
use gtk4::pango::prelude::*;
use gtk4::prelude::*;
use std::sync::RwLock;
use vte4::prelude::*;

pub const MIN_FONT_SIZE: f64 = 6.0;
pub const MAX_FONT_SIZE: f64 = 32.0;
pub const DEFAULT_FONT_SIZE: f64 = 10.0;
pub const FONT_SIZE_STEP: f64 = 0.5;
pub const MIN_CELL_HEIGHT: f64 = 1.0;
pub const MAX_CELL_HEIGHT: f64 = 1.5;
pub const MIN_CELL_WIDTH: f64 = 0.85;
pub const MAX_CELL_WIDTH: f64 = 1.3;
pub const MIN_WEIGHT_VARIATION: u16 = 300;
pub const MAX_WEIGHT_VARIATION: u16 = 700;
pub const WEIGHT_VARIATION_STEP: u16 = 25;
pub const MIN_PADDING_PX: u8 = 0;
pub const MAX_PADDING_PX: u8 = 24;
pub const DEFAULT_PADDING_PX: u8 = 2;

static CURRENT_FONT: RwLock<Option<TerminalFontConfig>> = RwLock::new(None);

/// Current active terminal font configuration.
pub fn current() -> TerminalFontConfig {
    CURRENT_FONT
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

/// Normalize, store, and apply GTK font-rendering settings for `config`.
pub fn install(config: &TerminalFontConfig) -> TerminalFontConfig {
    let normalized = config.normalized();
    *CURRENT_FONT.write().unwrap_or_else(|e| e.into_inner()) = Some(normalized.clone());
    apply_gtk_font_settings(&normalized);
    normalized
}

/// Effective monospace family string for `cfg`: user primary + optional fallback.
pub fn effective_family_for(cfg: &TerminalFontConfig, theme: &OmarchyTheme) -> String {
    let primary = cfg
        .font_family
        .clone()
        .unwrap_or_else(|| theme.font_family.clone());
    match &cfg.fallback_font_family {
        Some(fb) if !fb.eq_ignore_ascii_case(&primary) => format!("{primary}, {fb}"),
        _ => primary,
    }
}

/// Effective monospace family: user override + optional fallback, or the Omarchy theme family.
pub fn effective_family(theme: &OmarchyTheme) -> String {
    effective_family_for(&current(), theme)
}

/// Logical point size for `cfg` on a local terminal card (independent expanded size when set).
pub fn card_size_for(cfg: &TerminalFontConfig, expanded: bool) -> f64 {
    if expanded {
        cfg.expanded_font_size
            .unwrap_or_else(|| (cfg.font_size + 1.0).min(MAX_FONT_SIZE))
    } else {
        cfg.font_size
    }
}

/// Logical point size for a local terminal card.
pub fn card_size(expanded: bool) -> f64 {
    card_size_for(&current(), expanded)
}

/// Map `TerminalFontWeight` to the corresponding Pango weight.
pub fn pango_weight(weight: TerminalFontWeight) -> pango::Weight {
    match weight {
        TerminalFontWeight::Regular => pango::Weight::Normal,
        TerminalFontWeight::Medium => pango::Weight::Medium,
        TerminalFontWeight::Semibold => pango::Weight::Semibold,
        TerminalFontWeight::Bold => pango::Weight::Bold,
    }
}

/// Effective Pango weight, honoring fine `weight_variation` when present.
pub fn effective_pango_weight(cfg: &TerminalFontConfig) -> pango::Weight {
    match cfg.weight_variation {
        Some(w) if w < 450 => pango::Weight::Normal,
        Some(w) if w < 550 => pango::Weight::Medium,
        Some(w) if w < 650 => pango::Weight::Semibold,
        Some(_) => pango::Weight::Bold,
        None => pango_weight(cfg.font_weight),
    }
}

/// Build a Pango `FontDescription` with an explicit weight and fractional point size.
#[allow(dead_code)]
pub fn build_pango_font_with_weight(
    family: &str,
    font_size: f64,
    weight: TerminalFontWeight,
) -> pango::FontDescription {
    let mut font = pango::FontDescription::from_string(family);
    font.set_weight(pango_weight(weight));
    font.set_size((font_size * f64::from(pango::SCALE)).round() as i32);
    font
}

/// Build a Pango `FontDescription` from an explicit `TerminalFontConfig`.
pub fn build_pango_font_for_config(
    family: &str,
    font_size: f64,
    cfg: &TerminalFontConfig,
) -> pango::FontDescription {
    let mut font = pango::FontDescription::from_string(family);
    font.set_weight(effective_pango_weight(cfg));
    font.set_size((font_size * f64::from(pango::SCALE)).round() as i32);
    if let Some(wght) = cfg.weight_variation {
        let clamped = wght.clamp(MIN_WEIGHT_VARIATION, MAX_WEIGHT_VARIATION);
        font.set_variations(Some(&format!("wght={clamped}")));
    }
    font
}

/// Build a Pango `FontDescription` with the active font weight and fractional point size.
pub fn build_pango_font(family: &str, font_size: f64) -> pango::FontDescription {
    build_pango_font_for_config(family, font_size, &current())
}

/// Build Cairo `FontOptions` for `cfg`, or `None` when pure system defaults apply.
pub fn build_cairo_font_options(cfg: &TerminalFontConfig) -> Option<cairo::FontOptions> {
    if cfg.is_system_rendering() && cfg.hint_metrics {
        return None;
    }
    let mut opts = cairo::FontOptions::new().ok()?;
    match cfg.antialias {
        TerminalAntialias::Gray => {
            opts.set_antialias(cairo::Antialias::Gray);
            opts.set_subpixel_order(cairo::SubpixelOrder::Default);
        }
        TerminalAntialias::SubpixelRgb => {
            opts.set_antialias(cairo::Antialias::Subpixel);
            opts.set_subpixel_order(cairo::SubpixelOrder::Rgb);
        }
        TerminalAntialias::SubpixelBgr => {
            opts.set_antialias(cairo::Antialias::Subpixel);
            opts.set_subpixel_order(cairo::SubpixelOrder::Bgr);
        }
        TerminalAntialias::SubpixelVrgb => {
            opts.set_antialias(cairo::Antialias::Subpixel);
            opts.set_subpixel_order(cairo::SubpixelOrder::Vrgb);
        }
        TerminalAntialias::SubpixelVbgr => {
            opts.set_antialias(cairo::Antialias::Subpixel);
            opts.set_subpixel_order(cairo::SubpixelOrder::Vbgr);
        }
        TerminalAntialias::System => {
            opts.set_antialias(cairo::Antialias::Default);
            opts.set_subpixel_order(cairo::SubpixelOrder::Default);
        }
    }
    opts.set_hint_style(match cfg.hint_style {
        TerminalHintStyle::Slight => cairo::HintStyle::Slight,
        TerminalHintStyle::Medium => cairo::HintStyle::Medium,
        TerminalHintStyle::Full => cairo::HintStyle::Full,
        TerminalHintStyle::None => cairo::HintStyle::None,
        TerminalHintStyle::System => cairo::HintStyle::Default,
    });
    opts.set_hint_metrics(if cfg.hint_metrics {
        cairo::HintMetrics::On
    } else {
        cairo::HintMetrics::Off
    });
    Some(opts)
}

/// Synchronize `gtk4::Settings` font rendering options when a GTK display is active.
pub fn apply_gtk_font_settings(cfg: &TerminalFontConfig) {
    let Some(settings) = gtk4::Settings::default() else {
        return;
    };
    if cfg.is_system_rendering() {
        settings.set_gtk_font_rendering(gtk4::FontRendering::Automatic);
        settings.set_gtk_hint_font_metrics(cfg.hint_metrics);
    } else {
        settings.set_gtk_font_rendering(gtk4::FontRendering::Manual);
        settings.set_gtk_hint_font_metrics(cfg.hint_metrics);
        settings.set_gtk_xft_antialias(1);
        settings.set_gtk_xft_hinting(if matches!(cfg.hint_style, TerminalHintStyle::None) {
            0
        } else {
            1
        });
        settings.set_gtk_xft_hintstyle(Some(match cfg.hint_style {
            TerminalHintStyle::Slight | TerminalHintStyle::System => "hintslight",
            TerminalHintStyle::Medium => "hintmedium",
            TerminalHintStyle::Full => "hintfull",
            TerminalHintStyle::None => "hintnone",
        }));
        settings.set_gtk_xft_rgba(Some(match cfg.antialias {
            TerminalAntialias::Gray | TerminalAntialias::System => "none",
            TerminalAntialias::SubpixelRgb => "rgb",
            TerminalAntialias::SubpixelBgr => "bgr",
            TerminalAntialias::SubpixelVrgb => "vrgb",
            TerminalAntialias::SubpixelVbgr => "vbgr",
        }));
    }
}

fn blend_rgba(a: gdk::RGBA, b: gdk::RGBA, weight_a: f32) -> gdk::RGBA {
    let w = weight_a.clamp(0.0, 1.0);
    let inv = 1.0 - w;
    gdk::RGBA::new(
        a.red() * w + b.red() * inv,
        a.green() * w + b.green() * inv,
        a.blue() * w + b.blue() * inv,
        1.0,
    )
}

/// Foreground color tuned for OLED / astigmatism anti-halation comfort.
pub fn adjusted_foreground(theme: &OmarchyTheme, contrast: TerminalContrast) -> Option<gdk::RGBA> {
    let fg = gdk::RGBA::parse(&theme.foreground).ok()?;
    let bg = gdk::RGBA::parse(&theme.darker_background)
        .unwrap_or_else(|_| gdk::RGBA::new(0.03, 0.03, 0.03, 1.0));
    match contrast {
        TerminalContrast::Crisp => Some(fg),
        TerminalContrast::SoftOled => Some(blend_rgba(fg, bg, 0.88)),
        TerminalContrast::LowGlareWarm => {
            let warm_hex = if theme.mode == "light" { "#3a3228" } else { "#e8d5b5" };
            let warm = gdk::RGBA::parse(warm_hex).unwrap_or(fg);
            Some(blend_rgba(fg, warm, 0.86))
        }
    }
}

/// Readable text color under a block cursor filled with `theme.accent`.
pub fn cursor_foreground_for(theme: &OmarchyTheme) -> Option<gdk::RGBA> {
    let accent = gdk::RGBA::parse(&theme.accent).ok()?;
    let rgb = |c: gdk::RGBA| [f64::from(c.red()), f64::from(c.green()), f64::from(c.blue())];
    let dark = gdk::RGBA::parse(&theme.darker_background)
        .unwrap_or_else(|_| gdk::RGBA::new(0.03, 0.03, 0.03, 1.0));
    let light = gdk::RGBA::parse(&theme.bright_foreground)
        .unwrap_or_else(|_| gdk::RGBA::new(0.95, 0.95, 0.95, 1.0));
    let accent_rgb = rgb(accent);
    if OmarchyTheme::contrast_ratio(rgb(dark), accent_rgb)
        >= OmarchyTheme::contrast_ratio(rgb(light), accent_rgb)
    {
        Some(dark)
    } else {
        Some(light)
    }
}

/// Apply theme colors, anti-halation contrast, and high-contrast cursor text from `cfg`.
pub fn apply_vte_colors_for_config(
    term: &vte4::Terminal,
    theme: &OmarchyTheme,
    cfg: &TerminalFontConfig,
) {
    let fg = adjusted_foreground(theme, cfg.contrast);
    let bg = gdk::RGBA::parse(&theme.darker_background).ok();
    let palette = theme.get_ansi_palette();
    let palette_refs: Vec<&gdk::RGBA> = palette.iter().collect();
    term.set_colors(fg.as_ref(), bg.as_ref(), &palette_refs);

    if let Ok(cursor) = gdk::RGBA::parse(&theme.accent) {
        term.set_color_cursor(Some(&cursor));
    }
    if let Some(cursor_fg) = cursor_foreground_for(theme) {
        term.set_color_cursor_foreground(Some(&cursor_fg));
    }
}

/// Apply rendering options, shaping, cell spacing, bold-bright, and cursor settings from `cfg`
/// to a VTE widget without altering its Pango `FontDescription`.
pub fn apply_config_options_to_vte(term: &vte4::Terminal, cfg: &TerminalFontConfig) {
    vte4::TerminalExt::set_font_options(term, build_cairo_font_options(cfg).as_ref());
    term.set_enable_shaping(cfg.enable_shaping);
    term.set_cell_height_scale(cfg.cell_height_scale);
    term.set_cell_width_scale(cfg.cell_width_scale);
    term.set_bold_is_bright(cfg.bold_is_bright);
    term.set_cursor_shape(match cfg.cursor_shape {
        TerminalCursorShape::Block => vte4::CursorShape::Block,
        TerminalCursorShape::Ibeam => vte4::CursorShape::Ibeam,
        TerminalCursorShape::Underline => vte4::CursorShape::Underline,
    });
    term.set_cursor_blink_mode(match cfg.cursor_blink {
        TerminalCursorBlink::System => vte4::CursorBlinkMode::System,
        TerminalCursorBlink::Off => vte4::CursorBlinkMode::Off,
        TerminalCursorBlink::On => vte4::CursorBlinkMode::On,
    });
}

/// Apply rendering options, shaping, cell spacing, and cursor settings to a VTE widget
/// without altering its Pango `FontDescription`.
pub fn apply_options_to_vte(term: &vte4::Terminal) {
    apply_config_options_to_vte(term, &current());
}

/// Apply an explicit `TerminalFontConfig` to a VTE widget without touching `CURRENT_FONT`.
/// Remote cards manage their font size via `card_source::fit_font`.
pub fn apply_config_to_vte(
    term: &vte4::Terminal,
    cfg: &TerminalFontConfig,
    expanded: bool,
    is_remote: bool,
    theme: &OmarchyTheme,
) {
    apply_config_options_to_vte(term, cfg);
    if !is_remote {
        let family = effective_family_for(cfg, theme);
        let size = card_size_for(cfg, expanded);
        term.set_font(Some(&build_pango_font_for_config(&family, size, cfg)));
    }
}

/// Apply full terminal typography and crispness settings to a VTE widget.
/// Remote cards manage their font size via `card_source::fit_font`.
pub fn apply_to_vte(
    term: &vte4::Terminal,
    expanded: bool,
    is_remote: bool,
    theme: &OmarchyTheme,
) {
    apply_config_to_vte(term, &current(), expanded, is_remote, theme);
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PixelSnapInfo {
    pub char_w: i64,
    pub char_h: i64,
    pub scale: f64,
    pub phys_w: f64,
    pub phys_h: f64,
    pub frac_w: f64,
    pub frac_h: f64,
    pub exact: bool,
}

/// Compute physical pixel cell size and fractional error at `scale`.
pub fn measure_pixel_snap(char_w: i64, char_h: i64, scale: f64) -> PixelSnapInfo {
    let safe_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let phys_w = (char_w.max(0) as f64) * safe_scale;
    let phys_h = (char_h.max(0) as f64) * safe_scale;
    let frac_w = (phys_w - phys_w.round()).abs();
    let frac_h = (phys_h - phys_h.round()).abs();
    let exact = char_w > 0 && char_h > 0 && frac_w < 0.02 && frac_h < 0.02;
    PixelSnapInfo {
        char_w,
        char_h,
        scale: safe_scale,
        phys_w,
        phys_h,
        frac_w,
        frac_h,
        exact,
    }
}

/// Fractional surface scale of `widget`, falling back to integer `scale_factor`.
pub fn widget_surface_scale(widget: &impl IsA<gtk4::Widget>) -> f64 {
    widget
        .native()
        .and_then(|n| n.surface())
        .map(|s| s.scale())
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or_else(|| f64::from(widget.scale_factor().max(1)))
}

/// Find the closest 0.5 pt font size around `cfg.font_size` whose cell width aligns
/// cleanly to physical device pixels at `scale`.
pub fn find_snapped_font_size(
    cfg: &TerminalFontConfig,
    theme: &OmarchyTheme,
    scale: f64,
) -> Option<f64> {
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let term = vte4::Terminal::new();
    apply_config_options_to_vte(&term, cfg);
    let family = effective_family_for(cfg, theme);

    let mut best: Option<(f64, f64)> = None;
    for step in 0..=12 {
        let offsets: &[f64] = if step == 0 {
            &[0.0]
        } else {
            &[f64::from(step) * 0.5, -f64::from(step) * 0.5]
        };
        for &offset in offsets {
            let candidate = ((cfg.font_size + offset).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE) * 10.0)
                .round()
                / 10.0;
            term.set_font(Some(&build_pango_font_for_config(&family, candidate, cfg)));
            let cw = term.char_width();
            let ch = term.char_height();
            if cw <= 0 || ch <= 0 {
                continue;
            }
            let info = measure_pixel_snap(cw, ch, scale);
            if info.frac_w < 0.02 {
                return Some(candidate);
            }
            let score = info.frac_w + info.frac_h * 0.25;
            if best.is_none_or(|(_, best_score)| score < best_score) {
                best = Some((candidate, score));
            }
        }
    }
    best.map(|(size, _)| size)
}

/// Build a stable profile key from monitor model/description, connector, and scale.
pub fn format_monitor_key(
    model_or_desc: Option<&str>,
    connector: Option<&str>,
    scale: f64,
) -> String {
    let safe_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let name = model_or_desc
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| connector.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("Default");
    format!("{name} @{safe_scale:.2}x")
}

/// Identify the active monitor + scale key for `widget`.
pub fn active_monitor_key(widget: &impl IsA<gtk4::Widget>) -> String {
    let surface = widget.native().and_then(|n| n.surface());
    let scale = widget_surface_scale(widget);
    let monitor = gdk::Display::default().and_then(|display| {
        surface
            .as_ref()
            .and_then(|s| display.monitor_at_surface(s))
            .or_else(|| {
                display
                    .monitors()
                    .item(0)
                    .and_then(|m| m.downcast::<gdk::Monitor>().ok())
            })
    });
    let model = monitor
        .as_ref()
        .and_then(|m| m.model().or_else(|| m.description()));
    let connector = monitor.as_ref().and_then(|m| m.connector());
    format_monitor_key(model.as_deref(), connector.as_deref(), scale)
}

/// List sanitized monospace font families available to Pango/Cairo, sorted case-insensitively.
pub fn list_monospace_families() -> Vec<String> {
    let font_map = pangocairo::FontMap::default();
    let mut families: Vec<String> = font_map
        .list_families()
        .into_iter()
        .filter(|family| family.is_monospace())
        .filter_map(|family| crate::theme::sanitize_font_family(family.name().as_str()))
        .collect();
    families.sort_by_key(|name| name.to_ascii_lowercase());
    families.dedup();
    families
}

/// Return `(label, current_value, after_value)` for every setting that differs
/// between `active` and `draft`.
pub fn diff_summary(
    active: &TerminalFontConfig,
    draft: &TerminalFontConfig,
    theme: &OmarchyTheme,
) -> Vec<(String, String, String)> {
    let a = active.normalized();
    let d = draft.normalized();
    let mut diffs = Vec::new();
    let fmt_family = |cfg: &TerminalFontConfig| match &cfg.font_family {
        Some(fam) => fam.clone(),
        None => format!("System ({})", theme.font_family),
    };
    let fmt_opt_family = |fam: &Option<String>| fam.clone().unwrap_or_else(|| "None".into());
    let fmt_expanded = |sz: Option<f64>| match sz {
        Some(v) => format!("{v:.1} pt"),
        None => "Auto (+1 pt)".into(),
    };
    let fmt_wght = |w: Option<u16>| match w {
        Some(v) => format!("wght {v}"),
        None => "Off".into(),
    };
    let fmt_bool = |v: bool| if v { "On" } else { "Off" }.to_string();

    if a.font_family != d.font_family {
        diffs.push(("Family".into(), fmt_family(&a), fmt_family(&d)));
    }
    if a.fallback_font_family != d.fallback_font_family {
        diffs.push((
            "Fallback font".into(),
            fmt_opt_family(&a.fallback_font_family),
            fmt_opt_family(&d.fallback_font_family),
        ));
    }
    if (a.font_size - d.font_size).abs() > 1e-6 {
        diffs.push((
            "Size".into(),
            format!("{:.1} pt", a.font_size),
            format!("{:.1} pt", d.font_size),
        ));
    }
    if a.expanded_font_size != d.expanded_font_size {
        diffs.push((
            "Expanded size".into(),
            fmt_expanded(a.expanded_font_size),
            fmt_expanded(d.expanded_font_size),
        ));
    }
    if a.font_weight != d.font_weight {
        diffs.push((
            "Weight".into(),
            a.font_weight.label().into(),
            d.font_weight.label().into(),
        ));
    }
    if a.weight_variation != d.weight_variation {
        diffs.push((
            "Fine weight".into(),
            fmt_wght(a.weight_variation),
            fmt_wght(d.weight_variation),
        ));
    }
    if a.hint_style != d.hint_style {
        diffs.push((
            "Hinting".into(),
            a.hint_style.label().into(),
            d.hint_style.label().into(),
        ));
    }
    if a.antialias != d.antialias {
        diffs.push((
            "Antialiasing".into(),
            a.antialias.label().into(),
            d.antialias.label().into(),
        ));
    }
    if a.contrast != d.contrast {
        diffs.push((
            "Contrast".into(),
            a.contrast.label().into(),
            d.contrast.label().into(),
        ));
    }
    if a.hint_metrics != d.hint_metrics {
        diffs.push((
            "Grid snap".into(),
            fmt_bool(a.hint_metrics),
            fmt_bool(d.hint_metrics),
        ));
    }
    if a.cursor_shape != d.cursor_shape {
        diffs.push((
            "Cursor shape".into(),
            a.cursor_shape.label().into(),
            d.cursor_shape.label().into(),
        ));
    }
    if a.cursor_blink != d.cursor_blink {
        diffs.push((
            "Cursor blink".into(),
            a.cursor_blink.label().into(),
            d.cursor_blink.label().into(),
        ));
    }
    if a.padding_px != d.padding_px {
        diffs.push((
            "Padding".into(),
            format!("{} px", a.padding_px),
            format!("{} px", d.padding_px),
        ));
    }
    if (a.cell_height_scale - d.cell_height_scale).abs() > 1e-6 {
        diffs.push((
            "Line spacing".into(),
            format!("{:.2}×", a.cell_height_scale),
            format!("{:.2}×", d.cell_height_scale),
        ));
    }
    if (a.cell_width_scale - d.cell_width_scale).abs() > 1e-6 {
        diffs.push((
            "Char spacing".into(),
            format!("{:.2}×", a.cell_width_scale),
            format!("{:.2}×", d.cell_width_scale),
        ));
    }
    if a.enable_shaping != d.enable_shaping {
        diffs.push((
            "Shaping".into(),
            fmt_bool(a.enable_shaping),
            fmt_bool(d.enable_shaping),
        ));
    }
    if a.bold_is_bright != d.bold_is_bright {
        diffs.push((
            "Bold bright".into(),
            fmt_bool(a.bold_is_bright),
            fmt_bool(d.bold_is_bright),
        ));
    }
    diffs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_cairo_font_options_maps_every_variant() {
        let system_default = TerminalFontConfig::default().system_default();
        assert!(build_cairo_font_options(&system_default).is_none());

        let mut system_unhinted = system_default.clone();
        system_unhinted.hint_metrics = false;
        let opts = build_cairo_font_options(&system_unhinted).expect("unhinted system options");
        assert_eq!(opts.antialias(), cairo::Antialias::Default);
        assert_eq!(opts.hint_style(), cairo::HintStyle::Default);
        assert_eq!(opts.hint_metrics(), cairo::HintMetrics::Off);

        let crisp = TerminalFontConfig::default().crisp_4k();
        let opts = build_cairo_font_options(&crisp).expect("crisp 4k options");
        assert_eq!(opts.antialias(), cairo::Antialias::Gray);
        assert_eq!(opts.subpixel_order(), cairo::SubpixelOrder::Default);
        assert_eq!(opts.hint_style(), cairo::HintStyle::Slight);
        assert_eq!(opts.hint_metrics(), cairo::HintMetrics::On);

        let sharp = TerminalFontConfig::default().sharp_grid();
        let opts = build_cairo_font_options(&sharp).expect("sharp grid options");
        assert_eq!(opts.hint_style(), cairo::HintStyle::Full);
        assert_eq!(opts.hint_metrics(), cairo::HintMetrics::On);

        let lcd = TerminalFontConfig::default().lcd_subpixel();
        let opts = build_cairo_font_options(&lcd).expect("lcd subpixel options");
        assert_eq!(opts.antialias(), cairo::Antialias::Subpixel);
        assert_eq!(opts.subpixel_order(), cairo::SubpixelOrder::Rgb);
        assert_eq!(opts.hint_style(), cairo::HintStyle::Slight);

        let mut bgr = lcd.clone();
        bgr.antialias = TerminalAntialias::SubpixelBgr;
        bgr.hint_style = TerminalHintStyle::Medium;
        let opts = build_cairo_font_options(&bgr).expect("bgr options");
        assert_eq!(opts.antialias(), cairo::Antialias::Subpixel);
        assert_eq!(opts.subpixel_order(), cairo::SubpixelOrder::Bgr);
        assert_eq!(opts.hint_style(), cairo::HintStyle::Medium);

        let mut vrgb = lcd.clone();
        vrgb.antialias = TerminalAntialias::SubpixelVrgb;
        let opts = build_cairo_font_options(&vrgb).expect("vrgb options");
        assert_eq!(opts.antialias(), cairo::Antialias::Subpixel);
        assert_eq!(opts.subpixel_order(), cairo::SubpixelOrder::Vrgb);

        let mut vbgr = lcd.clone();
        vbgr.antialias = TerminalAntialias::SubpixelVbgr;
        vbgr.weight_variation = Some(475);
        let opts = build_cairo_font_options(&vbgr).expect("vbgr options");
        assert_eq!(opts.antialias(), cairo::Antialias::Subpixel);
        assert_eq!(opts.subpixel_order(), cairo::SubpixelOrder::Vbgr);
        let font = build_pango_font_for_config("JetBrains Mono", 12.0, &vbgr);
        assert_eq!(font.variations().as_deref(), Some("wght=475"));

        let smooth = TerminalFontConfig::default().smooth_retina();
        let opts = build_cairo_font_options(&smooth).expect("smooth retina options");
        assert_eq!(opts.antialias(), cairo::Antialias::Gray);
        assert_eq!(opts.hint_style(), cairo::HintStyle::None);
        assert_eq!(opts.hint_metrics(), cairo::HintMetrics::Off);
    }

    #[test]
    fn pixel_snap_and_contrast_and_monitor_key_helpers() {
        let exact = measure_pixel_snap(8, 16, 1.25);
        assert!(exact.exact);
        assert!((exact.phys_w - 10.0).abs() < 1e-6);

        let fractional = measure_pixel_snap(9, 19, 1.25);
        assert!(!fractional.exact);
        assert!((fractional.frac_w - 0.25).abs() < 1e-6);

        let theme = OmarchyTheme::default();
        let crisp = adjusted_foreground(&theme, TerminalContrast::Crisp).unwrap();
        let soft = adjusted_foreground(&theme, TerminalContrast::SoftOled).unwrap();
        let warm = adjusted_foreground(&theme, TerminalContrast::LowGlareWarm).unwrap();
        assert!(soft.red() < crisp.red());
        assert!(warm.red() >= soft.red());

        let cursor_fg = cursor_foreground_for(&theme).unwrap();
        assert!(cursor_fg.red() < 0.2, "light accent gets dark cursor text");

        assert_eq!(
            format_monitor_key(Some("Odyssey G85SB"), Some("HDMI-A-1"), 1.25),
            "Odyssey G85SB @1.25x"
        );
        assert_eq!(
            format_monitor_key(None, Some("eDP-1"), 1.5),
            "eDP-1 @1.50x"
        );
    }

    #[test]
    fn vte_and_gtk_settings_apply_in_broadway() {
        crate::gtk_test::run_in_child_process("terminal_font::tests::vte_and_gtk_settings_apply_inner");
    }

    #[test]
    fn vte_and_gtk_settings_apply_inner() {
        if !crate::gtk_test::is_child() {
            return;
        }
        gtk4::init().unwrap();

        let cfg = TerminalFontConfig {
            font_family: Some("JetBrains Mono".to_string()),
            fallback_font_family: Some("Adwaita Mono".to_string()),
            font_size: 13.5,
            expanded_font_size: Some(16.0),
            font_weight: TerminalFontWeight::Medium,
            weight_variation: Some(475),
            hint_style: TerminalHintStyle::Full,
            antialias: TerminalAntialias::SubpixelRgb,
            hint_metrics: true,
            contrast: TerminalContrast::SoftOled,
            cursor_shape: TerminalCursorShape::Ibeam,
            cursor_blink: TerminalCursorBlink::Off,
            padding_px: 6,
            cell_height_scale: 1.15,
            cell_width_scale: 1.05,
            enable_shaping: true,
            bold_is_bright: true,
        };
        install(&cfg);

        let term = vte4::Terminal::new();
        let theme = OmarchyTheme::default();
        apply_to_vte(&term, false, false, &theme);
        apply_vte_colors_for_config(&term, &theme, &cfg);

        let font = term.font().expect("vte font");
        assert_eq!(font.family().as_deref(), Some("JetBrains Mono,Adwaita Mono"));
        assert_eq!(font.weight(), pango::Weight::Medium);
        assert_eq!(font.size(), (13.5 * f64::from(pango::SCALE)).round() as i32);
        assert_eq!(font.variations().as_deref(), Some("wght=475"));

        apply_to_vte(&term, true, false, &theme);
        assert_eq!(
            term.font().unwrap().size(),
            (16.0 * f64::from(pango::SCALE)).round() as i32
        );

        let opts = vte4::TerminalExt::font_options(&term).expect("vte font options");
        assert_eq!(opts.antialias(), cairo::Antialias::Subpixel);
        assert_eq!(opts.subpixel_order(), cairo::SubpixelOrder::Rgb);
        assert_eq!(opts.hint_style(), cairo::HintStyle::Full);
        assert_eq!(opts.hint_metrics(), cairo::HintMetrics::On);

        assert_eq!(term.cursor_shape(), vte4::CursorShape::Ibeam);
        assert_eq!(term.cursor_blink_mode(), vte4::CursorBlinkMode::Off);
        assert!(term.enables_shaping());
        assert!((term.cell_height_scale() - 1.15).abs() < 1e-6);
        assert!((term.cell_width_scale() - 1.05).abs() < 1e-6);
        assert!(term.is_bold_is_bright());

        let settings = gtk4::Settings::default().expect("gtk settings");
        assert_eq!(settings.gtk_font_rendering(), gtk4::FontRendering::Manual);
        assert!(settings.is_gtk_hint_font_metrics());

        // Switching back to system default restores Automatic rendering.
        install(&cfg.system_default());
        assert_eq!(settings.gtk_font_rendering(), gtk4::FontRendering::Automatic);
    }

    #[test]
    fn diff_summary_reports_only_changed_fields() {
        let theme = OmarchyTheme::default();
        let active = TerminalFontConfig::default();
        assert!(diff_summary(&active, &active, &theme).is_empty());

        let draft = TerminalFontConfig {
            font_family: Some("Adwaita Mono".into()),
            fallback_font_family: Some("JetBrainsMono Nerd Font".into()),
            font_size: 13.0,
            expanded_font_size: Some(15.0),
            font_weight: TerminalFontWeight::Medium,
            weight_variation: Some(450),
            hint_style: TerminalHintStyle::Full,
            antialias: TerminalAntialias::SubpixelRgb,
            hint_metrics: false,
            contrast: TerminalContrast::SoftOled,
            cursor_shape: TerminalCursorShape::Ibeam,
            cursor_blink: TerminalCursorBlink::Off,
            padding_px: 8,
            cell_height_scale: 1.2,
            cell_width_scale: 1.05,
            enable_shaping: false,
            bold_is_bright: true,
        };
        let diffs = diff_summary(&active, &draft, &theme);
        assert_eq!(diffs.len(), 17);
        assert_eq!(diffs[0].0, "Family");
        assert_eq!(diffs[2], ("Size".into(), "10.0 pt".into(), "13.0 pt".into()));
        assert_eq!(diffs[16], ("Bold bright".into(), "Off".into(), "On".into()));
    }
}
