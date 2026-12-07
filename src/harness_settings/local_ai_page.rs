use super::*;

pub(in crate::harness_settings) fn home_status_summary() -> String {
    let (enabled, _, _) = crate::local_ai::current_config();
    if !enabled {
        return "Off".to_string();
    }
    let snap = crate::local_ai::current_snapshot();
    if let Some(first) = snap.servers.first() {
        if snap.servers.len() > 1 {
            format!("{} :{} +{}", first.kind.short_label(), first.port, snap.servers.len() - 1)
        } else {
            format!("{} :{}", first.kind.short_label(), first.port)
        }
    } else {
        "Idle".to_string()
    }
}

/// Settings → Local AI: toggle the toolbar monitor, auto-hide, and custom endpoints.
pub(in crate::harness_settings) fn build(
    state: &Rc<RefCell<AppState>>,
) -> (Box, Rc<dyn Fn()>) {
    let root = settings_page_root();

    // Section 1: Toolbar widget toggles
    let (_, body) = section_card(&root, "", "Toolbar monitor");
    body.append(&hint(
        "Automatically detects local AI servers — Strata, llama.cpp, Ollama, vLLM, SGLang, and LM Studio — and displays live VRAM usage, token speed, total tokens, and a sparkline graph in the top bar.",
    ));

    let row_vis = Box::new(Orientation::Horizontal, 12);
    let lbl_vis = Label::new(Some("Show Local AI monitor in the top bar"));
    lbl_vis.set_hexpand(true);
    lbl_vis.set_xalign(0.0);
    lbl_vis.set_wrap(true);
    let sw_vis = gtk4::Switch::new();
    sw_vis.add_css_class("local-ai-widget-toggle");
    sw_vis.set_valign(Align::Center);
    sw_vis.set_active(!state.borrow().local_ai_widget_hidden);
    row_vis.append(&lbl_vis);
    row_vis.append(&sw_vis);
    body.append(&row_vis);

    let row_auto = Box::new(Orientation::Horizontal, 12);
    let lbl_auto = Label::new(Some("Auto-hide when no local AI server is running"));
    lbl_auto.set_hexpand(true);
    lbl_auto.set_xalign(0.0);
    lbl_auto.set_wrap(true);
    let sw_auto = gtk4::Switch::new();
    sw_auto.add_css_class("local-ai-auto-hide-toggle");
    sw_auto.set_valign(Align::Center);
    sw_auto.set_active(state.borrow().local_ai_auto_hide);
    row_auto.append(&lbl_auto);
    row_auto.append(&sw_auto);
    body.append(&row_auto);

    body.append(&hint(
        "When auto-hide is off, the widget stays in the toolbar with live GPU VRAM telemetry even when no inference server is running.",
    ));

    let apply_state_to_monitor = {
        let state = Rc::clone(state);
        Rc::new(move || {
            let st = state.borrow().clone();
            crate::state::save_state_async(st.clone());
            crate::local_ai::apply_config(
                !st.local_ai_widget_hidden,
                st.local_ai_auto_hide,
                st.local_ai_endpoints,
            );
        })
    };

    sw_vis.connect_active_notify({
        let state = Rc::clone(state);
        let apply = Rc::clone(&apply_state_to_monitor);
        move |sw| {
            state.borrow_mut().local_ai_widget_hidden = !sw.is_active();
            apply();
        }
    });

    sw_auto.connect_active_notify({
        let state = Rc::clone(state);
        let apply = Rc::clone(&apply_state_to_monitor);
        move |sw| {
            state.borrow_mut().local_ai_auto_hide = sw.is_active();
            apply();
        }
    });

    // Section 2: Detected servers
    let (_, det_body) = section_card(&root, "", "Detected servers");
    let detected_list = Box::new(Orientation::Vertical, 6);
    det_body.append(&detected_list);

    let det_actions = Box::new(Orientation::Horizontal, 8);
    det_actions.add_css_class("launcher-actions");
    let btn_rescan = Button::with_label("Rescan now");
    btn_rescan.add_css_class("launcher-btn");
    btn_rescan.connect_clicked(|_| {
        crate::local_ai::widget::request_poll(true);
    });
    det_actions.append(&btn_rescan);
    det_body.append(&det_actions);

    det_body.append(&hint(
        "Auto-discovered endpoints: Strata runtime ready files (~/.local/state/strata/runtime), :8080 (Strata / llama.cpp), :11434 (Ollama), :8000 (vLLM), :1234 (LM Studio), :30000 (SGLang), :8081.",
    ));

    // Section 3: Custom endpoints
    let (_, ep_body) = section_card(&root, "", "Custom endpoints");
    ep_body.append(&hint(
        "Add extra local or LAN inference URLs (e.g. http://127.0.0.1:9000) to probe alongside auto-discovery.",
    ));

    let ep_list = Box::new(Orientation::Vertical, 6);
    ep_body.append(&ep_list);

    let add_row = Box::new(Orientation::Horizontal, 8);
    let entry = gtk4::Entry::new();
    entry.add_css_class("local-ai-endpoint-entry");
    entry.set_placeholder_text(Some("http://127.0.0.1:8080"));
    entry.set_hexpand(true);
    let btn_add = Button::with_label("Add");
    btn_add.add_css_class("launcher-btn");
    btn_add.add_css_class("launcher-btn-primary");
    add_row.append(&entry);
    add_row.append(&btn_add);
    ep_body.append(&add_row);

    let ep_error = Label::new(None);
    ep_error.add_css_class("launcher-note-error");
    ep_error.set_xalign(0.0);
    ep_error.set_wrap(true);
    ep_error.set_visible(false);
    ep_body.append(&ep_error);

    let repaint_endpoints_slot: super::RefreshSlot = Rc::new(RefCell::new(None));
    let repaint_endpoints: Rc<dyn Fn()> = {
        let state = Rc::clone(state);
        let ep_list = ep_list.clone();
        let apply = Rc::clone(&apply_state_to_monitor);
        let slot = Rc::clone(&repaint_endpoints_slot);
        Rc::new(move || {
            while let Some(c) = ep_list.first_child() {
                ep_list.remove(&c);
            }
            let eps = state.borrow().local_ai_endpoints.clone();
            if eps.is_empty() {
                ep_list.append(&hint("No custom endpoints added."));
                return;
            }
            for url in eps {
                let row = Box::new(Orientation::Horizontal, 8);
                let lbl = Label::new(Some(&url));
                lbl.add_css_class("launcher-value");
                lbl.set_hexpand(true);
                lbl.set_xalign(0.0);
                lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                let btn_rm = Button::with_label("Remove");
                btn_rm.add_css_class("launcher-btn");
                let state = Rc::clone(&state);
                let apply = Rc::clone(&apply);
                let slot = Rc::clone(&slot);
                let target = url.clone();
                btn_rm.connect_clicked(move |_| {
                    state
                        .borrow_mut()
                        .local_ai_endpoints
                        .retain(|item| item != &target);
                    apply();
                    if let Some(cb) = slot.borrow().as_ref() {
                        cb();
                    }
                });
                row.append(&lbl);
                row.append(&btn_rm);
                ep_list.append(&row);
            }
        })
    };
    *repaint_endpoints_slot.borrow_mut() = Some(Rc::clone(&repaint_endpoints));
    repaint_endpoints();

    let add_endpoint: Rc<dyn Fn()> = {
        let state = Rc::clone(state);
        let entry = entry.clone();
        let ep_error = ep_error.clone();
        let apply = Rc::clone(&apply_state_to_monitor);
        let repaint = Rc::clone(&repaint_endpoints);
        Rc::new(move || {
            let raw = entry.text().to_string();
            let Some(url) = crate::local_ai::normalize_endpoint_url(&raw) else {
                ep_error.set_text("Enter a valid http:// or https:// URL (e.g. http://127.0.0.1:8080).");
                ep_error.set_visible(true);
                return;
            };
            {
                let mut st = state.borrow_mut();
                if st.local_ai_endpoints.contains(&url) {
                    ep_error.set_text("That endpoint is already in the list.");
                    ep_error.set_visible(true);
                    return;
                }
                if st.local_ai_endpoints.len() >= 16 {
                    ep_error.set_text("At most 16 custom endpoints can be configured.");
                    ep_error.set_visible(true);
                    return;
                }
                st.local_ai_endpoints.push(url);
            }
            ep_error.set_visible(false);
            entry.set_text("");
            apply();
            repaint();
        })
    };

    btn_add.connect_clicked({
        let add_endpoint = Rc::clone(&add_endpoint);
        move |_| add_endpoint()
    });
    entry.connect_activate({
        let add_endpoint = Rc::clone(&add_endpoint);
        move |_| add_endpoint()
    });

    let paint_detected: Rc<dyn Fn()> = {
        let detected_list = detected_list.clone();
        Rc::new(move || {
            while let Some(c) = detected_list.first_child() {
                detected_list.remove(&c);
            }
            let snap = crate::local_ai::current_snapshot();
            if snap.servers.is_empty() {
                detected_list.append(&hint("No running local AI servers detected right now."));
                return;
            }
            for s in &snap.servers {
                let row = Box::new(Orientation::Horizontal, 8);
                let title = Label::new(Some(&format!(
                    "{} {} · {}",
                    s.kind.icon(),
                    s.kind.label(),
                    s.base_url
                )));
                title.add_css_class("launcher-key");
                title.set_xalign(0.0);
                title.set_hexpand(true);
                title.set_ellipsize(gtk4::pango::EllipsizeMode::End);

                let status_str = match s.model.as_deref() {
                    Some(m) => format!("{} · {}", s.state.label(), m),
                    None => s.state.label().to_string(),
                };
                let status = Label::new(Some(&status_str));
                status.add_css_class("launcher-value");
                status.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                status.set_max_width_chars(30);
                row.append(&title);
                row.append(&status);
                detected_list.append(&row);
            }
        })
    };

    let refresh: Rc<dyn Fn()> = {
        let state = Rc::clone(state);
        let sw_vis = sw_vis.clone();
        let sw_auto = sw_auto.clone();
        let repaint_ep = Rc::clone(&repaint_endpoints);
        let paint_det = Rc::clone(&paint_detected);
        Rc::new(move || {
            let st = state.borrow();
            if sw_vis.is_active() != !st.local_ai_widget_hidden {
                sw_vis.set_active(!st.local_ai_widget_hidden);
            }
            if sw_auto.is_active() != st.local_ai_auto_hide {
                sw_auto.set_active(st.local_ai_auto_hide);
            }
            drop(st);
            repaint_ep();
            paint_det();
        })
    };

    crate::launcher_settings::tick_while_mapped(
        &[detected_list.upcast()],
        Duration::from_secs(2),
        {
            let paint_det = Rc::clone(&paint_detected);
            move || paint_det()
        },
    );

    (root, refresh)
}
