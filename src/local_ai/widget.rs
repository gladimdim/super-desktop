//! Toolbar pill widget, Cairo live sparkline/charts, and rich hover popover
//! for Local AI monitoring.

use super::{
    format_bytes_compact, format_bytes_gib, format_tok_s, format_tokens, vram_level_class,
    ActivityState, GpuStats, LocalAiServer, LocalAiSnapshot,
};
use crate::state::ToolbarEdge;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, Box, Button, DrawingArea, EventControllerMotion, Image, Label, Orientation, Popover,
    PositionType, ProgressBar, Separator,
};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

#[derive(Clone)]
pub struct LocalAiToolbarWidget {
    pub button: Button,
    inner: Rc<WidgetState>,
}

struct WidgetState {
    button: Button,
    pill_box: Box,
    dot: Box,
    summary: Label,
    mini_spark: DrawingArea,
    pop: Popover,
    switcher_row: Box,
    head_icon: Label,
    head_title: Label,
    head_chip: Label,
    model_label: Label,
    runtime_chips: Label,
    live_box: Box,
    live_label: Label,
    live_bar: ProgressBar,
    hw_box: Box,
    gpu_title: Label,
    gpu_meta: Label,
    vram_label: Label,
    vram_bar: ProgressBar,
    gpu_util_label: Label,
    gpu_util_bar: ProgressBar,
    sys_line: Label,
    charts_box: Box,
    tok_chart_header: Label,
    tok_chart_area: DrawingArea,
    vram_chart_header: Label,
    vram_chart_area: DrawingArea,
    totals_grid: Box,
    stat_total_val: Label,
    stat_total_sub: Label,
    stat_cache_val: Label,
    stat_cache_sub: Label,
    stat_speed_val: Label,
    stat_speed_sub: Label,
    stat_reqs_val: Label,
    stat_reqs_sub: Label,
    recent_box: Box,
    notice_label: Label,
    footer_meta: Label,
    btn_web: Button,
    enabled: Cell<bool>,
    auto_hide: Cell<bool>,
    compact: Cell<bool>,
    edge: Cell<ToolbarEdge>,
    pinned: Cell<bool>,
    button_hovered: Cell<bool>,
    pop_hovered: Cell<bool>,
    close_gen: Cell<u64>,
    selected_server_id: RefCell<Option<String>>,
    snapshot: RefCell<LocalAiSnapshot>,
    active_web_url: RefCell<Option<String>>,
}

thread_local! {
    static ACTIVE_WIDGET: RefCell<Option<Weak<WidgetState>>> = const { RefCell::new(None) };
}

fn hex_rgba(hex: &str, alpha: f64) -> (f64, f64, f64, f64) {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() >= 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&clean[0..2], 16),
            u8::from_str_radix(&clean[2..4], 16),
            u8::from_str_radix(&clean[4..6], 16),
        ) {
            return (
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
                alpha,
            );
        }
    }
    (0.45, 0.72, 0.78, alpha)
}

struct SeriesStyle {
    fixed_max: Option<f64>,
    rgb: (f64, f64, f64),
    fill_alpha: f64,
    line_width: f64,
    pad_y: f64,
}

fn draw_series(
    cr: &gtk4::cairo::Context,
    w: f64,
    h: f64,
    series: &[f64],
    style: SeriesStyle,
) {
    let SeriesStyle {
        fixed_max,
        rgb,
        fill_alpha,
        line_width,
        pad_y,
    } = style;
    if w <= 2.0 || h <= 2.0 || series.is_empty() {
        return;
    }
    let clean: Vec<f64> = series
        .iter()
        .map(|v| if v.is_finite() { v.max(0.0) } else { 0.0 })
        .collect();
    let max_val = fixed_max
        .unwrap_or_else(|| clean.iter().copied().fold(0.0_f64, f64::max).max(1.0));
    let denom = if max_val > 0.0 { max_val } else { 1.0 };
    let usable_h = (h - 2.0 * pad_y).max(2.0);
    let n = clean.len();

    let pt = |i: usize, val: f64| -> (f64, f64) {
        let x = if n <= 1 {
            w
        } else {
            (i as f64 / (n - 1) as f64) * w
        };
        let frac = (val / denom).clamp(0.0, 1.0);
        let y = pad_y + usable_h * (1.0 - frac);
        (x, y)
    };

    if n == 1 {
        let (_, y) = pt(0, clean[0]);
        cr.set_source_rgba(rgb.0, rgb.1, rgb.2, fill_alpha);
        cr.rectangle(0.0, y, w, h - y);
        let _ = cr.fill();
        cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.95);
        cr.set_line_width(line_width);
        cr.move_to(0.0, y);
        cr.line_to(w, y);
        let _ = cr.stroke();
        return;
    }

    if fill_alpha > 0.0 {
        cr.move_to(0.0, h);
        for (i, &val) in clean.iter().enumerate() {
            let (x, y) = pt(i, val);
            cr.line_to(x, y);
        }
        cr.line_to(w, h);
        cr.close_path();
        cr.set_source_rgba(rgb.0, rgb.1, rgb.2, fill_alpha);
        let _ = cr.fill();
    }

    cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.95);
    cr.set_line_width(line_width);
    cr.set_line_join(gtk4::cairo::LineJoin::Round);
    cr.set_line_cap(gtk4::cairo::LineCap::Round);
    for (i, &val) in clean.iter().enumerate() {
        let (x, y) = pt(i, val);
        if i == 0 {
            cr.move_to(x, y);
        } else {
            cr.line_to(x, y);
        }
    }
    let _ = cr.stroke();
}

fn draw_chart_grid(cr: &gtk4::cairo::Context, w: f64, h: f64, theme: &crate::theme::OmarchyTheme) {
    let (r, g, b, a) = hex_rgba(&theme.dark_foreground, 0.18);
    cr.set_source_rgba(r, g, b, a);
    cr.set_line_width(1.0);
    for frac in [0.25, 0.5, 0.75] {
        let y = (h * frac).round() + 0.5;
        cr.move_to(0.0, y);
        cr.line_to(w, y);
    }
    let _ = cr.stroke();
}

