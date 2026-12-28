//! Settings → Code Graph: master ON/OFF switch, harness wiring, opened harnesses
//! with Green/Yellow/Red opt-in badges, and per-project Auto-ON + token savings table.
use super::*;
use std::collections::BTreeSet;
use super_desktop::code_graph::{settings as cg_settings, telemetry as cg_tel, CodeGraphSettings, SUPPORTED_LANGUAGES};

pub(in crate::harness_settings) fn home_status_summary() -> String {
    let cfg = cg_settings::load().unwrap_or_default();
    if !cfg.enabled {
        return "Off".to_string();
    }
    let tot = cg_tel::total_stats();
    if tot.tokens_saved > 0 {
        format!("On · ~{} saved", cg_tel::format_tokens(tot.tokens_saved))
    } else {
        "On".to_string()
    }
}

fn collect_projects(
    state: &AppState,
    cfg: &CodeGraphSettings,
    stats: &std::collections::BTreeMap<String, cg_tel::ProjectStats>,
) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let add = |raw: &str, set: &mut BTreeSet<String>| {
        let c = cg_settings::canonical_dir(raw);
        if !c.is_empty() && c != "/" {
            set.insert(c);
        }
    };
    if let Some(ws) = state.workspace_dir.as_deref() {
        add(ws, &mut seen);
    }
    for d in &state.recent_dirs {
        add(d, &mut seen);
    }
    for d in &state.used_dirs {
        add(d, &mut seen);
    }
    for t in &state.terminals {
        if let Some(ws) = t.workspace_dir.as_deref() {
            add(ws, &mut seen);
        }
    }
    for k in cfg.auto_projects.keys() {
        add(k, &mut seen);
    }
    for k in stats.keys() {
        add(k, &mut seen);
    }
    seen.into_iter().collect()
}

pub(in crate::harness_settings) fn build(
    state: &Rc<RefCell<AppState>>,
    on_open_stats: Rc<dyn Fn()>,
) -> (Box, Rc<dyn Fn()>) {
    let root = settings_page_root();

    // Section 1: Master Switch + Totals + Harness Wiring
    let (_, body) = section_card(&root, "", "Code Graph MCP");
    body.append(&hint(
        "Native Rust SQLite FTS5 code graph built into SUPER DESKTOP. Gives coding agents exact symbol slices, call/scene impact, and cross-file traces to cut token usage.",
    ));

    let master_row = Box::new(Orientation::Horizontal, 12);
    let master_words = Box::new(Orientation::Vertical, 3);
    master_words.set_hexpand(true);
    let master_title = Label::new(Some("Enable Code Graph MCP"));
    master_title.add_css_class("settings-entry-title");
    master_title.set_xalign(0.0);
    master_words.append(&master_title);
    let master_desc = Label::new(Some(
        "Turn the whole Code Graph feature on or off. Individual terminals must still opt in (or enable Auto-ON per project below).",
    ));
    master_desc.add_css_class("launcher-note");
    master_desc.set_xalign(0.0);
    master_desc.set_wrap(true);
    master_words.append(&master_desc);
    let sw_enabled = gtk4::Switch::new();
    sw_enabled.set_widget_name("code-graph-enabled");
    sw_enabled.set_valign(Align::Center);
    master_row.append(&master_words);
    master_row.append(&sw_enabled);
    body.append(&master_row);

    let totals_label = Label::new(None);
    totals_label.add_css_class("launcher-value");
    totals_label.set_xalign(0.0);
    totals_label.set_wrap(true);
    body.append(&totals_label);

    let langs_label = hint(&format!("Languages: {SUPPORTED_LANGUAGES}"));
    body.append(&langs_label);

    let actions = Box::new(Orientation::Horizontal, 8);
    actions.add_css_class("launcher-actions");
    let btn_stats = Button::with_label("Statistics Usage");
    btn_stats.set_widget_name("code-graph-stats-btn");
    btn_stats.add_css_class("launcher-btn");
    btn_stats.add_css_class("launcher-btn-primary");
    btn_stats.connect_clicked(move |_| on_open_stats());
    let btn_wire = Button::with_label("Wire into installed harnesses");
    btn_wire.add_css_class("launcher-btn");
    let btn_copy = Button::with_label("Copy MCP config");
    btn_copy.add_css_class("launcher-btn");
    actions.append(&btn_stats);
    actions.append(&btn_wire);
    actions.append(&btn_copy);
    body.append(&actions);

    let wire_status = Label::new(None);
    wire_status.add_css_class("launcher-note");
    wire_status.set_xalign(0.0);
    wire_status.set_wrap(true);
    body.append(&wire_status);

    let wiring_list = Box::new(Orientation::Vertical, 4);
    body.append(&wiring_list);

    // Section 2: Opened harnesses (live Green/Yellow/Red state + per-terminal opt-in)
    let (_, open_body) = section_card(&root, "", "Opened harnesses");
    open_body.append(&hint(
        "Each open terminal shows its harness icon and Code Graph state: Green (active), Yellow (enabled, idle), Red (disabled / not opted in).",
    ));
    let open_list = Box::new(Orientation::Vertical, 6);
    open_body.append(&open_list);

    // Section 3: Projects Auto-ON & token savings table
    let (_, proj_body) = section_card(&root, "", "Projects Auto-ON & token savings");
    proj_body.append(&hint(
        "Projects listed from your SUPER DESKTOP directories history. Toggle Auto-ON to opt new terminals in that project into Code Graph MCP automatically.",
    ));
    let proj_list = Box::new(Orientation::Vertical, 6);
    proj_body.append(&proj_list);

    let painting = Rc::new(Cell::new(false));
    let refresh_slot: super::RefreshSlot = Rc::new(RefCell::new(None));

    let refresh: Rc<dyn Fn()> = Rc::new({
        let state = Rc::clone(state);
        let sw_enabled = sw_enabled.clone();
        let totals_label = totals_label.clone();
        let wiring_list = wiring_list.clone();
        let open_list = open_list.clone();
        let proj_list = proj_list.clone();
        let painting = Rc::clone(&painting);
        let slot = Rc::clone(&refresh_slot);
        move || {
            let cfg = cg_settings::load().unwrap_or_default();
            painting.set(true);
            sw_enabled.set_active(cfg.enabled);
            painting.set(false);

            let tot = cg_tel::total_stats();
            let pct = cg_tel::reduction_pct(tot.tokens_saved, tot.avoided_tokens);
            totals_label.set_text(&format!(
                "~{} tokens saved ({}% reduction) across {} queries",
                cg_tel::format_tokens(tot.tokens_saved),
                pct,
                tot.queries
            ));

            // Repaint wiring status
            while let Some(c) = wiring_list.first_child() {
                wiring_list.remove(&c);
            }
            let exe = cg_settings::executable();
            for st in cg_settings::detect_harness_wiring(&exe) {
                let row = Box::new(Orientation::Horizontal, 8);
                let pill = Label::new(Some(if st.wired_to_sd {
                    "● SD Native"
                } else if st.wired_other {
                    "● External"
                } else {
                    "○ Not wired"
                }));
                pill.add_css_class("cg-pill");
                pill.add_css_class(if st.wired_to_sd {
                    "cg-green"
                } else if st.wired_other {
                    "cg-yellow"
                } else {
                    "cg-red"
                });
                let name = Label::new(Some(st.label));
                name.add_css_class("launcher-value");
                name.set_hexpand(true);
                name.set_xalign(0.0);
                row.append(&name);
                row.append(&pill);
                wiring_list.append(&row);
            }

            // Repaint opened harnesses
            while let Some(c) = open_list.first_child() {
                open_list.remove(&c);
            }
            let st_snap = state.borrow().clone();
            if !cfg.enabled {
                open_list.append(&hint("Code Graph MCP is turned OFF above."));
            } else if st_snap.terminals.is_empty() {
                open_list.append(&hint("No harness terminals are open right now."));
            } else {
                let light = crate::theme::current_theme().mode == "light";
                for term in &st_snap.terminals {
                    let row = Box::new(Orientation::Horizontal, 10);
                    if let Some(logo) = crate::brand::logo_path(&term.agent_type, light) {
                        let img = Image::from_file(logo);
                        img.set_pixel_size(18);
                        row.append(&img);
                    }
                    let proj = term
                        .workspace_dir
                        .as_deref()
                        .unwrap_or("—");
                    let bstate = cg_tel::session_state(&term.session_name, proj, &cfg);
                    let info = Box::new(Orientation::Vertical, 2);
                    info.set_hexpand(true);
                    let hname = crate::tmux::get_agent_config(&term.agent_type).name;
                    let title = Label::new(Some(&format!(
                        "{hname} · {}",
                        crate::state::display_dir(proj)
                    )));
                    title.add_css_class("settings-entry-title");
                    title.set_xalign(0.0);
                    title.set_ellipsize(pango::EllipsizeMode::End);
                    info.append(&title);
                    let sub = Label::new(Some(&format!(
                        "{} queries · ~{} tokens saved",
                        bstate.queries,
                        cg_tel::format_tokens(bstate.tokens_saved)
                    )));
                    sub.add_css_class("launcher-note");
                    sub.set_xalign(0.0);
                    info.append(&sub);
                    row.append(&info);

                    let pill = Label::new(Some(&format!("● {}", bstate.color.label())));
                    pill.add_css_class("cg-pill");
                    pill.add_css_class(bstate.color.css_class());
                    pill.set_valign(Align::Center);
                    row.append(&pill);

                    let sw = gtk4::Switch::new();
                    sw.set_valign(Align::Center);
                    sw.set_active(bstate.opted_in);
                    let sess = term.session_name.clone();
                    let agent = term.agent_type.clone();
                    let proj_owned = proj.to_string();
                    let tid = term.id.clone();
                    let state_cb = Rc::clone(&state);
                    let slot_cb = Rc::clone(&slot);
                    sw.connect_active_notify(move |sw| {
                        let next = sw.is_active();
                        cg_tel::set_session_opt_in(&sess, &agent, &proj_owned, next);
                        if next {
                            let _ = cg_settings::ensure_project_instructions(&proj_owned);
                        }
                        {
                            let mut st_mut = state_cb.borrow_mut();
                            if let Some(t) = st_mut.terminals.iter_mut().find(|x| x.id == tid) {
                                t.code_graph_opt_in = Some(next);
                            }
                            crate::state::save_state_async(st_mut.clone());
                        }
                        if let Some(cb) = slot_cb.borrow().as_ref() {
                            cb();
                        }
                    });
                    row.append(&sw);
                    open_list.append(&row);
                }
            }

            // Repaint projects table
            while let Some(c) = proj_list.first_child() {
                proj_list.remove(&c);
            }
            let pstats = cg_tel::all_project_stats();
            let projects = collect_projects(&st_snap, &cfg, &pstats);
            if projects.is_empty() {
                proj_list.append(&hint("No project directories recorded yet. Open a terminal in a project folder to see it here."));
                return;
            }
            let hdr = Box::new(Orientation::Horizontal, 10);
            for (lbl_txt, expand) in [("Project", true), ("Queries", false), ("Saved", false), ("Auto-ON", false)] {
                let l = Label::new(Some(lbl_txt));
                l.add_css_class("launcher-note");
                l.set_xalign(if expand { 0.0 } else { 1.0 });
                l.set_hexpand(expand);
                if !expand {
                    l.set_width_chars(8);
                }
                hdr.append(&l);
            }
            proj_list.append(&hdr);

            for dir in projects {
                let row = Box::new(Orientation::Horizontal, 10);
                let path_lbl = Label::new(Some(&crate::state::display_dir(&dir)));
                path_lbl.add_css_class("launcher-value");
                path_lbl.set_hexpand(true);
                path_lbl.set_xalign(0.0);
                path_lbl.set_ellipsize(pango::EllipsizeMode::Middle);
                path_lbl.set_tooltip_text(Some(&dir));
                row.append(&path_lbl);

                let st_row = pstats.get(&dir);
                let q_lbl = Label::new(Some(&st_row.map_or("0".into(), |s| s.queries.to_string())));
                q_lbl.add_css_class("launcher-note");
                q_lbl.set_xalign(1.0);
                q_lbl.set_width_chars(8);
                row.append(&q_lbl);

                let s_lbl = Label::new(Some(&format!(
                    "~{}",
                    cg_tel::format_tokens(st_row.map_or(0, |s| s.tokens_saved))
                )));
                s_lbl.add_css_class("launcher-value");
                s_lbl.set_xalign(1.0);
                s_lbl.set_width_chars(8);
                row.append(&s_lbl);

                let sw = gtk4::Switch::new();
                sw.set_valign(Align::Center);
                sw.set_active(cfg.is_project_auto_enabled(&dir));
                let dir_key = dir.clone();
                let slot_cb = Rc::clone(&slot);
                sw.connect_active_notify(move |sw| {
                    let mut next = cg_settings::load().unwrap_or_default();
                    let on = sw.is_active();
                    next.set_project_auto(&dir_key, on);
                    let _ = cg_settings::save(&next);
                    if on {
                        let _ = cg_settings::ensure_project_instructions(&dir_key);
                    }
                    if let Some(cb) = slot_cb.borrow().as_ref() {
                        cb();
                    }
                });
                row.append(&sw);
                proj_list.append(&row);
            }
        }
    });
    *refresh_slot.borrow_mut() = Some(Rc::clone(&refresh));

    sw_enabled.connect_active_notify({
        let painting = Rc::clone(&painting);
        let refresh = Rc::clone(&refresh);
        let wire_status = wire_status.clone();
        move |sw| {
            if painting.get() {
                return;
            }
            let mut cfg = cg_settings::load().unwrap_or_default();
            cfg.enabled = sw.is_active();
            match cg_settings::save(&cfg) {
                Ok(()) => {
                    if cfg.enabled {
                        let exe = cg_settings::executable();
                        let results = cg_settings::wire_harnesses(&exe);
                        let ok_n = results.iter().filter(|r| r.ok).count();
                        wire_status.set_text(&format!(
                            "Code Graph MCP is ON (wired {ok_n}/{} installed harnesses).",
                            results.len()
                        ));
                    } else {
                        wire_status.set_text("Code Graph MCP is OFF.");
                    }
                    refresh();
                }
                Err(e) => wire_status.set_text(&format!("Could not save settings: {e}")),
            }
        }
    });

    btn_wire.connect_clicked({
        let refresh = Rc::clone(&refresh);
        let wire_status = wire_status.clone();
        move |_| {
            let exe = cg_settings::executable();
            let results = cg_settings::wire_harnesses(&exe);
            let ok_n = results.iter().filter(|r| r.ok).count();
            wire_status.set_text(&format!(
                "Wired {ok_n}/{} harnesses to {} code-graph serve.",
                results.len(),
                exe.display()
            ));
            refresh();
        }
    });

    btn_copy.connect_clicked({
        let wire_status = wire_status.clone();
        move |btn| {
            let exe = cg_settings::executable();
            btn.clipboard().set_text(&cg_settings::connection_config(&exe));
            wire_status.set_text("Copied Code Graph MCP config to clipboard.");
        }
    });

    refresh();
    (root, refresh)
}

