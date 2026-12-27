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

fn kpi_tile(label_text: &str, value_text: &str, green: bool) -> Box {
    let card = Box::new(Orientation::Vertical, 4);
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

/// Settings → Code Graph → Statistics Usage sub-view.
pub(in crate::harness_settings) fn build_stats_page(
    _state: &Rc<RefCell<AppState>>,
) -> (Box, Rc<dyn Fn()>) {
    let root = settings_page_root();

    let kpi_row = Box::new(Orientation::Horizontal, 8);
    kpi_row.add_css_class("cg-kpi-row");
    kpi_row.set_homogeneous(true);
    root.append(&kpi_row);

    let (_, proj_body) = section_card(&root, "", "Savings by project");
    let proj_actions = Box::new(Orientation::Horizontal, 8);
    proj_actions.add_css_class("launcher-actions");
    let btn_refresh = Button::with_label("Refresh");
    btn_refresh.add_css_class("launcher-btn");
    proj_actions.append(&btn_refresh);
    proj_body.append(&proj_actions);
    let proj_table_wrap = Box::new(Orientation::Vertical, 0);
    proj_body.append(&proj_table_wrap);

    let (_, sess_body) = section_card(&root, "", "Harness sessions");
    let sess_table_wrap = Box::new(Orientation::Vertical, 0);
    sess_body.append(&sess_table_wrap);

    let refresh: Rc<dyn Fn()> = Rc::new({
        let kpi_row = kpi_row.clone();
        let proj_table_wrap = proj_table_wrap.clone();
        let sess_table_wrap = sess_table_wrap.clone();
        move || {
            let cfg = cg_settings::load().unwrap_or_default();
            let pstats = cg_tel::all_project_stats();
            let tot = cg_tel::total_stats();
            let total_pct = cg_tel::reduction_pct(tot.tokens_saved, tot.avoided_tokens);

            // KPI cards
            while let Some(c) = kpi_row.first_child() {
                kpi_row.remove(&c);
            }
            kpi_row.append(&kpi_tile(
                "TOKENS SAVED",
                &format!("~{}", cg_tel::format_tokens(tot.tokens_saved)),
                true,
            ));
            kpi_row.append(&kpi_tile("QUERIES", &tot.queries.to_string(), false));
            kpi_row.append(&kpi_tile("REDUCTION", &format!("{total_pct}%"), true));
            kpi_row.append(&kpi_tile(
                "AVOIDED → RETURNED",
                &format!(
                    "~{} → ~{}",
                    cg_tel::format_tokens(tot.avoided_tokens),
                    cg_tel::format_tokens(tot.returned_tokens)
                ),
                false,
            ));

            // Projects table
            while let Some(c) = proj_table_wrap.first_child() {
                proj_table_wrap.remove(&c);
            }
            let mut rows: Vec<(String, cg_tel::ProjectStats)> = pstats.into_iter().collect();
            rows.sort_by(|a, b| {
                b.1.tokens_saved
                    .cmp(&a.1.tokens_saved)
                    .then_with(|| b.1.queries.cmp(&a.1.queries))
                    .then_with(|| a.0.cmp(&b.0))
            });
            if rows.is_empty() {
                proj_table_wrap.append(&hint("No Code Graph queries recorded yet."));
            } else {
                let table = Box::new(Orientation::Vertical, 0);
                table.add_css_class("cg-table");

                let hdr = Box::new(Orientation::Horizontal, 8);
                hdr.add_css_class("cg-table-header");
                hdr.append(&cell("PROJECT", 0, 0.0, None));
                hdr.append(&cell("QUERIES", 7, 1.0, None));
                hdr.append(&cell("AVOIDED", 8, 1.0, None));
                hdr.append(&cell("RETURNED", 8, 1.0, None));
                hdr.append(&cell("SAVED", 8, 1.0, None));
                hdr.append(&cell("SAVE %", 7, 0.5, None));
                hdr.append(&cell("LAST USED", 9, 1.0, None));
                table.append(&hdr);

                for (idx, (dir, st)) in rows.iter().enumerate() {
                    let row = Box::new(Orientation::Horizontal, 8);
                    row.add_css_class(if idx % 2 == 0 {
                        "cg-table-row"
                    } else {
                        "cg-table-row-alt"
                    });
                    let name = cell(&crate::state::display_dir(dir), 0, 0.0, Some("launcher-value"));
                    name.set_tooltip_text(Some(dir));
                    row.append(&name);
                    row.append(&cell(&st.queries.to_string(), 7, 1.0, Some("cg-mono-cell")));
                    row.append(&cell(
                        &format!("~{}", cg_tel::format_tokens(st.avoided_tokens)),
                        8,
                        1.0,
                        Some("cg-mono-cell"),
                    ));
                    row.append(&cell(
                        &format!("~{}", cg_tel::format_tokens(st.returned_tokens)),
                        8,
                        1.0,
                        Some("cg-mono-cell"),
                    ));
                    row.append(&cell(
                        &format!("~{}", cg_tel::format_tokens(st.tokens_saved)),
                        8,
                        1.0,
                        Some("cg-saved-val"),
                    ));
                    let pct = cg_tel::reduction_pct(st.tokens_saved, st.avoided_tokens);
                    let pct_pill = Label::new(Some(&format!("{pct}%")));
                    pct_pill.set_width_chars(6);
                    pct_pill.add_css_class("cg-pill");
                    pct_pill.add_css_class(if pct >= 50 { "cg-green" } else { "cg-yellow" });
                    row.append(&pct_pill);
                    row.append(&cell(
                        &cg_tel::format_relative_time(st.last_query_at),
                        9,
                        1.0,
                        Some("launcher-note"),
                    ));
                    table.append(&row);
                }

                let foot = Box::new(Orientation::Horizontal, 8);
                foot.add_css_class("cg-table-total");
                foot.append(&cell("TOTAL", 0, 0.0, None));
                foot.append(&cell(&tot.queries.to_string(), 7, 1.0, Some("cg-mono-cell")));
                foot.append(&cell(
                    &format!("~{}", cg_tel::format_tokens(tot.avoided_tokens)),
                    8,
                    1.0,
                    Some("cg-mono-cell"),
                ));
                foot.append(&cell(
                    &format!("~{}", cg_tel::format_tokens(tot.returned_tokens)),
                    8,
                    1.0,
                    Some("cg-mono-cell"),
                ));
                foot.append(&cell(
                    &format!("~{}", cg_tel::format_tokens(tot.tokens_saved)),
                    8,
                    1.0,
                    Some("cg-saved-val"),
                ));
                let tot_pill = Label::new(Some(&format!("{total_pct}%")));
                tot_pill.set_width_chars(6);
                tot_pill.add_css_class("cg-pill");
                tot_pill.add_css_class("cg-green");
                foot.append(&tot_pill);
                foot.append(&cell(
                    &cg_tel::format_relative_time(tot.last_query_at),
                    9,
                    1.0,
                    Some("launcher-note"),
                ));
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
                hdr.append(&cell("ACTIVE", 9, 1.0, None));
                table.append(&hdr);

                let light = crate::theme::current_theme().mode == "light";
                for (idx, s) in sessions.iter().enumerate() {
                    let row = Box::new(Orientation::Horizontal, 8);
                    row.add_css_class(if idx % 2 == 0 {
                        "cg-table-row"
                    } else {
                        "cg-table-row-alt"
                    });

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
                    row.append(&cell(
                        &format!("~{}", cg_tel::format_tokens(s.tokens_saved)),
                        8,
                        1.0,
                        Some("cg-saved-val"),
                    ));
                    let ts = if s.last_query_at > 0 { s.last_query_at } else { s.updated_at };
                    row.append(&cell(
                        &cg_tel::format_relative_time(ts),
                        9,
                        1.0,
                        Some("launcher-note"),
                    ));
                    table.append(&row);
                }
                sess_table_wrap.append(&table);
            }
        }
    });

    btn_refresh.connect_clicked({
        let refresh = Rc::clone(&refresh);
        move |_| refresh()
    });

    refresh();
    (root, refresh)
}