fn set_dot_class(dot: &impl IsA<gtk4::Widget>, class: &str) {
    for c in ["busy", "reading", "ready", "idle", "auth"] {
        dot.remove_css_class(c);
    }
    dot.add_css_class(class);
}

fn set_level_class(widget: &impl IsA<gtk4::Widget>, class: &str) {
    for c in ["ok", "warn", "crit"] {
        widget.remove_css_class(c);
    }
    widget.add_css_class(class);
}

fn stat_card(title: &str) -> (Box, Label, Label) {
    let card = Box::new(Orientation::Vertical, 2);
    card.add_css_class("local-ai-stat-card");
    card.set_hexpand(true);
    let head = Label::new(Some(title));
    head.add_css_class("local-ai-stat-label");
    head.set_xalign(0.0);
    let val = Label::new(Some("—"));
    val.add_css_class("local-ai-stat-value");
    val.set_xalign(0.0);
    let sub = Label::new(Some(""));
    sub.add_css_class("local-ai-stat-sub");
    sub.set_xalign(0.0);
    sub.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    card.append(&head);
    card.append(&val);
    card.append(&sub);
    (card, val, sub)
}

fn chart_frame(title: &str, height: i32) -> (Box, Label, DrawingArea) {
    let frame = Box::new(Orientation::Vertical, 4);
    frame.add_css_class("local-ai-chart-frame");
    let head = Label::new(Some(title));
    head.add_css_class("local-ai-chart-header");
    head.set_xalign(0.0);
    head.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let area = DrawingArea::new();
    area.set_content_height(height);
    area.set_hexpand(true);
    frame.append(&head);
    frame.append(&area);
    (frame, head, area)
}