fn kpi_tile(label_text: &str, value_text: &str, sub_text: Option<&str>, green: bool) -> Box {
    let card = Box::new(Orientation::Vertical, 3);
    card.add_css_class("cg-kpi-card");
    card.set_hexpand(true);
    let lbl = Label::new(Some(label_text));
    lbl.add_css_class("cg-kpi-label");
    lbl.set_xalign(0.0);
    let val = Label::new(Some(value_text));
    val.add_css_class(if green { "cg-kpi-value-green" } else { "cg-kpi-value" });
    val.set_xalign(0.0);
    val.set_ellipsize(pango::EllipsizeMode::End);
    card.append(&lbl);
    card.append(&val);
    if let Some(sub) = sub_text {
        let s = Label::new(Some(sub));
        s.add_css_class("cg-kpi-sub");
        s.set_xalign(0.0);
        s.set_ellipsize(pango::EllipsizeMode::End);
        card.append(&s);
    }
    card
}

fn cell(text: &str, width_chars: i32, align: f32, class: Option<&str>) -> Label {
    let l = Label::new(Some(text));
    l.set_xalign(align);
    if width_chars > 0 {
        l.set_width_chars(width_chars);
    } else {
        l.set_hexpand(true);
        l.set_ellipsize(pango::EllipsizeMode::Middle);
    }
    if let Some(c) = class {
        l.add_css_class(c);
    }
    l
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StatsPeriod {
    Days7,
    Days30,
    Days90,
    All,
}

impl StatsPeriod {
    fn days(self) -> Option<usize> {
        match self {
            Self::Days7 => Some(7),
            Self::Days30 => Some(30),
            Self::Days90 => Some(90),
            Self::All => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::Days90 => "90d",
            Self::All => "All",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChartMetric {
    Tokens,
    Usd,
    Queries,
}

impl ChartMetric {
    fn label(self) -> &'static str {
        match self {
            Self::Tokens => "Tokens",
            Self::Usd => "Est. $",
            Self::Queries => "Queries",
        }
    }
}

fn hex_to_rgb(hex: &str) -> (f64, f64, f64) {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() >= 6 {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&clean[0..2], 16),
            u8::from_str_radix(&clean[2..4], 16),
            u8::from_str_radix(&clean[4..6], 16),
        ) {
            return (f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0);
        }
    }
    (0.53, 0.68, 0.49)
}

fn harness_chart_hex(harness: &str, idx: usize, theme: &crate::theme::OmarchyTheme) -> String {
    match harness {
        "antigravity" => theme.green.clone(),
        "claude" => theme.orange.clone(),
        "codex" => theme.cyan.clone(),
        "opencode" => theme.magenta.clone(),
        "grok" => theme.yellow.clone(),
        "cursor" => theme.blue.clone(),
        _ => match idx % 6 {
            0 => theme.green.clone(),
            1 => theme.cyan.clone(),
            2 => theme.blue.clone(),
            3 => theme.magenta.clone(),
            4 => theme.orange.clone(),
            _ => theme.yellow.clone(),
        },
    }
}

const CHART_PAD_LEFT: f64 = 52.0;
const CHART_PAD_RIGHT: f64 = 14.0;
const CHART_PAD_TOP: f64 = 14.0;
const CHART_PAD_BOTTOM: f64 = 24.0;

fn bar_index_at(x: f64, width: f64, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let plot_w = (width - CHART_PAD_LEFT - CHART_PAD_RIGHT).max(1.0);
    if x < CHART_PAD_LEFT || x > CHART_PAD_LEFT + plot_w {
        return None;
    }
    let idx = (((x - CHART_PAD_LEFT) / plot_w) * count as f64).floor() as isize;
    if idx >= 0 && (idx as usize) < count {
        Some(idx as usize)
    } else {
        None
    }
}

fn rounded_bar_path(cr: &gtk4::cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.min(w * 0.5).min(h).max(0.0);
    if r <= 0.1 {
        cr.rectangle(x, y, w, h);
        return;
    }
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + r, y + r, r, pi, 1.5 * pi);
    cr.arc(x + w - r, y + r, r, 1.5 * pi, 2.0 * pi);
    cr.line_to(x + w, y + h);
    cr.line_to(x, y + h);
    cr.close_path();
}

pub(crate) fn draw_daily_chart(
    cr: &gtk4::cairo::Context,
    width: f64,
    height: f64,
    snap: &cg_tel::AnalyticsSnapshot,
    metric: ChartMetric,
    hovered_idx: Option<usize>,
    theme: &crate::theme::OmarchyTheme,
) {
    if width <= 40.0 || height <= 40.0 {
        return;
    }
    let fg = hex_to_rgb(&theme.light_foreground);
    let bright = hex_to_rgb(&theme.bright_foreground);
    let grid = hex_to_rgb(&theme.dark_foreground);
    let green = hex_to_rgb(&theme.green);
    let cyan = hex_to_rgb(&theme.cyan);
    let blue = hex_to_rgb(&theme.blue);
    let red = hex_to_rgb(&theme.red);

    let plot_x = CHART_PAD_LEFT;
    let plot_y = CHART_PAD_TOP;
    let plot_w = (width - CHART_PAD_LEFT - CHART_PAD_RIGHT).max(1.0);
    let plot_h = (height - CHART_PAD_TOP - CHART_PAD_BOTTOM).max(1.0);
    let base_y = plot_y + plot_h;

    cr.select_font_face("monospace", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Normal);
    cr.set_font_size(10.0);

    let n = snap.daily.len();
    let max_val: f64 = snap
        .daily
        .iter()
        .map(|d| match metric {
            ChartMetric::Tokens => d.tokens_saved as f64,
            ChartMetric::Usd => d.est_usd_saved,
            ChartMetric::Queries => (d.queries + d.errors) as f64,
        })
        .fold(0.0_f64, f64::max);
    let scale_max = if max_val <= 0.0 {
        1.0
    } else {
        match metric {
            ChartMetric::Tokens => max_val * 1.12,
            ChartMetric::Usd => max_val * 1.15,
            ChartMetric::Queries => (max_val * 1.15).ceil().max(1.0),
        }
    };

    // Gridlines & Y-axis labels
    cr.set_line_width(1.0);
    for frac in [0.0, 0.25, 0.5, 0.75, 1.0] {
        let y = (base_y - plot_h * frac).round() + 0.5;
        cr.set_source_rgba(grid.0, grid.1, grid.2, if frac == 0.0 { 0.35 } else { 0.16 });
        cr.move_to(plot_x, y);
        cr.line_to(plot_x + plot_w, y);
        let _ = cr.stroke();

        if frac == 0.0 || frac == 0.5 || frac == 1.0 {
            let v = scale_max * frac;
            let tick = match metric {
                ChartMetric::Tokens => {
                    if v <= 0.0 {
                        "0".to_string()
                    } else {
                        cg_tel::format_tokens(v.round() as u64)
                    }
                }
                ChartMetric::Usd => cg_tel::format_usd(v),
                ChartMetric::Queries => format!("{:.0}", v.round()),
            };
            if let Ok(ext) = cr.text_extents(&tick) {
                cr.set_source_rgba(fg.0, fg.1, fg.2, 0.85);
                cr.move_to(plot_x - ext.width() - 8.0, y + ext.height() * 0.35);
                let _ = cr.show_text(&tick);
            }
        }
    }

    if n == 0 || max_val <= 0.0 {
        let msg = "No Code Graph queries in this period";
        cr.set_font_size(11.5);
        if let Ok(ext) = cr.text_extents(msg) {
            cr.set_source_rgba(fg.0, fg.1, fg.2, 0.75);
            cr.move_to(
                plot_x + (plot_w - ext.width()) * 0.5,
                plot_y + (plot_h + ext.height()) * 0.5,
            );
            let _ = cr.show_text(msg);
        }
        return;
    }

    // Build stable harness order for stacked bars
    let harness_order: Vec<String> = snap.by_harness.iter().map(|h| h.harness.clone()).collect();
    let slot_w = plot_w / n as f64;
    let gap = (slot_w * 0.22).clamp(1.0, 8.0);
    let bar_w = (slot_w - gap).max(2.0);
    let radius = (bar_w * 0.25).clamp(1.0, 4.0);

    for (i, d) in snap.daily.iter().enumerate() {
        let slot_x = plot_x + i as f64 * slot_w;
        let bx = slot_x + (slot_w - bar_w) * 0.5;
        let is_hover = hovered_idx == Some(i);

        if is_hover {
            cr.set_source_rgba(bright.0, bright.1, bright.2, 0.07);
            cr.rectangle(slot_x, plot_y, slot_w, plot_h);
            let _ = cr.fill();
        }

        match metric {
            ChartMetric::Tokens => {
                if d.tokens_saved > 0 {
                    let total_h = ((d.tokens_saved as f64 / scale_max) * plot_h).max(2.0);
                    if d.by_harness.len() <= 1 && harness_order.len() <= 1 {
                        let c = harness_order
                            .first()
                            .map(|h| hex_to_rgb(&harness_chart_hex(h, 0, theme)))
                            .unwrap_or(green);
                        cr.set_source_rgba(c.0, c.1, c.2, if is_hover { 1.0 } else { 0.88 });
                        rounded_bar_path(cr, bx, base_y - total_h, bar_w, total_h, radius);
                        let _ = cr.fill();
                    } else {
                        let mut cur_y = base_y;
                        let mut remaining = d.tokens_saved;
                        let present: Vec<(usize, &String, u64)> = harness_order
                            .iter()
                            .enumerate()
                            .filter_map(|(hidx, h)| {
                                d.by_harness.get(h).copied().filter(|&v| v > 0).map(|v| (hidx, h, v))
                            })
                            .collect();
                        if present.is_empty() {
                            cr.set_source_rgba(green.0, green.1, green.2, if is_hover { 1.0 } else { 0.88 });
                            rounded_bar_path(cr, bx, base_y - total_h, bar_w, total_h, radius);
                            let _ = cr.fill();
                        } else {
                            for (p_idx, (hidx, h, val)) in present.iter().enumerate() {
                                let is_top = p_idx + 1 == present.len();
                                let seg_h = if is_top {
                                    (cur_y - (base_y - total_h)).max(1.0)
                                } else {
                                    (((*val as f64) / d.tokens_saved as f64) * total_h).max(1.0)
                                };
                                let seg_y = cur_y - seg_h;
                                let c = hex_to_rgb(&harness_chart_hex(h, *hidx, theme));
                                cr.set_source_rgba(c.0, c.1, c.2, if is_hover { 1.0 } else { 0.88 });
                                if is_top {
                                    rounded_bar_path(cr, bx, seg_y, bar_w, seg_h, radius);
                                } else {
                                    cr.rectangle(bx, seg_y, bar_w, seg_h);
                                }
                                let _ = cr.fill();
                                cur_y = seg_y;
                                remaining = remaining.saturating_sub(*val);
                            }
                        }
                    }
                    if is_hover {
                        cr.set_source_rgba(bright.0, bright.1, bright.2, 0.9);
                        cr.set_line_width(1.2);
                        rounded_bar_path(cr, bx, base_y - total_h, bar_w, total_h, radius);
                        let _ = cr.stroke();
                    }
                }
            }
            ChartMetric::Usd => {
                if d.est_usd_saved > 0.0 {
                    let bh = ((d.est_usd_saved / scale_max) * plot_h).max(2.0);
                    cr.set_source_rgba(green.0, green.1, green.2, if is_hover { 0.98 } else { 0.72 });
                    rounded_bar_path(cr, bx, base_y - bh, bar_w, bh, radius);
                    let _ = cr.fill();
                    if is_hover {
                        cr.set_source_rgba(bright.0, bright.1, bright.2, 0.9);
                        cr.set_line_width(1.2);
                        rounded_bar_path(cr, bx, base_y - bh, bar_w, bh, radius);
                        let _ = cr.stroke();
                    }
                }
            }
            ChartMetric::Queries => {
                let total_q = d.queries + d.errors;
                if total_q > 0 {
                    let total_h = ((total_q as f64 / scale_max) * plot_h).max(2.0);
                    let ok_h = ((d.queries as f64 / scale_max) * plot_h).max(0.0);
                    if d.queries > 0 {
                        cr.set_source_rgba(blue.0, blue.1, blue.2, if is_hover { 1.0 } else { 0.85 });
                        if d.errors == 0 {
                            rounded_bar_path(cr, bx, base_y - ok_h, bar_w, ok_h.max(2.0), radius);
                        } else {
                            cr.rectangle(bx, base_y - ok_h, bar_w, ok_h);
                        }
                        let _ = cr.fill();
                    }
                    if d.errors > 0 {
                        let err_h = (total_h - ok_h).max(2.0);
                        cr.set_source_rgba(red.0, red.1, red.2, if is_hover { 1.0 } else { 0.9 });
                        rounded_bar_path(cr, bx, base_y - ok_h - err_h, bar_w, err_h, radius);
                        let _ = cr.fill();
                    }
                    if is_hover {
                        cr.set_source_rgba(bright.0, bright.1, bright.2, 0.9);
                        cr.set_line_width(1.2);
                        rounded_bar_path(cr, bx, base_y - total_h, bar_w, total_h, radius);
                        let _ = cr.stroke();
                    }
                }
            }
        }
    }

    // Cumulative USD line overlay
    if metric == ChartMetric::Usd && snap.total_est_usd_saved > 0.0 {
        let mut cum = 0.0;
        let cum_max = snap.total_est_usd_saved.max(0.0001) * 1.12;
        cr.set_source_rgba(cyan.0, cyan.1, cyan.2, 0.95);
        cr.set_line_width(2.0);
        cr.set_line_join(gtk4::cairo::LineJoin::Round);
        cr.set_line_cap(gtk4::cairo::LineCap::Round);
        for (i, d) in snap.daily.iter().enumerate() {
            cum += d.est_usd_saved;
            let cx = plot_x + (i as f64 + 0.5) * slot_w;
            let cy = base_y - (cum / cum_max) * plot_h;
            if i == 0 {
                cr.move_to(cx, cy);
            } else {
                cr.line_to(cx, cy);
            }
        }
        let _ = cr.stroke();

        // Subtle cumulative total badge on top-left (clear of the rightmost bar)
        let badge = format!("cum {}", cg_tel::format_usd(snap.total_est_usd_saved));
        cr.set_font_size(9.5);
        if cr.text_extents(&badge).is_ok() {
            cr.set_source_rgba(cyan.0, cyan.1, cyan.2, 0.95);
            cr.move_to(plot_x + 6.0, plot_y + 10.0);
            let _ = cr.show_text(&badge);
        }
    }

    // X-axis date labels (auto-spaced to prevent overlap)
    cr.set_font_size(9.5);
    let max_labels = ((plot_w / 62.0).floor() as usize).clamp(2, 10);
    let step = ((n as f64) / (max_labels as f64)).ceil() as usize;
    let step = step.max(1);
    for i in (0..n).step_by(step) {
        let lbl = cg_tel::format_short_day(&snap.daily[i].day);
        if let Ok(ext) = cr.text_extents(&lbl) {
            let cx = plot_x + (i as f64 + 0.5) * slot_w;
            let lx = (cx - ext.width() * 0.5).clamp(plot_x, plot_x + plot_w - ext.width());
            cr.set_source_rgba(fg.0, fg.1, fg.2, 0.8);
            cr.move_to(lx, base_y + 16.0);
            let _ = cr.show_text(&lbl);
        }
    }
    if n > 1 && (n - 1) % step != 0 {
        let lbl = cg_tel::format_short_day(&snap.daily[n - 1].day);
        if let Ok(ext) = cr.text_extents(&lbl) {
            let lx = plot_x + plot_w - ext.width();
            cr.set_source_rgba(fg.0, fg.1, fg.2, 0.8);
            cr.move_to(lx, base_y + 16.0);
            let _ = cr.show_text(&lbl);
        }
    }
}