impl WidgetState {
    fn selected_server<'a>(&self, snap: &'a LocalAiSnapshot) -> Option<&'a LocalAiServer> {
        let sel = self.selected_server_id.borrow();
        if let Some(id) = sel.as_deref() {
            if let Some(found) = snap.servers.iter().find(|s| s.id == id) {
                return Some(found);
            }
        }
        snap.servers.first()
    }

    fn update_visibility(&self) {
        let enabled = self.enabled.get();
        let auto_hide = self.auto_hide.get();
        let has_servers = !self.snapshot.borrow().servers.is_empty();
        let shown = enabled && (!auto_hide || has_servers);
        if self.button.is_visible() != shown {
            self.button.set_visible(shown);
        }
        if !shown && self.pop.is_visible() {
            self.pinned.set(false);
            self.pop.popdown();
        }
    }

    fn paint_pill(&self) {
        let snap = self.snapshot.borrow().clone();
        let compact = self.compact.get();
        let vertical = self.edge.get().is_vertical();
        let srv = self.selected_server(&snap);

        self.pill_box.set_orientation(if vertical {
            Orientation::Vertical
        } else {
            Orientation::Horizontal
        });

        let gpu = srv
            .and_then(|s| s.gpu.as_ref())
            .or(snap.host_gpu.as_ref());
        let vram_short = gpu
            .filter(|g| g.vram_total_bytes > 0)
            .map(|g| {
                format!(
                    "{}/{}",
                    format_bytes_compact(g.vram_used_bytes),
                    format_bytes_compact(g.vram_total_bytes)
                )
            });
        let vram_pct_only = gpu
            .and_then(GpuStats::vram_percent)
            .map(|p| format!("{p:.0}%"));

        let (dot_class, text) = if let Some(s) = srv {
            let dot = s.state.css_class();
            if vertical {
                let lbl = vram_pct_only.unwrap_or_else(|| s.kind.short_label().to_string());
                (dot, lbl)
            } else if compact {
                let vram_used = gpu
                    .filter(|g| g.vram_total_bytes > 0)
                    .map(|g| format_bytes_compact(g.vram_used_bytes));
                let spd = match s.state {
                    ActivityState::Generating => s
                        .tok_s_live
                        .or_else(|| s.avg_decode_tok_s())
                        .map(|v| format!("{}t/s", format_tok_s(v))),
                    ActivityState::ReadingPrompt => s
                        .prefill_tok_s
                        .map(|v| format!("{}p/s", format_tok_s(v))),
                    ActivityState::AuthRequired => Some("auth".to_string()),
                    _ => None,
                };
                let parts: Vec<String> = [vram_used, spd].into_iter().flatten().collect();
                let txt = if parts.is_empty() {
                    s.kind.short_label().to_string()
                } else {
                    parts.join(" · ")
                };
                (dot, txt)
            } else {
                let mut parts = vec![s.kind.short_label().to_string()];
                if let Some(v) = vram_short {
                    parts.push(v);
                }
                match s.state {
                    ActivityState::Generating => {
                        if let Some(tps) = s.tok_s_live.or_else(|| s.avg_decode_tok_s()) {
                            parts.push(format!("{} t/s", format_tok_s(tps)));
                        } else {
                            parts.push("gen".to_string());
                        }
                    }
                    ActivityState::ReadingPrompt => {
                        if let Some(pps) = s.prefill_tok_s {
                            parts.push(format!("{} p/s", format_tok_s(pps)));
                        } else {
                            parts.push("reading".to_string());
                        }
                    }
                    ActivityState::AuthRequired => parts.push("auth".to_string()),
                    ActivityState::Unloaded => parts.push("unloaded".to_string()),
                    ActivityState::Idle => parts.push("idle".to_string()),
                    ActivityState::Offline => parts.push("offline".to_string()),
                }
                let tot = s.total_tokens();
                if tot > 0 {
                    parts.push(format_tokens(tot));
                }
                (dot, parts.join("  "))
            }
        } else if vertical {
            ("idle", vram_pct_only.unwrap_or_else(|| "AI".to_string()))
        } else if compact {
            (
                "idle",
                vram_short
                    .or_else(|| gpu.filter(|g| g.vram_total_bytes > 0).map(|g| format_bytes_compact(g.vram_used_bytes)))
                    .unwrap_or_else(|| "AI".to_string()),
            )
        } else if let Some(v) = vram_short {
            ("idle", format!("Local AI  {v}"))
        } else {
            ("idle", "Local AI  Idle".to_string())
        };

        set_dot_class(&self.dot, dot_class);
        if self.summary.text().as_str() != text {
            self.summary.set_text(&text);
        }

        let show_spark = !compact && !vertical;
        if self.mini_spark.is_visible() != show_spark {
            self.mini_spark.set_visible(show_spark);
        }
        if show_spark {
            self.mini_spark.queue_draw();
        }
    }

    fn paint_popover(self: &Rc<Self>) {
        let snap = self.snapshot.borrow().clone();

        // Server switcher pills (only when multiple servers are running).
        while let Some(child) = self.switcher_row.first_child() {
            self.switcher_row.remove(&child);
        }
        if snap.servers.len() > 1 {
            let active_id = self
                .selected_server(&snap)
                .map(|s| s.id.clone())
                .unwrap_or_default();
            for s in &snap.servers {
                let btn = Button::with_label(&format!("{} :{}", s.kind.short_label(), s.port));
                btn.add_css_class("local-ai-server-tab");
                if s.id == active_id {
                    btn.add_css_class("active");
                }
                let sid = s.id.clone();
                let weak = Rc::downgrade(self);
                btn.connect_clicked(move |_| {
                    if let Some(st) = weak.upgrade() {
                        *st.selected_server_id.borrow_mut() = Some(sid.clone());
                        st.paint_pill();
                        st.paint_popover();
                    }
                });
                self.switcher_row.append(&btn);
            }
            self.switcher_row.set_visible(true);
        } else {
            self.switcher_row.set_visible(false);
        }

        let srv = self.selected_server(&snap).cloned();
        if let Some(s) = srv {
            self.head_icon.set_text(s.kind.icon());
            self.head_title
                .set_text(&format!("{} · :{}", s.kind.label(), s.port));
            self.head_chip.set_text(s.state.label());
            set_dot_class(&self.head_chip, s.state.css_class());

            let model_text = s.model.as_deref().unwrap_or("No model loaded");
            self.model_label.set_text(model_text);

            let mut chips = Vec::new();
            if let Some(ref b) = s.backend {
                chips.push(b.to_uppercase());
            } else if let Some(ref a) = s.arch {
                chips.push(a.to_string());
            }
            if let Some(ref d) = s.drafting {
                chips.push(format!("Spec: {}", d.to_uppercase()));
            }
            if let Some(ctx) = s.max_context {
                chips.push(format!("{} ctx", format_tokens(ctx)));
            }
            if let Some(st) = s.slots_total {
                let kv_str = if s.kv_held_tokens > 0 {
                    format!(" ({} KV)", format_tokens(s.kv_held_tokens))
                } else {
                    String::new()
                };
                chips.push(format!("Slots {}/{}{}", s.slots_active, st, kv_str));
            } else if let Some(kv_pct) = s.kv_cache_pct {
                chips.push(format!("KV {kv_pct:.0}%"));
            }
            self.runtime_chips.set_text(&chips.join(" · "));
            self.runtime_chips.set_visible(!chips.is_empty());

            // Live activity bar when reading prompt or generating.
            match s.state {
                ActivityState::ReadingPrompt => {
                    let read = s.live_prompt_read.unwrap_or(0);
                    let total = s.live_prompt_total.unwrap_or(0);
                    let frac = if total > 0 {
                        (read as f64 / total as f64).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let speed_s = s
                        .prefill_tok_s
                        .map(|v| format!(" · {} tok/s", format_tok_s(v)))
                        .unwrap_or_default();
                    let q_s = if s.queued_requests > 0 {
                        format!(" · {} queued", s.queued_requests)
                    } else {
                        String::new()
                    };
                    self.live_label.set_text(&format!(
                        "Reading prompt: {} / {}{speed_s}{q_s}",
                        format_tokens(read),
                        format_tokens(total)
                    ));
                    self.live_bar.set_fraction(frac);
                    self.live_box.set_visible(true);
                }
                ActivityState::Generating => {
                    let gen = s.live_generated.unwrap_or(0);
                    let tps = s
                        .tok_s_live
                        .map(|v| format!("{} tok/s", format_tok_s(v)))
                        .unwrap_or_else(|| "active".to_string());
                    let q_s = if s.queued_requests > 0 {
                        format!(" · {} queued", s.queued_requests)
                    } else {
                        String::new()
                    };
                    self.live_label.set_text(&format!(
                        "Generating: {} tokens · {tps}{q_s}",
                        format_tokens(gen)
                    ));
                    let frac = s
                        .kv_cache_pct
                        .map(|p| (p / 100.0).clamp(0.0, 1.0))
                        .unwrap_or(0.5);
                    self.live_bar.set_fraction(frac);
                    self.live_box.set_visible(true);
                }
                _ => {
                    self.live_box.set_visible(false);
                }
            }

            // Hardware & VRAM.
            self.paint_hardware(s.gpu.as_ref(), s.vram_experts, s.host_experts);

            // Charts.
            let has_tok = !s.history_tok_s.is_empty();
            let has_vram = !s.history_vram_pct.is_empty() || !s.history_gpu_util.is_empty();
            if has_tok || has_vram {
                let now_tps = s.tok_s_live.unwrap_or(0.0);
                let avg_tps = s.avg_decode_tok_s().unwrap_or(0.0);
                let peak_tps = s.history_tok_s.iter().copied().fold(0.0_f64, f64::max);
                self.tok_chart_header.set_text(&format!(
                    "Token Speed (60s)   Now {} · Avg {} · Peak {} t/s",
                    format_tok_s(now_tps),
                    format_tok_s(avg_tps),
                    format_tok_s(peak_tps),
                ));
                let vram_last = s.history_vram_pct.last().copied().unwrap_or(0.0);
                let util_last = s.history_gpu_util.last().copied().unwrap_or(0.0);
                self.vram_chart_header.set_text(&format!(
                    "VRAM & GPU Util (60s)   VRAM {vram_last:.0}% · GPU {util_last:.0}%",
                ));
                self.charts_box.set_visible(true);
                self.tok_chart_area.queue_draw();
                self.vram_chart_area.queue_draw();
            } else {
                self.charts_box.set_visible(false);
            }

            // Token totals 2x2 grid.
            let total_tok = s.total_tokens();
            if total_tok > 0 || s.total_requests > 0 {
                self.stat_total_val.set_text(&format_tokens(total_tok));
                self.stat_total_sub.set_text(&format!(
                    "{} in · {} out",
                    format_tokens(s.total_prompt_tokens),
                    format_tokens(s.total_output_tokens)
                ));
                if let Some(reuse_pct) = s.cache_reuse_pct() {
                    self.stat_cache_val.set_text(&format!("{reuse_pct:.1}%"));
                    self.stat_cache_sub
                        .set_text(&format!("{} cached", format_tokens(s.total_reused_tokens)));
                } else {
                    self.stat_cache_val.set_text("—");
                    self.stat_cache_sub.set_text("no cache data");
                }
                if let Some(avg_dec) = s.avg_decode_tok_s() {
                    self.stat_speed_val
                        .set_text(&format!("{} t/s", format_tok_s(avg_dec)));
                } else {
                    self.stat_speed_val.set_text("—");
                }
                if let Some(avg_pre) = s.avg_prefill_tok_s() {
                    self.stat_speed_sub
                        .set_text(&format!("{} t/s prefill", format_tok_s(avg_pre)));
                } else {
                    self.stat_speed_sub.set_text("decode average");
                }
                self.stat_reqs_val.set_text(&s.total_requests.to_string());
                if s.drafts_offered > 0 {
                    let acc = (s.drafts_accepted as f64 / s.drafts_offered as f64 * 100.0)
                        .clamp(0.0, 100.0);
                    self.stat_reqs_sub.set_text(&format!("Spec {acc:.0}% accept"));
                } else {
                    self.stat_reqs_sub.set_text("completed requests");
                }
                self.totals_grid.set_visible(true);
            } else {
                self.totals_grid.set_visible(false);
            }

            // Recent requests.
            while let Some(child) = self.recent_box.first_child() {
                self.recent_box.remove(&child);
            }
            if !s.recent_requests.is_empty() {
                let title = Label::new(Some("Recent requests"));
                title.add_css_class("local-ai-section-title");
                title.set_xalign(0.0);
                self.recent_box.append(&title);
                for req in s.recent_requests.iter().take(3) {
                    let cache_pct = if req.prompt_tokens > 0 {
                        (req.reused_tokens as f64 / req.prompt_tokens as f64 * 100.0)
                            .clamp(0.0, 100.0)
                    } else {
                        0.0
                    };
                    let tps_s = req
                        .decode_tok_s
                        .map(|v| format!("{} t/s", format_tok_s(v)))
                        .unwrap_or_else(|| "—".to_string());
                    let dur_s = req
                        .duration_s
                        .map(|d| format!("{d:.1}s"))
                        .unwrap_or_else(|| "—".to_string());
                    let fin_s = req
                        .finish
                        .as_deref()
                        .filter(|f| !f.is_empty() && *f != "stop")
                        .map(|f| format!(" · {f}"))
                        .unwrap_or_default();
                    let row = Label::new(Some(&format!(
                        "{} out · {} · {} in ({:.0}% cache) · {}{fin_s}",
                        format_tokens(req.output_tokens),
                        tps_s,
                        format_tokens(req.prompt_tokens),
                        cache_pct,
                        dur_s,
                    )));
                    row.add_css_class("local-ai-req-row");
                    row.set_xalign(0.0);
                    row.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                    self.recent_box.append(&row);
                }
                self.recent_box.set_visible(true);
            } else {
                self.recent_box.set_visible(false);
            }

            if let Some(ref hint) = s.auth_hint {
                self.notice_label.set_text(hint);
                self.notice_label.set_visible(true);
            } else {
                self.notice_label.set_visible(false);
            }

            let age_str = super::poll_age_secs()
                .map(|sec| {
                    if sec < 2 {
                        "updated just now".to_string()
                    } else {
                        format!("updated {sec}s ago")
                    }
                })
                .unwrap_or_default();
            self.footer_meta
                .set_text(&format!("{} · {}", s.base_url, age_str));

            let show_web = s.kind.has_web_ui();
            *self.active_web_url.borrow_mut() = show_web.then(|| s.base_url.clone());
            self.btn_web.set_visible(show_web);
        } else {
            // No server detected (shown when auto-hide is OFF).
            self.head_icon.set_text("◈");
            self.head_title.set_text("Local AI Monitor");
            self.head_chip.set_text("Idle");
            set_dot_class(&self.head_chip, "idle");
            self.model_label.set_text("No local AI server detected");
            self.runtime_chips.set_text(
                "Scanning Strata (:8080), llama.cpp, Ollama (:11434), vLLM (:8000), LM Studio (:1234)",
            );
            self.runtime_chips.set_visible(true);
            self.live_box.set_visible(false);
            self.paint_hardware(snap.host_gpu.as_ref(), None, None);

            if !snap.host_history_vram_pct.is_empty() {
                let vram_last = snap.host_history_vram_pct.last().copied().unwrap_or(0.0);
                let util_last = snap.host_history_gpu_util.last().copied().unwrap_or(0.0);
                self.tok_chart_header.set_text("Token Speed (60s)   No active server");
                self.vram_chart_header.set_text(&format!(
                    "VRAM & GPU Util (60s)   VRAM {vram_last:.0}% · GPU {util_last:.0}%",
                ));
                self.charts_box.set_visible(true);
                self.tok_chart_area.queue_draw();
                self.vram_chart_area.queue_draw();
            } else {
                self.charts_box.set_visible(false);
            }
            self.totals_grid.set_visible(false);
            self.recent_box.set_visible(false);
            self.notice_label.set_visible(false);
            self.footer_meta.set_text("Auto-scanning local inference endpoints");
            *self.active_web_url.borrow_mut() = None;
            self.btn_web.set_visible(false);
        }
    }

    fn paint_hardware(
        &self,
        gpu: Option<&GpuStats>,
        vram_experts: Option<u64>,
        host_experts: Option<u64>,
    ) {
        let Some(g) = gpu else {
            self.hw_box.set_visible(false);
            return;
        };
        self.hw_box.set_visible(true);
        self.gpu_title
            .set_text(g.name.as_deref().unwrap_or("GPU Telemetry"));

        let mut meta_parts = Vec::new();
        if let Some(t) = g.temp_c {
            meta_parts.push(format!("{t:.0}°C"));
        }
        if let Some(p) = g.power_w {
            if let Some(lim) = g.power_limit_w {
                meta_parts.push(format!("{p:.0}/{lim:.0}W"));
            } else {
                meta_parts.push(format!("{p:.0}W"));
            }
        }
        self.gpu_meta.set_text(&meta_parts.join(" · "));

        if let Some(pct) = g.vram_percent() {
            self.vram_label.set_text(&format!(
                "VRAM  {} / {} ({pct:.0}%)",
                format_bytes_gib(g.vram_used_bytes),
                format_bytes_gib(g.vram_total_bytes)
            ));
            self.vram_bar.set_fraction((pct / 100.0).clamp(0.0, 1.0));
            set_level_class(&self.vram_bar, vram_level_class(pct));
            self.vram_label.set_visible(true);
            self.vram_bar.set_visible(true);
        } else {
            self.vram_label.set_visible(false);
            self.vram_bar.set_visible(false);
        }

        if let Some(util) = g.gpu_util_pct {
            let clamped = util.clamp(0.0, 100.0);
            self.gpu_util_label
                .set_text(&format!("GPU Util  {clamped:.0}%"));
            self.gpu_util_bar.set_fraction(clamped / 100.0);
            set_level_class(
                &self.gpu_util_bar,
                if clamped >= 95.0 { "warn" } else { "ok" },
            );
            self.gpu_util_label.set_visible(true);
            self.gpu_util_bar.set_visible(true);
        } else {
            self.gpu_util_label.set_visible(false);
            self.gpu_util_bar.set_visible(false);
        }

        let mut sys_parts = Vec::new();
        if let (Some(used), Some(total)) = (g.ram_used_bytes, g.ram_total_bytes) {
            if total > 0 {
                sys_parts.push(format!(
                    "RAM {}/{}",
                    format_bytes_compact(used),
                    format_bytes_compact(total)
                ));
            }
        }
        if let Some(cpu) = g.cpu_pct {
            sys_parts.push(format!("CPU {cpu:.1}%"));
        }
        if let (Some(ve), Some(he)) = (vram_experts, host_experts) {
            sys_parts.push(format!("Experts {ve} VRAM / {he} RAM"));
        }
        self.sys_line.set_text(&sys_parts.join(" · "));
        self.sys_line.set_visible(!sys_parts.is_empty());
    }

    fn schedule_hover_close(self: &Rc<Self>) {
        let gen = self.close_gen.get().wrapping_add(1);
        self.close_gen.set(gen);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(180), move || {
            let Some(st) = weak.upgrade() else {
                return;
            };
            if st.close_gen.get() != gen {
                return;
            }
            if !st.button_hovered.get() && !st.pop_hovered.get() && !st.pinned.get() {
                st.pop.popdown();
            }
        });
    }
}

pub fn build_toolbar_widget(
    enabled: bool,
    auto_hide: bool,
    endpoints: Vec<String>,
    open_settings: Rc<dyn Fn()>,
) -> LocalAiToolbarWidget {
    super::set_config_only(enabled, auto_hide, endpoints);

    let button = Button::new();
    button.add_css_class("hud-button");
    button.add_css_class("local-ai-pill");
    button.update_property(&[gtk4::accessible::Property::Label("Local AI Monitor")]);

    let pill_box = Box::new(Orientation::Horizontal, 6);
    pill_box.set_valign(Align::Center);
    pill_box.set_halign(Align::Center);

    let dot = Box::new(Orientation::Horizontal, 0);
    dot.add_css_class("local-ai-dot");
    dot.add_css_class("idle");
    dot.set_valign(Align::Center);
    pill_box.append(&dot);

    let summary = Label::new(Some("Local AI"));
    summary.add_css_class("local-ai-summary");
    summary.set_valign(Align::Center);
    pill_box.append(&summary);

    let mini_spark = DrawingArea::new();
    mini_spark.add_css_class("local-ai-mini-spark");
    mini_spark.set_size_request(44, 18);
    mini_spark.set_valign(Align::Center);
    pill_box.append(&mini_spark);

    button.set_child(Some(&pill_box));

    // Hover / Click Popover
    let pop = Popover::new();
    pop.add_css_class("local-ai-pop");
    pop.set_position(PositionType::Bottom);
    pop.set_has_arrow(false);
    pop.set_offset(0, 6);
    pop.set_autohide(false);
    pop.set_can_focus(false);
    pop.set_parent(&button);

    let pop_root = Box::new(Orientation::Vertical, 8);
    pop_root.add_css_class("local-ai-pop-box");
    pop_root.set_size_request(380, -1);

    let switcher_row = Box::new(Orientation::Horizontal, 6);
    switcher_row.set_visible(false);
    pop_root.append(&switcher_row);

    let head = Box::new(Orientation::Horizontal, 8);
    head.add_css_class("usage-head");
    let head_icon = Label::new(Some("◈"));
    head_icon.add_css_class("local-ai-head-icon");
    head.append(&head_icon);
    let head_title = Label::new(Some("Local AI Monitor"));
    head_title.add_css_class("usage-head-name");
    head_title.set_halign(Align::Start);
    head_title.set_hexpand(true);
    head.append(&head_title);
    let head_chip = Label::new(Some("Idle"));
    head_chip.add_css_class("local-ai-status-chip");
    head_chip.add_css_class("idle");
    head.append(&head_chip);
    pop_root.append(&head);

    let model_label = Label::new(Some("No local AI server detected"));
    model_label.add_css_class("local-ai-model");
    model_label.set_xalign(0.0);
    model_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    model_label.set_max_width_chars(46);
    pop_root.append(&model_label);

    let runtime_chips = Label::new(None);
    runtime_chips.add_css_class("usage-meta");
    runtime_chips.set_xalign(0.0);
    runtime_chips.set_wrap(true);
    runtime_chips.set_max_width_chars(48);
    pop_root.append(&runtime_chips);

    let live_box = Box::new(Orientation::Vertical, 3);
    live_box.set_visible(false);
    let live_label = Label::new(None);
    live_label.add_css_class("usage-limit-label");
    live_label.set_xalign(0.0);
    let live_bar = ProgressBar::new();
    live_bar.add_css_class("usage-bar");
    live_bar.add_css_class("ok");
    live_box.append(&live_label);
    live_box.append(&live_bar);
    pop_root.append(&live_box);

    let sep1 = Separator::new(Orientation::Horizontal);
    sep1.add_css_class("usage-sep");
    pop_root.append(&sep1);

    let hw_box = Box::new(Orientation::Vertical, 4);
    let gpu_top = Box::new(Orientation::Horizontal, 8);
    let gpu_title = Label::new(Some("GPU"));
    gpu_title.add_css_class("usage-limit-label");
    gpu_title.set_hexpand(true);
    gpu_title.set_xalign(0.0);
    gpu_title.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    let gpu_meta = Label::new(None);
    gpu_meta.add_css_class("usage-meta");
    gpu_top.append(&gpu_title);
    gpu_top.append(&gpu_meta);
    hw_box.append(&gpu_top);

    let vram_label = Label::new(None);
    vram_label.add_css_class("usage-meta");
    vram_label.set_xalign(0.0);
    let vram_bar = ProgressBar::new();
    vram_bar.add_css_class("usage-bar");
    vram_bar.add_css_class("ok");
    hw_box.append(&vram_label);
    hw_box.append(&vram_bar);

    let gpu_util_label = Label::new(None);
    gpu_util_label.add_css_class("usage-meta");
    gpu_util_label.set_xalign(0.0);
    let gpu_util_bar = ProgressBar::new();
    gpu_util_bar.add_css_class("usage-bar");
    gpu_util_bar.add_css_class("ok");
    hw_box.append(&gpu_util_label);
    hw_box.append(&gpu_util_bar);

    let sys_line = Label::new(None);
    sys_line.add_css_class("usage-src");
    sys_line.set_xalign(0.0);
    sys_line.set_wrap(true);
    hw_box.append(&sys_line);
    pop_root.append(&hw_box);

    let charts_box = Box::new(Orientation::Vertical, 6);
    let (tok_frame, tok_chart_header, tok_chart_area) = chart_frame("Token Speed (60s)", 64);
    let (vram_frame, vram_chart_header, vram_chart_area) = chart_frame("VRAM & GPU Util (60s)", 64);
    charts_box.append(&tok_frame);
    charts_box.append(&vram_frame);
    pop_root.append(&charts_box);

    // 2x2 Token Totals Grid
    let totals_grid = Box::new(Orientation::Vertical, 6);
    let row_a = Box::new(Orientation::Horizontal, 6);
    let (c_tot, stat_total_val, stat_total_sub) = stat_card("Total Tokens");
    let (c_cache, stat_cache_val, stat_cache_sub) = stat_card("Prefix Cache");
    row_a.append(&c_tot);
    row_a.append(&c_cache);
    let row_b = Box::new(Orientation::Horizontal, 6);
    let (c_spd, stat_speed_val, stat_speed_sub) = stat_card("Avg Speed");
    let (c_req, stat_reqs_val, stat_reqs_sub) = stat_card("Requests");
    row_b.append(&c_spd);
    row_b.append(&c_req);
    totals_grid.append(&row_a);
    totals_grid.append(&row_b);
    pop_root.append(&totals_grid);

    let recent_box = Box::new(Orientation::Vertical, 3);
    recent_box.set_visible(false);
    pop_root.append(&recent_box);

    let notice_label = Label::new(None);
    notice_label.add_css_class("usage-warn");
    notice_label.set_xalign(0.0);
    notice_label.set_wrap(true);
    notice_label.set_visible(false);
    pop_root.append(&notice_label);

    let sep2 = Separator::new(Orientation::Horizontal);
    sep2.add_css_class("usage-sep");
    pop_root.append(&sep2);

    let footer = Box::new(Orientation::Horizontal, 6);
    let footer_meta = Label::new(None);
    footer_meta.add_css_class("usage-src");
    footer_meta.set_hexpand(true);
    footer_meta.set_xalign(0.0);
    footer_meta.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    footer.append(&footer_meta);

    let btn_refresh = Button::with_label("⟳");
    btn_refresh.add_css_class("local-ai-footer-btn");
    btn_refresh.set_tooltip_text(Some("Refresh local AI telemetry now"));
    footer.append(&btn_refresh);

    let btn_web = Button::with_label("Web UI");
    btn_web.add_css_class("local-ai-footer-btn");
    btn_web.set_tooltip_text(Some("Open local AI server Web UI in browser"));
    btn_web.set_visible(false);
    footer.append(&btn_web);

    let btn_settings = Button::from_icon_name("sd-gears-symbolic");
    btn_settings.add_css_class("local-ai-footer-btn");
    btn_settings.set_tooltip_text(Some("Open Local AI settings"));
    if let Some(img) = btn_settings.child().and_downcast::<Image>() {
        img.set_pixel_size(14);
    }
    footer.append(&btn_settings);

    pop_root.append(&footer);
    pop.set_child(Some(&pop_root));

    let inner = Rc::new(WidgetState {
        button: button.clone(),
        pill_box,
        dot,
        summary,
        mini_spark: mini_spark.clone(),
        pop: pop.clone(),
        switcher_row,
        head_icon,
        head_title,
        head_chip,
        model_label,
        runtime_chips,
        live_box,
        live_label,
        live_bar,
        hw_box,
        gpu_title,
        gpu_meta,
        vram_label,
        vram_bar,
        gpu_util_label,
        gpu_util_bar,
        sys_line,
        charts_box,
        tok_chart_header,
        tok_chart_area: tok_chart_area.clone(),
        vram_chart_header,
        vram_chart_area: vram_chart_area.clone(),
        totals_grid,
        stat_total_val,
        stat_total_sub,
        stat_cache_val,
        stat_cache_sub,
        stat_speed_val,
        stat_speed_sub,
        stat_reqs_val,
        stat_reqs_sub,
        recent_box,
        notice_label,
        footer_meta,
        btn_web: btn_web.clone(),
        enabled: Cell::new(enabled),
        auto_hide: Cell::new(auto_hide),
        compact: Cell::new(false),
        edge: Cell::new(ToolbarEdge::Top),
        pinned: Cell::new(false),
        button_hovered: Cell::new(false),
        pop_hovered: Cell::new(false),
        close_gen: Cell::new(0),
        selected_server_id: RefCell::new(None),
        snapshot: RefCell::new(LocalAiSnapshot::default()),
        active_web_url: RefCell::new(None),
    });

    ACTIVE_WIDGET.with(|cell| *cell.borrow_mut() = Some(Rc::downgrade(&inner)));

    // Cairo mini sparkline in the toolbar pill.
    mini_spark.set_draw_func({
        let weak = Rc::downgrade(&inner);
        move |_, cr, width, height| {
            let Some(st) = weak.upgrade() else { return };
            let snap = st.snapshot.borrow().clone();
            let theme = crate::theme::current_theme();
            let srv = st.selected_server(&snap);
            let w = f64::from(width);
            let h = f64::from(height);
            if let Some(s) = srv {
                if s.history_tok_s.iter().any(|v| *v > 0.0) {
                    let (r, g, b, _) = hex_rgba(&theme.cyan, 1.0);
                    draw_series(
                        cr,
                        w,
                        h,
                        &s.history_tok_s,
                        SeriesStyle {
                            fixed_max: None,
                            rgb: (r, g, b),
                            fill_alpha: 0.25,
                            line_width: 1.5,
                            pad_y: 2.0,
                        },
                    );
                    return;
                }
                if !s.history_vram_pct.is_empty() {
                    let last = s.history_vram_pct.last().copied().unwrap_or(0.0);
                    let hex = match vram_level_class(last) {
                        "crit" => &theme.red,
                        "warn" => &theme.yellow,
                        _ => &theme.green,
                    };
                    let (r, g, b, _) = hex_rgba(hex, 1.0);
                    draw_series(
                        cr,
                        w,
                        h,
                        &s.history_vram_pct,
                        SeriesStyle {
                            fixed_max: Some(100.0),
                            rgb: (r, g, b),
                            fill_alpha: 0.25,
                            line_width: 1.5,
                            pad_y: 2.0,
                        },
                    );
                    return;
                }
            }
            if !snap.host_history_vram_pct.is_empty() {
                let (r, g, b, _) = hex_rgba(&theme.accent, 1.0);
                draw_series(
                    cr,
                    w,
                    h,
                    &snap.host_history_vram_pct,
                    SeriesStyle {
                        fixed_max: Some(100.0),
                        rgb: (r, g, b),
                        fill_alpha: 0.22,
                        line_width: 1.4,
                        pad_y: 2.0,
                    },
                );
            }
        }
    });

    // Cairo Token Speed 60s chart in popover.
    tok_chart_area.set_draw_func({
        let weak = Rc::downgrade(&inner);
        move |_, cr, width, height| {
            let Some(st) = weak.upgrade() else { return };
            let snap = st.snapshot.borrow().clone();
            let theme = crate::theme::current_theme();
            let w = f64::from(width);
            let h = f64::from(height);
            draw_chart_grid(cr, w, h, &theme);
            if let Some(s) = st.selected_server(&snap) {
                let (r, g, b, _) = hex_rgba(&theme.cyan, 1.0);
                draw_series(
                    cr,
                    w,
                    h,
                    &s.history_tok_s,
                    SeriesStyle {
                        fixed_max: None,
                        rgb: (r, g, b),
                        fill_alpha: 0.26,
                        line_width: 2.0,
                        pad_y: 4.0,
                    },
                );
            }
        }
    });

    // Cairo VRAM & GPU Util 60s chart in popover.
    vram_chart_area.set_draw_func({
        let weak = Rc::downgrade(&inner);
        move |_, cr, width, height| {
            let Some(st) = weak.upgrade() else { return };
            let snap = st.snapshot.borrow().clone();
            let theme = crate::theme::current_theme();
            let w = f64::from(width);
            let h = f64::from(height);
            draw_chart_grid(cr, w, h, &theme);
            let (vram_hist, util_hist) = match st.selected_server(&snap) {
                Some(s) => (&s.history_vram_pct, &s.history_gpu_util),
                None => (&snap.host_history_vram_pct, &snap.host_history_gpu_util),
            };
            let vram_last = vram_hist.last().copied().unwrap_or(0.0);
            let vram_hex = match vram_level_class(vram_last) {
                "crit" => &theme.red,
                "warn" => &theme.yellow,
                _ => &theme.green,
            };
            let (vr, vg, vb, _) = hex_rgba(vram_hex, 1.0);
            draw_series(
                cr,
                w,
                h,
                vram_hist,
                SeriesStyle {
                    fixed_max: Some(100.0),
                    rgb: (vr, vg, vb),
                    fill_alpha: 0.22,
                    line_width: 2.0,
                    pad_y: 4.0,
                },
            );

            let (ur, ug, ub, _) = hex_rgba(&theme.blue, 1.0);
            draw_series(
                cr,
                w,
                h,
                util_hist,
                SeriesStyle {
                    fixed_max: Some(100.0),
                    rgb: (ur, ug, ub),
                    fill_alpha: 0.0,
                    line_width: 1.5,
                    pad_y: 4.0,
                },
            );
        }
    });

    // Hover & click wiring.
    let btn_motion = EventControllerMotion::new();
    btn_motion.connect_enter({
        let weak = Rc::downgrade(&inner);
        move |_, _, _| {
            let Some(st) = weak.upgrade() else { return };
            if st.button.has_css_class(crate::toolbar_reorder::CLASS) {
                return;
            }
            st.button_hovered.set(true);
            st.close_gen.set(st.close_gen.get().wrapping_add(1));
            if !st.pop.is_visible() {
                st.paint_popover();
                st.pop.popup();
            }
            if cfg!(not(test)) && super::poll_age_secs().is_none_or(|a| a >= 1) {
                request_poll(false);
            }
        }
    });
    btn_motion.connect_leave({
        let weak = Rc::downgrade(&inner);
        move |_| {
            let Some(st) = weak.upgrade() else { return };
            st.button_hovered.set(false);
            st.schedule_hover_close();
        }
    });
    button.add_controller(btn_motion);

    let pop_motion = EventControllerMotion::new();
    pop_motion.connect_enter({
        let weak = Rc::downgrade(&inner);
        move |_, _, _| {
            let Some(st) = weak.upgrade() else { return };
            st.pop_hovered.set(true);
            st.close_gen.set(st.close_gen.get().wrapping_add(1));
        }
    });
    pop_motion.connect_leave({
        let weak = Rc::downgrade(&inner);
        move |_| {
            let Some(st) = weak.upgrade() else { return };
            st.pop_hovered.set(false);
            st.schedule_hover_close();
        }
    });
    pop_root.add_controller(pop_motion);

    button.connect_clicked({
        let weak = Rc::downgrade(&inner);
        move |_| {
            let Some(st) = weak.upgrade() else { return };
            let next_pinned = !st.pinned.get();
            st.pinned.set(next_pinned);
            if next_pinned {
                st.paint_popover();
                st.pop.popup();
            } else {
                st.pop.popdown();
            }
        }
    });

    pop.connect_closed({
        let weak = Rc::downgrade(&inner);
        move |_| {
            if let Some(st) = weak.upgrade() {
                st.pinned.set(false);
            }
        }
    });

    button.connect_unmap({
        let weak = Rc::downgrade(&inner);
        move |_| {
            if let Some(st) = weak.upgrade() {
                st.pinned.set(false);
                st.button_hovered.set(false);
                st.pop_hovered.set(false);
                st.pop.popdown();
            }
        }
    });
    {
        let pop = pop.clone();
        button.connect_destroy(move |_| {
            pop.unparent();
        });
    }

    btn_refresh.connect_clicked(|_| {
        request_poll(true);
    });

    btn_web.connect_clicked({
        let weak = Rc::downgrade(&inner);
        move |_| {
            let Some(st) = weak.upgrade() else { return };
            let url = st.active_web_url.borrow().clone();
            if let Some(url) = url {
                let _ = std::process::Command::new("xdg-open").arg(url).spawn();
            }
        }
    });

    btn_settings.connect_clicked({
        let weak = Rc::downgrade(&inner);
        let open_settings = Rc::clone(&open_settings);
        move |_| {
            if let Some(st) = weak.upgrade() {
                st.pinned.set(false);
                st.pop.popdown();
            }
            open_settings();
        }
    });

    inner.update_visibility();
    inner.paint_pill();

    LocalAiToolbarWidget { button, inner }
}