fn default_chart_readout(snap: &cg_tel::AnalyticsSnapshot, period: StatsPeriod) -> String {
    if snap.total_queries == 0 {
        return format!("{} · No queries recorded yet", period.label());
    }
    let peak = snap
        .peak_day
        .as_ref()
        .map(|(d, t)| format!(" · Peak {} (~{})", cg_tel::format_short_day(d), cg_tel::format_tokens(*t)))
        .unwrap_or_default();
    format!(
        "{} · ~{} saved · ~{} · {} queries{peak}",
        period.label(),
        cg_tel::format_tokens(snap.total_tokens_saved),
        cg_tel::format_usd(snap.total_est_usd_saved),
        snap.total_queries
    )
}

fn hover_chart_readout(dp: &cg_tel::DailyPoint) -> String {
    let pct = cg_tel::reduction_pct(dp.tokens_saved, dp.avoided_tokens);
    let err_part = if dp.errors > 0 {
        format!(" · {} err", dp.errors)
    } else {
        String::new()
    };
    format!(
        "{} · ~{} saved · ~{} · {} queries{err_part} · {pct}% reduction",
        dp.day,
        cg_tel::format_tokens(dp.tokens_saved),
        cg_tel::format_usd(dp.est_usd_saved),
        dp.queries
    )
}

fn set_active_seg<const N: usize>(btns: &[Button; N], active_idx: usize) {
    for (i, b) in btns.iter().enumerate() {
        if i == active_idx {
            b.add_css_class("cg-seg-active");
        } else {
            b.remove_css_class("cg-seg-active");
        }
    }
}