impl LocalAiToolbarWidget {
    pub fn set_compact(&self, compact: bool) {
        if self.inner.compact.replace(compact) != compact {
            self.inner.paint_pill();
        }
    }

    pub fn set_edge(&self, edge: ToolbarEdge) {
        if self.inner.edge.replace(edge) != edge {
            self.inner.pop.set_position(match edge {
                ToolbarEdge::Top => PositionType::Bottom,
                ToolbarEdge::Bottom => PositionType::Top,
                ToolbarEdge::Left => PositionType::Right,
                ToolbarEdge::Right => PositionType::Left,
            });
            self.inner.paint_pill();
        }
    }

    pub fn popdown(&self) {
        self.inner.pinned.set(false);
        self.inner.button_hovered.set(false);
        self.inner.pop_hovered.set(false);
        self.inner.pop.popdown();
    }

    #[cfg(test)]
    pub fn apply_snapshot(&self, snapshot: LocalAiSnapshot) {
        *self.inner.snapshot.borrow_mut() = snapshot;
        self.inner.update_visibility();
        self.inner.paint_pill();
        if self.inner.pop.is_visible() {
            self.inner.paint_popover();
        }
    }

    #[cfg(test)]
    pub fn set_config_for_test(&self, enabled: bool, auto_hide: bool) {
        self.inner.enabled.set(enabled);
        self.inner.auto_hide.set(auto_hide);
        self.inner.update_visibility();
        self.inner.paint_pill();
    }