/// Settings → Code Graph → Statistics Usage sub-view.
pub(in crate::harness_settings) fn build_stats_page(
    _state: &Rc<RefCell<AppState>>,
) -> (Box, Rc<dyn Fn()>) {
    let root = settings_page_root();

    let period_state = Rc::new(Cell::new(StatsPeriod::Days30));
    let metric_state = Rc::new(Cell::new(ChartMetric::Tokens));
    let hovered_idx: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    let snapshot_state = Rc::new(RefCell::new(cg_tel::AnalyticsSnapshot::default()));
    let rebuilding = Rc::new(Cell::new(false));

    // Top control bar: period selector + metric selector + Refresh
    let controls = Box::new(Orientation::Horizontal, 8);
    controls.add_css_class("launcher-actions");

    let period_group = Box::new(Orientation::Horizontal, 2);
    period_group.add_css_class("cg-seg-group");
    let periods = [
        StatsPeriod::Days7,
        StatsPeriod::Days30,
        StatsPeriod::Days90,
        StatsPeriod::All,
    ];
    let period_btns: [Button; 4] = std::array::from_fn(|i| {
        let b = Button::with_label(periods[i].label());
        b.add_css_class("cg-seg-btn");
        b.set_widget_name(&format!("cg-period-{}", periods[i].label()));
        period_group.append(&b);
        b
    });
    set_active_seg(&period_btns, 1);
    controls.append(&period_group);

    let metric_group = Box::new(Orientation::Horizontal, 2);
    metric_group.add_css_class("cg-seg-group");
    let metrics = [ChartMetric::Tokens, ChartMetric::Usd, ChartMetric::Queries];
    let metric_btns: [Button; 3] = std::array::from_fn(|i| {
        let b = Button::with_label(metrics[i].label());
        b.add_css_class("cg-seg-btn");
        b.set_widget_name(&format!("cg-metric-{}", metrics[i].label()));
        metric_group.append(&b);
        b
    });
    set_active_seg(&metric_btns, 0);
    controls.append(&metric_group);

    let spacer = Box::new(Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    controls.append(&spacer);

    let btn_refresh = Button::with_label("Refresh");
    btn_refresh.add_css_class("launcher-btn");
    controls.append(&btn_refresh);
    root.append(&controls);

    // 2x3 KPI strip
    let kpi_row_1 = Box::new(Orientation::Horizontal, 8);
    kpi_row_1.add_css_class("cg-kpi-row");
    kpi_row_1.set_homogeneous(true);
    root.append(&kpi_row_1);

    let kpi_row_2 = Box::new(Orientation::Horizontal, 8);
    kpi_row_2.add_css_class("cg-kpi-row");
    kpi_row_2.set_homogeneous(true);
    root.append(&kpi_row_2);

    // Daily chart section
    let (_, chart_body) = section_card(&root, "", "Daily savings history");
    let chart_frame = Box::new(Orientation::Vertical, 6);
    chart_frame.add_css_class("cg-chart-frame");
    let chart_readout = Label::new(None);
    chart_readout.add_css_class("cg-chart-readout");
    chart_readout.set_xalign(0.0);
    chart_readout.set_ellipsize(pango::EllipsizeMode::End);
    chart_frame.append(&chart_readout);

    let legend_row = Box::new(Orientation::Horizontal, 10);
    legend_row.add_css_class("cg-legend-row");
    chart_frame.append(&legend_row);

    let chart_area = gtk4::DrawingArea::new();
    chart_area.set_content_height(176);
    chart_area.set_hexpand(true);
    chart_area.set_draw_func({
        let snapshot_state = Rc::clone(&snapshot_state);
        let metric_state = Rc::clone(&metric_state);
        let hovered_idx = Rc::clone(&hovered_idx);
        move |_area, cr, w, h| {
            let theme = crate::theme::current_theme();
            let snap = snapshot_state.borrow();
            draw_daily_chart(
                cr,
                f64::from(w),
                f64::from(h),
                &snap,
                metric_state.get(),
                hovered_idx.get(),
                &theme,
            );
        }
    });
    let motion = gtk4::EventControllerMotion::new();
    motion.connect_motion({
        let snapshot_state = Rc::clone(&snapshot_state);
        let hovered_idx = Rc::clone(&hovered_idx);
        let chart_area = chart_area.clone();
        let chart_readout = chart_readout.clone();
        move |_, x, _| {
            let snap = snapshot_state.borrow();
            let idx = bar_index_at(x, f64::from(chart_area.width()), snap.daily.len());
            if idx != hovered_idx.get() {
                hovered_idx.set(idx);
                if let Some(i) = idx {
                    if let Some(dp) = snap.daily.get(i) {
                        chart_readout.set_label(&hover_chart_readout(dp));
                    }
                }
                chart_area.queue_draw();
            }
        }
    });
    motion.connect_leave({
        let snapshot_state = Rc::clone(&snapshot_state);
        let period_state = Rc::clone(&period_state);
        let hovered_idx = Rc::clone(&hovered_idx);
        let chart_area = chart_area.clone();
        let chart_readout = chart_readout.clone();
        move |_| {
            if hovered_idx.get().is_some() {
                hovered_idx.set(None);
                let snap = snapshot_state.borrow();
                chart_readout.set_label(&default_chart_readout(&snap, period_state.get()));
                chart_area.queue_draw();
            }
        }
    });
    chart_area.add_controller(motion);
    chart_frame.append(&chart_area);
    chart_body.append(&chart_frame);

    // Harness breakdown & pricing section
    let (_, harness_body) = section_card(&root, "", "Savings by harness & API pricing");
    harness_body.append(&hint(
        "Estimated API value uses conservative 1-turn input token rates (no prompt-cache discount, no multi-turn compounding). Set $0.00 for local models.",
    ));
    let harness_actions = Box::new(Orientation::Horizontal, 8);
    let btn_reset_rates = Button::with_label("Reset default rates");
    btn_reset_rates.add_css_class("launcher-btn");
    harness_actions.append(&btn_reset_rates);
    harness_body.append(&harness_actions);
    let harness_table_wrap = Box::new(Orientation::Vertical, 0);
    harness_body.append(&harness_table_wrap);

    // Tool breakdown section
    let (_, tool_body) = section_card(&root, "", "By MCP tool");
    let tool_table_wrap = Box::new(Orientation::Vertical, 0);
    tool_body.append(&tool_table_wrap);

    // Projects section
    let (_, proj_body) = section_card(&root, "", "Savings by project");
    let proj_table_wrap = Box::new(Orientation::Vertical, 0);
    proj_body.append(&proj_table_wrap);

    // Sessions section
    let (_, sess_body) = section_card(&root, "", "Harness sessions");
    let sess_table_wrap = Box::new(Orientation::Vertical, 0);
    sess_body.append(&sess_table_wrap);

    let refresh_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let refresh: Rc<dyn Fn()> = Rc::new({
        let period_state = Rc::clone(&period_state);
        let metric_state = Rc::clone(&metric_state);
        let hovered_idx = Rc::clone(&hovered_idx);
        let snapshot_state = Rc::clone(&snapshot_state);
        let rebuilding = Rc::clone(&rebuilding);
        let refresh_slot = Rc::clone(&refresh_slot);
        let kpi_row_1 = kpi_row_1.clone();
        let kpi_row_2 = kpi_row_2.clone();
        let chart_readout = chart_readout.clone();
        let legend_row = legend_row.clone();
        let chart_area = chart_area.clone();
        let btn_reset_rates = btn_reset_rates.clone();
        let harness_table_wrap = harness_table_wrap.clone();
        let tool_table_wrap = tool_table_wrap.clone();
        let proj_table_wrap = proj_table_wrap.clone();
        let sess_table_wrap = sess_table_wrap.clone();
        move || {
            rebuilding.set(true);
            let cfg = cg_settings::load().unwrap_or_default();
            let period = period_state.get();
            let snap = cg_tel::analytics_snapshot(&cfg, period.days());
            let total_pct = cg_tel::reduction_pct(snap.total_tokens_saved, snap.total_avoided_tokens);
            let ratio = cg_tel::compression_ratio(snap.total_avoided_tokens, snap.total_returned_tokens);
            let ctx_win = cg_tel::context_windows_saved(snap.total_tokens_saved);
            let total_calls = snap.total_queries + snap.total_errors;
            let ok_pct = if total_calls == 0 {
                100
            } else {
                (snap.total_queries * 100) / total_calls
            };
            let avg_per_q = if snap.total_queries == 0 {
                0
            } else {
                snap.total_tokens_saved / snap.total_queries
            };
            let delta_sub = match snap.prev_period_tokens_saved {
                Some(prev) if prev > 0 => {
                    let diff = snap.total_tokens_saved as f64 - prev as f64;
                    let pct = (diff / prev as f64) * 100.0;
                    format!("~{}/q · {:+.0}% vs prev", cg_tel::format_tokens(avg_per_q), pct)
                }
                _ => {
                    if snap.total_queries > 0 {
                        format!("~{}/query avg", cg_tel::format_tokens(avg_per_q))
                    } else {
                        "No queries yet".to_string()
                    }
                }
            };

            hovered_idx.set(None);
            *snapshot_state.borrow_mut() = snap.clone();
            chart_readout.set_label(&default_chart_readout(&snap, period));

            // Legend for stacked harness colors
            while let Some(c) = legend_row.first_child() {
                legend_row.remove(&c);
            }
            let theme = crate::theme::current_theme();
            let show_legend = metric_state.get() == ChartMetric::Tokens && !snap.by_harness.is_empty();
            legend_row.set_visible(show_legend);
            if show_legend {
                for (hidx, h) in snap.by_harness.iter().take(6).enumerate() {
                    let item = Box::new(Orientation::Horizontal, 4);
                    let hex = harness_chart_hex(&h.harness, hidx, &theme);
                    let rgb = hex_to_rgb(&hex);
                    let dot = gtk4::DrawingArea::new();
                    dot.set_content_width(8);
                    dot.set_content_height(8);
                    dot.set_valign(Align::Center);
                    dot.set_draw_func(move |_, cr, w, h| {
                        cr.set_source_rgb(rgb.0, rgb.1, rgb.2);
                        cr.arc(f64::from(w) * 0.5, f64::from(h) * 0.5, 4.0, 0.0, std::f64::consts::TAU);
                        let _ = cr.fill();
                    });
                    let hname = crate::tmux::get_agent_config(&h.harness).short_label;
                    let lbl = Label::new(Some(hname));
                    lbl.add_css_class("cg-kpi-sub");
                    item.append(&dot);
                    item.append(&lbl);
                    legend_row.append(&item);
                }
            }
            chart_area.queue_draw();

            // KPI row 1 & 2
            while let Some(c) = kpi_row_1.first_child() {
                kpi_row_1.remove(&c);
            }
            while let Some(c) = kpi_row_2.first_child() {
                kpi_row_2.remove(&c);
            }
            kpi_row_1.append(&kpi_tile(
                "TOKENS SAVED",
                &format!("~{}", cg_tel::format_tokens(snap.total_tokens_saved)),
                Some(&delta_sub),
                true,
            ));
            kpi_row_1.append(&kpi_tile(
                "EST. API VALUE",
                &format!("~{}", cg_tel::format_usd(snap.total_est_usd_saved)),
                Some("Input $/1M · 1-turn floor"),
                true,
            ));
            kpi_row_1.append(&kpi_tile(
                "REDUCTION",
                &format!("{total_pct}%"),
                Some(&if ratio > 0.0 {
                    format!("{ratio:.1}× less context")
                } else {
                    "—".to_string()
                }),
                true,
            ));
            kpi_row_2.append(&kpi_tile(
                "200K WINDOWS SAVED",
                &format!("~{ctx_win:.1}×"),
                Some(&format!(
                    "~{} → ~{}",
                    cg_tel::format_tokens(snap.total_avoided_tokens),
                    cg_tel::format_tokens(snap.total_returned_tokens)
                )),
                false,
            ));
            kpi_row_2.append(&kpi_tile(
                "QUERIES",
                &snap.total_queries.to_string(),
                Some(&format!("{ok_pct}% ok · {} active days", snap.active_days)),
                false,
            ));
            let lat_val = snap
                .avg_latency_ms
                .map(|ms| format!("{ms:.1} ms"))
                .unwrap_or_else(|| "—".to_string());
            kpi_row_2.append(&kpi_tile(
                "AVG LATENCY",
                &lat_val,
                Some("Local SQLite FTS5"),
                false,
            ));

            // Harness pricing & savings table
            btn_reset_rates.set_visible(!cfg.harness_input_cost_per_million.is_empty());
            while let Some(c) = harness_table_wrap.first_child() {
                harness_table_wrap.remove(&c);
            }
            if snap.by_harness.is_empty() {
                harness_table_wrap.append(&hint("No harness queries recorded in this period."));
            } else {
                let table = Box::new(Orientation::Vertical, 0);
                table.add_css_class("cg-table");
                let hdr = Box::new(Orientation::Horizontal, 8);
                hdr.add_css_class("cg-table-header");
                hdr.append(&cell("HARNESS", 0, 0.0, None));
                hdr.append(&cell("QUERIES", 7, 1.0, None));
                hdr.append(&cell("SAVED", 8, 1.0, None));
                hdr.append(&cell("SAVE %", 7, 0.5, None));
                hdr.append(&cell("$/1M IN", 9, 1.0, None));
                hdr.append(&cell("EST. $", 8, 1.0, None));
                table.append(&hdr);

                let light = theme.mode == "light";
                for (idx, h) in snap.by_harness.iter().enumerate() {
                    let row = Box::new(Orientation::Horizontal, 8);
                    row.add_css_class(if idx % 2 == 0 { "cg-table-row" } else { "cg-table-row-alt" });

                    let hbox = Box::new(Orientation::Horizontal, 6);
                    hbox.set_hexpand(true);
                    if let Some(logo) = crate::brand::logo_path(&h.harness, light) {
                        let img = Image::from_file(logo);
                        img.set_pixel_size(16);
                        hbox.append(&img);
                    }
                    let hname = crate::tmux::get_agent_config(&h.harness).name;
                    let hlbl = Label::new(Some(hname));
                    hlbl.add_css_class("launcher-value");
                    hlbl.set_xalign(0.0);
                    hlbl.set_ellipsize(pango::EllipsizeMode::End);
                    hbox.append(&hlbl);
                    row.append(&hbox);

                    row.append(&cell(&h.queries.to_string(), 7, 1.0, Some("cg-mono-cell")));
                    row.append(&cell(
                        &format!("~{}", cg_tel::format_tokens(h.tokens_saved)),
                        8,
                        1.0,
                        Some("cg-saved-val"),
                    ));
                    let pct = cg_tel::reduction_pct(h.tokens_saved, h.avoided_tokens);
                    let pct_pill = Label::new(Some(&format!("{pct}%")));
                    pct_pill.set_width_chars(6);
                    pct_pill.add_css_class("cg-pill");
                    pct_pill.add_css_class(if pct >= 50 { "cg-green" } else { "cg-yellow" });
                    row.append(&pct_pill);

                    let adj = gtk4::Adjustment::new(h.rate_usd_per_1m, 0.0, 100.0, 0.25, 1.0, 0.0);
                    let spin = gtk4::SpinButton::new(Some(&adj), 0.25, 2);
                    spin.add_css_class("cg-rate-spin");
                    spin.set_valign(Align::Center);
                    spin.set_tooltip_text(Some("USD per 1M input tokens (set 0.00 for local models)"));
                    let hkey = h.harness.clone();
                    let rebuilding = Rc::clone(&rebuilding);
                    let refresh_slot = Rc::clone(&refresh_slot);
                    spin.connect_value_changed(move |sp| {
                        if rebuilding.get() {
                            return;
                        }
                        let mut c = cg_settings::load().unwrap_or_default();
                        c.set_harness_input_cost(&hkey, sp.value());
                        let _ = cg_settings::save(&c);
                        let slot = Rc::clone(&refresh_slot);
                        glib::idle_add_local_once(move || {
                            if let Some(rf) = slot.borrow().as_ref() {
                                rf();
                            }
                        });
                    });
                    row.append(&spin);

                    row.append(&cell(
                        &format!("~{}", cg_tel::format_usd(h.est_usd_saved)),
                        8,
                        1.0,
                        Some("cg-saved-val"),
                    ));
                    table.append(&row);
                }
                harness_table_wrap.append(&table);
            }

            // Tool breakdown table
            while let Some(c) = tool_table_wrap.first_child() {
                tool_table_wrap.remove(&c);
            }
            if snap.by_tool.is_empty() {
                tool_table_wrap.append(&hint("No tool calls recorded in this period."));
            } else {
                let table = Box::new(Orientation::Vertical, 0);
                table.add_css_class("cg-table");
                let hdr = Box::new(Orientation::Horizontal, 8);
                hdr.add_css_class("cg-table-header");
                hdr.append(&cell("TOOL", 0, 0.0, None));
                hdr.append(&cell("QUERIES", 7, 1.0, None));
                hdr.append(&cell("AVG SAVED", 9, 1.0, None));
                hdr.append(&cell("TOTAL", 8, 1.0, None));
                hdr.append(&cell("SAVE %", 7, 0.5, None));
                hdr.append(&cell("LATENCY", 8, 1.0, None));
                table.append(&hdr);

                for (idx, t) in snap.by_tool.iter().enumerate() {
                    let row = Box::new(Orientation::Horizontal, 8);
                    row.add_css_class(if idx % 2 == 0 { "cg-table-row" } else { "cg-table-row-alt" });
                    row.append(&cell(&t.tool_name, 0, 0.0, Some("cg-mono-cell")));
                    row.append(&cell(&t.queries.to_string(), 7, 1.0, Some("cg-mono-cell")));
                    let avg = if t.queries == 0 { 0 } else { t.tokens_saved / t.queries };
                    row.append(&cell(&format!("~{}", cg_tel::format_tokens(avg)), 9, 1.0, Some("cg-mono-cell")));
                    row.append(&cell(&format!("~{}", cg_tel::format_tokens(t.tokens_saved)), 8, 1.0, Some("cg-saved-val")));
                    let pct = cg_tel::reduction_pct(t.tokens_saved, t.avoided_tokens);
                    let pct_pill = Label::new(Some(&format!("{pct}%")));
                    pct_pill.set_width_chars(6);
                    pct_pill.add_css_class("cg-pill");
                    pct_pill.add_css_class(if pct >= 50 { "cg-green" } else { "cg-yellow" });
                    row.append(&pct_pill);
                    let lat = t.avg_latency_ms().map(|ms| format!("{ms:.1} ms")).unwrap_or_else(|| "—".to_string());
                    row.append(&cell(&lat, 8, 1.0, Some("launcher-note")));
                    table.append(&row);
                }
                tool_table_wrap.append(&table);
            }

            // Projects table (period-filtered)
            while let Some(c) = proj_table_wrap.first_child() {
                proj_table_wrap.remove(&c);
            }
            if snap.by_project.is_empty() {
                proj_table_wrap.append(&hint("No Code Graph queries recorded in this period."));
            } else {
                let table = Box::new(Orientation::Vertical, 0);
                table.add_css_class("cg-table");

                let hdr = Box::new(Orientation::Horizontal, 8);
                hdr.add_css_class("cg-table-header");
                hdr.append(&cell("PROJECT", 0, 0.0, None));
                hdr.append(&cell("QUERIES", 7, 1.0, None));
                hdr.append(&cell("AVG/Q", 7, 1.0, None));
                hdr.append(&cell("SAVED", 8, 1.0, None));
                hdr.append(&cell("SAVE %", 7, 0.5, None));
                hdr.append(&cell("EST. $", 8, 1.0, None));
                hdr.append(&cell("LAST DAY", 8, 1.0, None));
                table.append(&hdr);

                for (idx, st) in snap.by_project.iter().enumerate() {
                    let row = Box::new(Orientation::Horizontal, 8);
                    row.add_css_class(if idx % 2 == 0 { "cg-table-row" } else { "cg-table-row-alt" });
                    let name = cell(&crate::state::display_dir(&st.project_dir), 0, 0.0, Some("launcher-value"));
                    name.set_tooltip_text(Some(&st.project_dir));
                    row.append(&name);
                    row.append(&cell(&st.queries.to_string(), 7, 1.0, Some("cg-mono-cell")));
                    let pavg = if st.queries == 0 { 0 } else { st.tokens_saved / st.queries };
                    row.append(&cell(&format!("~{}", cg_tel::format_tokens(pavg)), 7, 1.0, Some("cg-mono-cell")));
                    row.append(&cell(&format!("~{}", cg_tel::format_tokens(st.tokens_saved)), 8, 1.0, Some("cg-saved-val")));
                    let pct = cg_tel::reduction_pct(st.tokens_saved, st.avoided_tokens);
                    let pct_pill = Label::new(Some(&format!("{pct}%")));
                    pct_pill.set_width_chars(6);
                    pct_pill.add_css_class("cg-pill");
                    pct_pill.add_css_class(if pct >= 50 { "cg-green" } else { "cg-yellow" });
                    row.append(&pct_pill);
                    row.append(&cell(&format!("~{}", cg_tel::format_usd(st.est_usd_saved)), 8, 1.0, Some("cg-saved-val")));
                    row.append(&cell(&cg_tel::format_short_day(&st.last_day), 8, 1.0, Some("launcher-note")));
                    table.append(&row);
                }

                let foot = Box::new(Orientation::Horizontal, 8);
                foot.add_css_class("cg-table-total");
                foot.append(&cell("TOTAL", 0, 0.0, None));
                foot.append(&cell(&snap.total_queries.to_string(), 7, 1.0, Some("cg-mono-cell")));
                foot.append(&cell(&format!("~{}", cg_tel::format_tokens(avg_per_q)), 7, 1.0, Some("cg-mono-cell")));
                foot.append(&cell(&format!("~{}", cg_tel::format_tokens(snap.total_tokens_saved)), 8, 1.0, Some("cg-saved-val")));
                let tot_pill = Label::new(Some(&format!("{total_pct}%")));
                tot_pill.set_width_chars(6);
                tot_pill.add_css_class("cg-pill");
                tot_pill.add_css_class("cg-green");
                foot.append(&tot_pill);
                foot.append(&cell(&format!("~{}", cg_tel::format_usd(snap.total_est_usd_saved)), 8, 1.0, Some("cg-saved-val")));
                foot.append(&cell(period.label(), 8, 1.0, Some("launcher-note")));
                table.append(&foot);
                proj_table_wrap.append(&table);
            }

            // Sessions table
            while let Some(c) = sess_table_wrap.first_child() {
                sess_table_wrap.remove(&c);
            }
            let sessions = cg_tel::all_sessions();
            if sessions.is_empty() {
                sess_table_wrap.append(&hint("No harness sessions recorded yet."));
            } else {
                let table = Box::new(Orientation::Vertical, 0);
                table.add_css_class("cg-table");

                let hdr = Box::new(Orientation::Horizontal, 8);
                hdr.add_css_class("cg-table-header");
                hdr.append(&cell("HARNESS", 14, 0.0, None));
                hdr.append(&cell("PROJECT", 0, 0.0, None));
                hdr.append(&cell("STATE", 10, 0.5, None));
                hdr.append(&cell("QUERIES", 7, 1.0, None));
                hdr.append(&cell("SAVED", 8, 1.0, None));
                hdr.append(&cell("EST. $", 8, 1.0, None));
                hdr.append(&cell("ACTIVE", 9, 1.0, None));
                table.append(&hdr);

                let light = theme.mode == "light";
                for (idx, s) in sessions.iter().enumerate() {
                    let row = Box::new(Orientation::Horizontal, 8);
                    row.add_css_class(if idx % 2 == 0 { "cg-table-row" } else { "cg-table-row-alt" });

                    let hbox = Box::new(Orientation::Horizontal, 6);
                    hbox.set_size_request(110, -1);
                    if let Some(logo) = crate::brand::logo_path(&s.harness, light) {
                        let img = Image::from_file(logo);
                        img.set_pixel_size(16);
                        hbox.append(&img);
                    }
                    let hname = crate::tmux::get_agent_config(&s.harness).name;
                    let hlbl = Label::new(Some(hname));
                    hlbl.add_css_class("launcher-value");
                    hlbl.set_xalign(0.0);
                    hlbl.set_ellipsize(pango::EllipsizeMode::End);
                    hbox.append(&hlbl);
                    row.append(&hbox);

                    let proj_lbl = cell(&crate::state::display_dir(&s.project_dir), 0, 0.0, Some("launcher-value"));
                    proj_lbl.set_tooltip_text(Some(&s.project_dir));
                    row.append(&proj_lbl);

                    let color = s.color(cfg.enabled);
                    let pill = Label::new(Some(&format!("● {}", color.label())));
                    pill.set_width_chars(9);
                    pill.add_css_class("cg-pill");
                    pill.add_css_class(color.css_class());
                    row.append(&pill);

                    row.append(&cell(&s.queries.to_string(), 7, 1.0, Some("cg-mono-cell")));
                    row.append(&cell(&format!("~{}", cg_tel::format_tokens(s.tokens_saved)), 8, 1.0, Some("cg-saved-val")));
                    let rate = cg_tel::effective_input_cost_per_million(&s.harness, &cfg);
                    let susd = cg_tel::estimate_cost_usd(s.tokens_saved, rate);
                    row.append(&cell(&format!("~{}", cg_tel::format_usd(susd)), 8, 1.0, Some("cg-saved-val")));
                    let ts = if s.last_query_at > 0 { s.last_query_at } else { s.updated_at };
                    row.append(&cell(&cg_tel::format_relative_time(ts), 9, 1.0, Some("launcher-note")));
                    table.append(&row);
                }
                sess_table_wrap.append(&table);
            }
            rebuilding.set(false);
        }
    });
    *refresh_slot.borrow_mut() = Some(Rc::clone(&refresh));

    for (idx, btn) in period_btns.iter().enumerate() {
        let p = periods[idx];
        let period_state = Rc::clone(&period_state);
        let refresh = Rc::clone(&refresh);
        let btns = period_btns.clone();
        btn.connect_clicked(move |_| {
            if period_state.get() != p {
                period_state.set(p);
                set_active_seg(&btns, idx);
                refresh();
            }
        });
    }

    for (idx, btn) in metric_btns.iter().enumerate() {
        let m = metrics[idx];
        let metric_state = Rc::clone(&metric_state);
        let legend_row = legend_row.clone();
        let snapshot_state = Rc::clone(&snapshot_state);
        let chart_area = chart_area.clone();
        let btns = metric_btns.clone();
        btn.connect_clicked(move |_| {
            if metric_state.get() != m {
                metric_state.set(m);
                set_active_seg(&btns, idx);
                legend_row.set_visible(m == ChartMetric::Tokens && !snapshot_state.borrow().by_harness.is_empty());
                chart_area.queue_draw();
            }
        });
    }

    btn_reset_rates.connect_clicked({
        let refresh = Rc::clone(&refresh);
        move |_| {
            let mut c = cg_settings::load().unwrap_or_default();
            c.clear_harness_input_costs();
            let _ = cg_settings::save(&c);
            refresh();
        }
    });

    btn_refresh.connect_clicked({
        let refresh = Rc::clone(&refresh);
        move |_| refresh()
    });

    refresh();
    (root, refresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_snapshot() -> cg_tel::AnalyticsSnapshot {
        let days = cg_tel::day_range_ending("2026-12-27", 14);
        let pattern: &[(u64, u64, u64, u64, u64)] = &[
            (280_000, 140_000, 0, 24, 0),
            (120_000, 0, 80_000, 14, 0),
            (0, 0, 0, 0, 0),
            (460_000, 210_000, 90_000, 41, 1),
            (310_000, 95_000, 0, 22, 0),
            (190_000, 0, 60_000, 18, 0),
            (540_000, 320_000, 140_000, 56, 0),
            (260_000, 180_000, 0, 29, 0),
            (0, 0, 0, 0, 0),
            (610_000, 250_000, 120_000, 62, 0),
            (420_000, 190_000, 40_000, 37, 2),
            (350_000, 0, 90_000, 28, 0),
            (490_000, 280_000, 110_000, 49, 0),
            (720_000, 360_000, 180_000, 78, 0),
        ];
        let mut daily = Vec::new();
        let mut tot_saved = 0u64;
        let mut tot_usd = 0.0f64;
        let mut tot_q = 0u64;
        let mut tot_err = 0u64;
        let mut agy_tot = 0u64;
        let mut claude_tot = 0u64;
        let mut codex_tot = 0u64;
        for (day, &(agy, claude, codex, q, err)) in days.iter().zip(pattern.iter()) {
            let saved = agy + claude + codex;
            let usd = cg_tel::estimate_cost_usd(agy, 1.25)
                + cg_tel::estimate_cost_usd(claude, 3.00)
                + cg_tel::estimate_cost_usd(codex, 2.50);
            let mut by_harness = std::collections::BTreeMap::new();
            if agy > 0 { by_harness.insert("antigravity".to_string(), agy); }
            if claude > 0 { by_harness.insert("claude".to_string(), claude); }
            if codex > 0 { by_harness.insert("codex".to_string(), codex); }
            daily.push(cg_tel::DailyPoint {
                day: day.clone(),
                queries: q,
                errors: err,
                tokens_saved: saved,
                returned_tokens: saved / 5,
                avoided_tokens: saved + saved / 5,
                latency_ms_sum: (q + err) * 6,
                est_usd_saved: usd,
                by_harness,
            });
            tot_saved += saved;
            tot_usd += usd;
            tot_q += q;
            tot_err += err;
            agy_tot += agy;
            claude_tot += claude;
            codex_tot += codex;
        }
        cg_tel::AnalyticsSnapshot {
            days_window: Some(14),
            total_queries: tot_q,
            total_errors: tot_err,
            total_tokens_saved: tot_saved,
            total_returned_tokens: tot_saved / 5,
            total_avoided_tokens: tot_saved + tot_saved / 5,
            total_est_usd_saved: tot_usd,
            avg_latency_ms: Some(6.0),
            prev_period_tokens_saved: Some(4_200_000),
            active_days: 12,
            peak_day: Some(("2026-12-27".to_string(), 1_260_000)),
            daily,
            by_harness: vec![
                cg_tel::HarnessStats {
                    harness: "antigravity".to_string(),
                    tokens_saved: agy_tot,
                    rate_usd_per_1m: 1.25,
                    est_usd_saved: cg_tel::estimate_cost_usd(agy_tot, 1.25),
                    ..Default::default()
                },
                cg_tel::HarnessStats {
                    harness: "claude".to_string(),
                    tokens_saved: claude_tot,
                    rate_usd_per_1m: 3.00,
                    est_usd_saved: cg_tel::estimate_cost_usd(claude_tot, 3.00),
                    ..Default::default()
                },
                cg_tel::HarnessStats {
                    harness: "codex".to_string(),
                    tokens_saved: codex_tot,
                    rate_usd_per_1m: 2.50,
                    est_usd_saved: cg_tel::estimate_cost_usd(codex_tot, 2.50),
                    ..Default::default()
                },
            ],
            by_tool: Vec::new(),
            by_project: Vec::new(),
        }
    }

    #[test]
    fn code_graph_daily_chart_renders_all_metrics_in_cairo() {
        let snap = sample_snapshot();
        let theme = crate::theme::OmarchyTheme::default();
        for metric in [ChartMetric::Tokens, ChartMetric::Usd, ChartMetric::Queries] {
            let mut surface = gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, 760, 200).unwrap();
            {
                let cr = gtk4::cairo::Context::new(&surface).unwrap();
                cr.set_source_rgb(0.08, 0.08, 0.08);
                let _ = cr.paint();
                draw_daily_chart(&cr, 760.0, 200.0, &snap, metric, Some(13), &theme);
            }
            surface.flush();
            let data = surface.data().unwrap();
            assert!(data.iter().any(|&b| b > 30), "chart {:?} rendered blank pixels", metric);
        }
        assert!(bar_index_at(CHART_PAD_LEFT + 5.0, 760.0, 14) == Some(0));
        assert!(bar_index_at(2.0, 760.0, 14).is_none());
    }

    #[test]
    fn code_graph_stats_page_builds_and_toggles_in_broadway() {
        crate::gtk_test::run_in_child_process(
            "harness_settings::code_graph_page::tests::code_graph_stats_page_builds_inner",
        );
    }

    #[test]
    #[ignore = "child process test run through gtk_test::run_in_child_process"]
    fn code_graph_stats_page_builds_inner() {
        gtk4::init().unwrap();
        let state = Rc::new(RefCell::new(AppState::default()));
        let (_root, refresh) = build_stats_page(&state);
        refresh();
    }

    #[test]
    #[ignore = "renders a visual preview PNG for user inspection"]
    fn render_code_graph_stats_preview_png() {
        let out_path = std::env::var_os("SD_PREVIEW_PNG")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("sd-code-graph-stats-preview.png"));
        if let Some(parent) = out_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let snap = sample_snapshot();
        let theme = crate::theme::OmarchyTheme::default();
        let w = 860i32;
        let h = 640i32;
        let mut surface = gtk4::cairo::ImageSurface::create(gtk4::cairo::Format::ARgb32, w, h).unwrap();
        let cr = gtk4::cairo::Context::new(&surface).unwrap();

        let bg = hex_to_rgb(&theme.background);
        let card = hex_to_rgb(&theme.lighter_background);
        let border = hex_to_rgb(&theme.muted);
        let fg = hex_to_rgb(&theme.bright_foreground);
        let muted = hex_to_rgb(&theme.light_foreground);
        let green = hex_to_rgb(&theme.green);
        let orange = hex_to_rgb(&theme.orange);
        let cyan = hex_to_rgb(&theme.cyan);

        cr.set_source_rgb(bg.0, bg.1, bg.2);
        let _ = cr.paint();

        cr.select_font_face("sans-serif", gtk4::cairo::FontSlant::Normal, gtk4::cairo::FontWeight::Bold);
        cr.set_font_size(18.0);
        cr.set_source_rgb(fg.0, fg.1, fg.2);
        cr.move_to(24.0, 34.0);
        let _ = cr.show_text("Code Graph · Statistics Usage (14-day preview)");

        // KPI strip
        let kpis = [
            ("TOKENS SAVED", format!("~{}", cg_tel::format_tokens(snap.total_tokens_saved)), "~16.9k/q · +82% vs prev", green),
            ("EST. API VALUE", format!("~{}", cg_tel::format_usd(snap.total_est_usd_saved)), "Input $/1M · 1-turn floor", green),
            ("REDUCTION", "83%".to_string(), "6.0× less context", green),
            ("200K WINDOWS", format!("~{:.1}×", cg_tel::context_windows_saved(snap.total_tokens_saved)), "Avoided ~9.2M → ~1.5M", fg),
            ("QUERIES", snap.total_queries.to_string(), "99% ok · 12 active days", fg),
            ("AVG LATENCY", "6.0 ms".to_string(), "Local SQLite FTS5", fg),
        ];
        let cw = 260.0;
        let ch = 64.0;
        for (idx, (lbl, val, sub, vc)) in kpis.iter().enumerate() {
            let col = (idx % 3) as f64;
            let row = (idx / 3) as f64;
            let x = 24.0 + col * (cw + 16.0);
            let y = 52.0 + row * (ch + 10.0);
            cr.set_source_rgb(card.0, card.1, card.2);
            cr.rectangle(x, y, cw, ch);
            let _ = cr.fill();
            cr.set_source_rgba(border.0, border.1, border.2, 0.55);
            cr.set_line_width(1.0);
            cr.rectangle(x + 0.5, y + 0.5, cw - 1.0, ch - 1.0);
            let _ = cr.stroke();

            cr.set_font_size(9.5);
            cr.set_source_rgb(muted.0, muted.1, muted.2);
            cr.move_to(x + 12.0, y + 18.0);
            let _ = cr.show_text(lbl);
            cr.set_font_size(19.0);
            cr.set_source_rgb(vc.0, vc.1, vc.2);
            cr.move_to(x + 12.0, y + 40.0);
            let _ = cr.show_text(val);
            cr.set_font_size(9.5);
            cr.set_source_rgb(muted.0, muted.1, muted.2);
            cr.move_to(x + 12.0, y + 55.0);
            let _ = cr.show_text(sub);
        }

        // Panel 1: Stacked Tokens Saved
        let p1y = 204.0;
        cr.set_source_rgb(card.0, card.1, card.2);
        cr.rectangle(24.0, p1y, 812.0, 206.0);
        let _ = cr.fill();
        cr.set_source_rgba(border.0, border.1, border.2, 0.55);
        cr.rectangle(24.5, p1y + 0.5, 811.0, 205.0);
        let _ = cr.stroke();
        cr.set_font_size(11.5);
        cr.set_source_rgb(fg.0, fg.1, fg.2);
        cr.move_to(38.0, p1y + 20.0);
        let _ = cr.show_text("Daily Tokens Saved (stacked by harness)");
        // Legend
        for (lx, col, name) in [(540.0, green, "Antigravity"), (640.0, orange, "Claude"), (720.0, cyan, "Codex")] {
            cr.set_source_rgb(col.0, col.1, col.2);
            cr.rectangle(lx, p1y + 12.0, 10.0, 10.0);
            let _ = cr.fill();
            cr.set_font_size(10.0);
            cr.set_source_rgb(muted.0, muted.1, muted.2);
            cr.move_to(lx + 14.0, p1y + 20.0);
            let _ = cr.show_text(name);
        }
        cr.save().unwrap();
        cr.translate(32.0, p1y + 28.0);
        draw_daily_chart(&cr, 792.0, 170.0, &snap, ChartMetric::Tokens, Some(13), &theme);
        cr.restore().unwrap();

        // Panel 2: Est. USD Saved + cumulative line
        let p2y = 424.0;
        cr.set_source_rgb(card.0, card.1, card.2);
        cr.rectangle(24.0, p2y, 812.0, 198.0);
        let _ = cr.fill();
        cr.set_source_rgba(border.0, border.1, border.2, 0.55);
        cr.rectangle(24.5, p2y + 0.5, 811.0, 197.0);
        let _ = cr.stroke();
        cr.set_font_size(11.5);
        cr.set_source_rgb(fg.0, fg.1, fg.2);
        cr.move_to(38.0, p2y + 20.0);
        let _ = cr.show_text("Estimated API Value Saved ($) · Daily bars + cumulative curve");
        cr.save().unwrap();
        cr.translate(32.0, p2y + 26.0);
        draw_daily_chart(&cr, 792.0, 164.0, &snap, ChartMetric::Usd, Some(13), &theme);
        cr.restore().unwrap();

        drop(cr);
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
        ppm.reserve((w as usize) * (h as usize) * 3);
        for row in 0..(h as usize) {
            for col in 0..(w as usize) {
                let off = row * stride + col * 4;
                // ARgb32 little-endian is B, G, R, A
                ppm.push(data[off + 2]);
                ppm.push(data[off + 1]);
                ppm.push(data[off]);
            }
        }
        let ppm_path = out_path.with_extension("ppm");
        std::fs::write(&ppm_path, &ppm).unwrap();
        let status = std::process::Command::new("magick")
            .args([ppm_path.to_str().unwrap(), out_path.to_str().unwrap()])
            .status();
        if matches!(status, Ok(s) if s.success()) {
            let _ = std::fs::remove_file(&ppm_path);
        }
    }
}