    #[cfg(test)]
    pub fn summary_text(&self) -> String {
        self.inner.summary.text().to_string()
    }

    #[cfg(test)]
    pub fn popover_model_text(&self) -> String {
        self.inner.model_label.text().to_string()
    }
}

pub fn apply_visibility_from_config(enabled: bool, auto_hide: bool) {
    ACTIVE_WIDGET.with(|cell| {
        if let Some(st) = cell.borrow().as_ref().and_then(Weak::upgrade) {
            st.enabled.set(enabled);
            st.auto_hide.set(auto_hide);
            st.update_visibility();
            st.paint_pill();
            if st.pop.is_visible() {
                st.paint_popover();
            }
        }
    });
}

pub fn theme_changed() {
    ACTIVE_WIDGET.with(|cell| {
        if let Some(st) = cell.borrow().as_ref().and_then(Weak::upgrade) {
            st.mini_spark.queue_draw();
            if st.pop.is_visible() {
                st.tok_chart_area.queue_draw();
                st.vram_chart_area.queue_draw();
            }
        }
    });
}

pub fn request_poll(force_full: bool) {
    let should_run = ACTIVE_WIDGET.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some_and(|st| st.enabled.get())
    });
    if !should_run {
        return;
    }
    glib::MainContext::default().spawn_local(async move {
        let res = gtk4::gio::spawn_blocking(move || super::poll_if_needed(force_full)).await;
        if let Ok(Some(snap)) = res {
            ACTIVE_WIDGET.with(|cell| {
                if let Some(st) = cell.borrow().as_ref().and_then(Weak::upgrade) {
                    *st.snapshot.borrow_mut() = snap;
                    st.update_visibility();
                    st.paint_pill();
                    if st.pop.is_visible() {
                        st.paint_popover();
                    }
                }
            });
        }
    });
}
