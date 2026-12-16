//! Typed local settings changes; no arbitrary state-file writes.
use super::*;
use crate::control::{Command, PreferencesEdit as Edit, PreferencesQuery as Query, Reply, Request};
use serde_json::{json, Value};

fn settings(state: &AppState, launchers: Option<Vec<String>>, toolbar: Option<Vec<String>>) -> Value {
    json!([
        {"key":"launcherOrder","value":state.launcher_order,"effective":launchers,"default":[],"type":"id-list","writable":true,"restartRequired":false},
        {"key":"toolbarItemOrder","value":state.toolbar_item_order,"effective":toolbar,"default":[],"type":"id-list","writable":true,"restartRequired":false},
        {"key":"editorButtonVisible","value":!state.editor_button_hidden,"default":true,"type":"boolean","writable":true,"restartRequired":false},
        {"key":"localAiWidgetVisible","value":!state.local_ai_widget_hidden,"default":true,"type":"boolean","writable":true,"restartRequired":false},
        {"key":"localAiAutoHide","value":state.local_ai_auto_hide,"default":true,"type":"boolean","writable":true,"restartRequired":false},
        {"key":"localAiEndpoints","value":state.local_ai_endpoints,"default":[],"type":"string-list","writable":true,"restartRequired":false},
        {"key":"toolbarSize","value":state.top_bar_size,"default":"large","type":"enum","choices":["small","medium","large"],"writable":true,"restartRequired":false},
        {"key":"toolbarPosition","value":state.toolbar_edge,"default":ToolbarEdge::default(),"type":"enum","choices":ToolbarEdge::ALL,"writable":true,"restartRequired":false},
        {"key":"terminalFontFamily","value":state.terminal_font.font_family,"effective":crate::terminal_font::effective_family(&crate::theme::current_theme()),"default":Value::Null,"type":"string-or-null","writable":true,"restartRequired":false},
        {"key":"terminalFallbackFontFamily","value":state.terminal_font.fallback_font_family,"default":Value::Null,"type":"string-or-null","writable":true,"restartRequired":false},
        {"key":"terminalFontSize","value":state.terminal_font.font_size,"default":10.0,"minimum":6.0,"maximum":32.0,"type":"number","writable":true,"restartRequired":false},
        {"key":"terminalExpandedFontSize","value":state.terminal_font.expanded_font_size,"default":Value::Null,"minimum":6.0,"maximum":32.0,"type":"number-or-null","writable":true,"restartRequired":false},
        {"key":"terminalFontWeight","value":state.terminal_font.font_weight,"default":"regular","type":"enum","choices":["regular","medium","semibold","bold"],"writable":true,"restartRequired":false},
        {"key":"terminalFontWeightVariation","value":state.terminal_font.weight_variation,"default":Value::Null,"minimum":300,"maximum":700,"type":"integer-or-null","writable":true,"restartRequired":false},
        {"key":"terminalHintStyle","value":state.terminal_font.hint_style,"default":"slight","type":"enum","choices":["slight","medium","full","none","system"],"writable":true,"restartRequired":false},
        {"key":"terminalAntialias","value":state.terminal_font.antialias,"default":"gray","type":"enum","choices":["gray","subpixel-rgb","subpixel-bgr","subpixel-vrgb","subpixel-vbgr","system"],"writable":true,"restartRequired":false},
        {"key":"terminalContrast","value":state.terminal_font.contrast,"default":"crisp","type":"enum","choices":["crisp","soft-oled","low-glare-warm"],"writable":true,"restartRequired":false},
        {"key":"terminalCursorShape","value":state.terminal_font.cursor_shape,"default":"block","type":"enum","choices":["block","ibeam","underline"],"writable":true,"restartRequired":false},
        {"key":"terminalCursorBlink","value":state.terminal_font.cursor_blink,"default":"system","type":"enum","choices":["system","off","on"],"writable":true,"restartRequired":false},
        {"key":"terminalPaddingPx","value":state.terminal_font.padding_px,"default":2,"minimum":0,"maximum":24,"type":"integer","writable":true,"restartRequired":false},
        {"key":"terminalHintMetrics","value":state.terminal_font.hint_metrics,"default":true,"type":"boolean","writable":true,"restartRequired":false},
        {"key":"terminalCellHeightScale","value":state.terminal_font.cell_height_scale,"default":1.0,"minimum":1.0,"maximum":1.5,"type":"number","writable":true,"restartRequired":false},
        {"key":"terminalCellWidthScale","value":state.terminal_font.cell_width_scale,"default":1.0,"minimum":0.85,"maximum":1.3,"type":"number","writable":true,"restartRequired":false},
        {"key":"terminalShaping","value":state.terminal_font.enable_shaping,"default":true,"type":"boolean","writable":true,"restartRequired":false},
        {"key":"terminalBoldIsBright","value":state.terminal_font.bold_is_bright,"default":false,"type":"boolean","writable":true,"restartRequired":false},
        {"key":"terminalFontPerMonitor","value":state.terminal_font_per_monitor,"default":false,"type":"boolean","writable":true,"restartRequired":false},
        {"key":"sleepLockOnAc","value":state.sleep_lock_on_ac,"default":false,"type":"boolean","writable":cfg!(target_os="linux"),"restartRequired":false},
        {"key":"bootAutostart","value":state.boot_autostart,"default":false,"type":"boolean","writable":cfg!(target_os="linux"),"restartRequired":false},
        {"key":"workspaceDefault","value":state.workspace_dir,"effective":crate::state::effective_workspace_dir(state),"default":Value::Null,"type":"absolute-directory-or-null","writable":true,"restartRequired":false},
        {"key":"settingsPanelPosition","value":state.settings_panel_pos,"default":Value::Null,"type":"integer-pair-or-null","writable":true,"restartRequired":false},
        {"key":"settingsPanelSize","value":state.settings_panel_size,"default":Value::Null,"type":"integer-pair-or-null","minimum":[660,620],"maximum":[8192,8192],"writable":true,"restartRequired":false},
        {"key":"toggleShortcut","value":state.toggle_shortcut,"type":"shortcut","writable":false,"editEntry":"settings shortcut preview/apply"},
        {"key":"visibleHarnesses","value":state.visible_harnesses,"default":Value::Null,"type":"harness-ids-or-null","writable":false,"editEntry":"harness visibility set/reset"}
    ])
}

impl SuperDesktopWindow {
    pub fn cli_shortcut(&self,model:&crate::workspace_model::LocalWorkspace,request:&Request,commit:bool)->Reply {
        let fail=|code,message|Reply::failure(&request.request_id,code,message);
        let Command::Shortcut {combo,preview,expect_epoch,expect_revision}=&request.command else{return fail("invalid_request","Expected shortcut operation.");};
        let combo=match crate::control_shortcut::canonical(combo){Ok(c)=>c,Err((c,m))=>return fail(c,m)};
        let snapshot=match self.desktop_snapshot(model){Ok(s)=>s,Err(_)=>return fail("unavailable","Local workspace unavailable.")};
        let state=self.cli_live_state();let revision=crate::control_workspace::revision(&state,&snapshot);
        if preview.is_some(){
            if expect_epoch.as_ref()!=Some(&snapshot.epoch)||expect_revision.as_ref()!=Some(&revision){return fail("conflict","Settings changed; preview the shortcut again.");}
            if self.overlay_panels.iter().any(|p|p.is_visible()){return fail("conflict","Close Settings before applying a CLI shortcut.");}
        }else if commit{return fail("invalid_request","Apply requires a preview.");}
        if commit {
            persist(&self.state, |s| s.toggle_shortcut = Some(combo.clone()));
        }
        Reply::success(&request.request_id,json!({"epoch":snapshot.epoch,"revision":revision,"current":state.toggle_shortcut,"combo":combo,"stateSaved":commit}))
    }

    pub(super) fn cli_preferences(
        &self,
        model: &crate::workspace_model::LocalWorkspace,
        request: &Request,
    ) -> Option<Reply> {
        if !matches!(
            request.command,
            Command::Preferences { .. } | Command::PreferencesEdit { .. }
        ) {
            return None;
        }
        Some(self.cli_preferences_inner(model, request))
    }

    fn cli_preferences_inner(
        &self,
        model: &crate::workspace_model::LocalWorkspace,
        request: &Request,
    ) -> Reply {
        let fail = |code, message| Reply::failure(&request.request_id, code, message);
        let snapshot = match self.desktop_snapshot(model) {
            Ok(s) => s,
            Err(_) => return fail("unavailable", "Local workspace unavailable."),
        };
        let state = self.cli_live_state();
        let envelope = |state: &AppState| json!({"epoch":snapshot.epoch,"revision":crate::control_workspace::revision(state,&snapshot),"revisionScope":"workspace"});
        if let Command::Preferences { query } = &request.command {
            let mut data = envelope(&state);
            match query {
                Query::Settings { key } => {
                    let launchers = self.cli_harness_bar.borrow().as_ref().map(|bar| bar.order());
                    let toolbar = crate::plugin_ui::slots::get().map(|slots| slots.toolbar_item_keys());
                    let all = settings(&state, launchers, toolbar);
                    if let Some(key) = key {
                        let Some(setting) =
                            all.as_array().unwrap().iter().find(|s| s["key"] == *key)
                        else {
                            return fail("not_found", "Unknown setting key.");
                        };
                        data["setting"] = setting.clone();
                    } else {
                        data["settings"] = all;
                    }
                }
                Query::HarnessArgs { id } => {
                    if !crate::tmux::HARNESS_KEYS.contains(&id.as_str()) {
                        return fail(
                            "not_found",
                            "Use a built-in harness ID; custom launchers have their own arguments.",
                        );
                    }
                    data["id"] = json!(id);
                    data["arguments"] = json!(state
                        .harness_args
                        .get(id)
                        .cloned()
                        .unwrap_or_else(|| crate::launch_args::builtin(id)));
                    data["configured"] = json!(state.harness_args.contains_key(id));
                }
                Query::Custom { id } => {
                    let Some(h) = state.custom_harnesses.iter().find(|h| h.id == *id) else {
                        return fail("not_found", "Unknown custom harness ID.");
                    };
                    data["launcher"] = json!(h);
                }
                Query::Theme => {
                    let t = crate::theme::current_theme();
                    data["theme"] = json!({"name":t.name,"mode":t.mode,"foreground":t.foreground,"background":t.background,"accent":t.accent});
                }
                Query::Usage => data["providers"] = json!(crate::usage::launcher_usage()),
            }
            return Reply::success(&request.request_id, data);
        }
        if let Err(reply) =
            crate::control_workspace::check(request, &state, &snapshot, &snapshot.epoch)
        {
            return reply;
        }
        if self.overlay_panels.iter().any(|p| p.is_visible()) {
            return fail(
                "conflict",
                "Close Settings before changing its values through the CLI.",
            );
        }
        let Command::PreferencesEdit { edit, .. } = &request.command else {
            unreachable!()
        };
        let mut next = state.clone();
        let mut result = json!({});
        let mut refresh_harnesses = false;
        match edit {
            Edit::Setting { key, value } => {
                let null = Value::Null;
                let v = value.as_ref().unwrap_or(&null);
                match key.as_str() {
                    "launcherOrder" | "toolbarItemOrder" => {
                        let order: Vec<String> = if v.is_null() {Vec::new()} else {
                            match serde_json::from_value(v.clone()) {
                                Ok(order) => order, Err(_) => return fail("invalid_arguments","Use an array of item keys."),
                            }
                        };
                        let mut seen = std::collections::BTreeSet::new();
                        if order.len() > 256 || order.iter().any(|k| k.is_empty() || k.len()>256 || k.chars().any(char::is_control) || !seen.insert(k)) {
                            return fail("invalid_arguments","Use at most 256 distinct nonempty item keys.");
                        }
                        if key == "launcherOrder" { next.launcher_order = order; } else { next.toolbar_item_order = order; }
                    }
                    "editorButtonVisible" => {
                        next.editor_button_hidden = match v {
                            Value::Null => false,
                            Value::Bool(shown) => !shown,
                            _ => return fail("invalid_arguments","editorButtonVisible requires a boolean."),
                        };
                    }
                    "localAiWidgetVisible" => {
                        next.local_ai_widget_hidden = match v {
                            Value::Null => false,
                            Value::Bool(shown) => !shown,
                            _ => return fail("invalid_arguments","localAiWidgetVisible requires a boolean."),
                        };
                    }
                    "localAiAutoHide" => {
                        next.local_ai_auto_hide = match v {
                            Value::Null => true,
                            Value::Bool(auto_hide) => *auto_hide,
                            _ => return fail("invalid_arguments","localAiAutoHide requires a boolean."),
                        };
                    }
                    "localAiEndpoints" => {
                        let raw: Vec<String> = if v.is_null() {
                            Vec::new()
                        } else {
                            match serde_json::from_value(v.clone()) {
                                Ok(list) => list,
                                Err(_) => return fail("invalid_arguments", "localAiEndpoints requires an array of http(s) URLs."),
                            }
                        };
                        let mut cleaned = Vec::new();
                        let mut seen = std::collections::BTreeSet::new();
                        for item in raw {
                            let Some(url) = crate::local_ai::normalize_endpoint_url(&item) else {
                                return fail("invalid_arguments", "Each endpoint must be a valid http:// or https:// URL without control characters (max 256 bytes).");
                            };
                            if seen.insert(url.clone()) {
                                cleaned.push(url);
                            }
                        }
                        if cleaned.len() > 16 {
                            return fail("invalid_arguments", "At most 16 custom local AI endpoints can be configured.");
                        }
                        next.local_ai_endpoints = cleaned;
                    }
                    "toolbarSize" => {
                        next.top_bar_size = if v.is_null() {
                            TopBarSize::Large
                        } else {
                            match serde_json::from_value(v.clone()) {
                                Ok(v) => v,
                                Err(_) => {
                                    return fail(
                                        "invalid_arguments",
                                        "toolbarSize is small, medium or large.",
                                    )
                                }
                            }
                        };
                    }
                    "toolbarPosition" => {
                        next.toolbar_edge = if v.is_null() {
                            ToolbarEdge::default()
                        } else {
                            match serde_json::from_value(v.clone()) {
                                Ok(edge) => edge,
                                Err(_) => return fail("invalid_arguments", "toolbarPosition is top, bottom, left or right."),
                            }
                        };
                    }
                    "terminalFontFamily" => {
                        next.terminal_font.font_family = if v.is_null() {
                            None
                        } else {
                            let Some(raw) = v.as_str() else {
                                return fail("invalid_arguments", "terminalFontFamily requires a font family string or null.");
                            };
                            let Some(clean) = crate::theme::sanitize_font_family(raw) else {
                                return fail("invalid_arguments", "terminalFontFamily must be 1..96 safe characters (letters, digits, spaces, - _ .).");
                            };
                            Some(clean)
                        };
                    }
                    "terminalFallbackFontFamily" => {
                        next.terminal_font.fallback_font_family = if v.is_null() {
                            None
                        } else {
                            let Some(raw) = v.as_str() else {
                                return fail("invalid_arguments", "terminalFallbackFontFamily requires a font family string or null.");
                            };
                            let Some(clean) = crate::theme::sanitize_font_family(raw) else {
                                return fail("invalid_arguments", "terminalFallbackFontFamily must be 1..96 safe characters (letters, digits, spaces, - _ .).");
                            };
                            Some(clean)
                        };
                    }
                    "terminalFontSize" => {
                        next.terminal_font.font_size = if v.is_null() {
                            crate::terminal_font::DEFAULT_FONT_SIZE
                        } else {
                            let Some(size) = v.as_f64().filter(|s| s.is_finite() && (6.0..=32.0).contains(s)) else {
                                return fail("invalid_arguments", "terminalFontSize must be a number in 6.0..=32.0.");
                            };
                            (size * 10.0).round() / 10.0
                        };
                    }
                    "terminalExpandedFontSize" => {
                        next.terminal_font.expanded_font_size = if v.is_null() {
                            None
                        } else {
                            let Some(size) = v.as_f64().filter(|s| s.is_finite() && (6.0..=32.0).contains(s)) else {
                                return fail("invalid_arguments", "terminalExpandedFontSize must be null or a number in 6.0..=32.0.");
                            };
                            Some((size * 10.0).round() / 10.0)
                        };
                    }
                    "terminalFontWeight" => {
                        next.terminal_font.font_weight = if v.is_null() {
                            crate::state::TerminalFontWeight::Regular
                        } else {
                            match serde_json::from_value(v.clone()) {
                                Ok(weight) => weight,
                                Err(_) => return fail("invalid_arguments", "terminalFontWeight is regular, medium, semibold or bold."),
                            }
                        };
                    }
                    "terminalFontWeightVariation" => {
                        next.terminal_font.weight_variation = if v.is_null() {
                            None
                        } else {
                            let Some(wght) = v.as_u64().filter(|w| (300..=700).contains(w)) else {
                                return fail("invalid_arguments", "terminalFontWeightVariation must be null or an integer in 300..=700.");
                            };
                            Some(wght as u16)
                        };
                    }
                    "terminalHintStyle" => {
                        next.terminal_font.hint_style = if v.is_null() {
                            crate::state::TerminalHintStyle::Slight
                        } else {
                            match serde_json::from_value(v.clone()) {
                                Ok(hint) => hint,
                                Err(_) => return fail("invalid_arguments", "terminalHintStyle is slight, medium, full, none or system."),
                            }
                        };
                    }
                    "terminalAntialias" => {
                        next.terminal_font.antialias = if v.is_null() {
                            crate::state::TerminalAntialias::Gray
                        } else {
                            match serde_json::from_value(v.clone()) {
                                Ok(aa) => aa,
                                Err(_) => return fail("invalid_arguments", "terminalAntialias is gray, subpixel-rgb, subpixel-bgr, subpixel-vrgb, subpixel-vbgr or system."),
                            }
                        };
                    }
                    "terminalContrast" => {
                        next.terminal_font.contrast = if v.is_null() {
                            crate::state::TerminalContrast::Crisp
                        } else {
                            match serde_json::from_value(v.clone()) {
                                Ok(contrast) => contrast,
                                Err(_) => return fail("invalid_arguments", "terminalContrast is crisp, soft-oled or low-glare-warm."),
                            }
                        };
                    }
                    "terminalCursorShape" => {
                        next.terminal_font.cursor_shape = if v.is_null() {
                            crate::state::TerminalCursorShape::Block
                        } else {
                            match serde_json::from_value(v.clone()) {
                                Ok(shape) => shape,
                                Err(_) => return fail("invalid_arguments", "terminalCursorShape is block, ibeam or underline."),
                            }
                        };
                    }
                    "terminalCursorBlink" => {
                        next.terminal_font.cursor_blink = if v.is_null() {
                            crate::state::TerminalCursorBlink::System
                        } else {
                            match serde_json::from_value(v.clone()) {
                                Ok(blink) => blink,
                                Err(_) => return fail("invalid_arguments", "terminalCursorBlink is system, off or on."),
                            }
                        };
                    }
                    "terminalPaddingPx" => {
                        next.terminal_font.padding_px = if v.is_null() {
                            crate::terminal_font::DEFAULT_PADDING_PX
                        } else {
                            let Some(px) = v.as_u64().filter(|p| *p <= 24) else {
                                return fail("invalid_arguments", "terminalPaddingPx must be an integer in 0..=24.");
                            };
                            px as u8
                        };
                    }
                    "terminalFontPerMonitor" => {
                        next.terminal_font_per_monitor = match v {
                            Value::Null => false,
                            Value::Bool(enabled) => *enabled,
                            _ => return fail("invalid_arguments", "terminalFontPerMonitor requires a boolean."),
                        };
                    }
                    "terminalHintMetrics" => {
                        next.terminal_font.hint_metrics = match v {
                            Value::Null => true,
                            Value::Bool(enabled) => *enabled,
                            _ => return fail("invalid_arguments", "terminalHintMetrics requires a boolean."),
                        };
                    }
                    "terminalCellHeightScale" => {
                        next.terminal_font.cell_height_scale = if v.is_null() {
                            1.0
                        } else {
                            let Some(scale) = v.as_f64().filter(|s| s.is_finite() && (1.0..=1.5).contains(s)) else {
                                return fail("invalid_arguments", "terminalCellHeightScale must be a number in 1.0..=1.5.");
                            };
                            (scale * 100.0).round() / 100.0
                        };
                    }
                    "terminalCellWidthScale" => {
                        next.terminal_font.cell_width_scale = if v.is_null() {
                            1.0
                        } else {
                            let Some(scale) = v.as_f64().filter(|s| s.is_finite() && (0.85..=1.3).contains(s)) else {
                                return fail("invalid_arguments", "terminalCellWidthScale must be a number in 0.85..=1.3.");
                            };
                            (scale * 100.0).round() / 100.0
                        };
                    }
                    "terminalShaping" => {
                        next.terminal_font.enable_shaping = match v {
                            Value::Null => true,
                            Value::Bool(enabled) => *enabled,
                            _ => return fail("invalid_arguments", "terminalShaping requires a boolean."),
                        };
                    }
                    "terminalBoldIsBright" => {
                        next.terminal_font.bold_is_bright = match v {
                            Value::Null => false,
                            Value::Bool(enabled) => *enabled,
                            _ => return fail("invalid_arguments", "terminalBoldIsBright requires a boolean."),
                        };
                    }
                    "sleepLockOnAc" => {
                        if !cfg!(target_os = "linux") {
                            return fail(
                                "unsupported_platform",
                                "Stay-awake is unsupported on this platform.",
                            );
                        }
                        next.sleep_lock_on_ac = if v.is_null() {
                            false
                        } else {
                            match v.as_bool() {
                                Some(v) => v,
                                None => {
                                    return fail(
                                        "invalid_arguments",
                                        "sleepLockOnAc requires a JSON boolean.",
                                    )
                                }
                            }
                        };
                    }
                    "bootAutostart" => {
                        if !cfg!(target_os = "linux") {
                            return fail(
                                "unsupported_platform",
                                "System launch is unsupported on this platform.",
                            );
                        }
                        next.boot_autostart = if v.is_null() {
                            false
                        } else {
                            match v.as_bool() {
                                Some(v) => v,
                                None => {
                                    return fail(
                                        "invalid_arguments",
                                        "bootAutostart requires a JSON boolean.",
                                    )
                                }
                            }
                        };
                    }
                    "workspaceDefault" => {
                        next.workspace_dir = if v.is_null() {
                            None
                        } else {
                            let Some(path) = v.as_str().filter(|p| {
                                p.len() <= 4096
                                    && std::path::Path::new(p).is_absolute()
                                    && !p.chars().any(char::is_control)
                            }) else {
                                return fail(
                                    "invalid_arguments",
                                    "workspaceDefault requires an absolute directory or null.",
                                );
                            };
                            match crate::state::clean_dir(path) {
                                Some(v) => Some(v),
                                None => return fail("invalid_arguments", "Folder does not exist."),
                            }
                        };
                    }
                    "settingsPanelPosition" | "settingsPanelSize" => {
                        let pair =
                            if v.is_null() {
                                None
                            } else {
                                match serde_json::from_value::<(i32, i32)>(v.clone()) {
                                    Ok(pair) => Some(pair),
                                    Err(_) => return fail(
                                        "invalid_arguments",
                                        "Use a JSON integer pair [x,y] or [width,height], or null.",
                                    ),
                                }
                            };
                        if key == "settingsPanelSize" {
                            if pair.is_some_and(|(w, h)| {
                                !(660..=8192).contains(&w) || !(620..=8192).contains(&h)
                            }) {
                                return fail(
                                    "invalid_arguments",
                                    "Panel size must be 660..8192 by 620..8192 logical pixels.",
                                );
                            }
                            next.settings_panel_size = pair;
                        } else {
                            if pair.is_some_and(|(x, y)| {
                                x.abs_diff(0) > 32768 || y.abs_diff(0) > 32768
                            }) {
                                return fail(
                                    "invalid_arguments",
                                    "Panel position must be within -32768..32768.",
                                );
                            }
                            next.settings_panel_pos = pair;
                        }
                    }
                    _ => {
                        return fail(
                            "invalid_arguments",
                            "Setting is unknown or read-only; see settings list.",
                        )
                    }
                }
                result["key"] = json!(key);
            }
            Edit::HarnessArgs { id, arguments } => {
                if !crate::tmux::HARNESS_KEYS.contains(&id.as_str()) {
                    return fail("not_found", "Unknown built-in harness ID.");
                }
                if let Some(arguments) = arguments {
                    if crate::launch_args::validate(arguments).is_err() {
                        return fail(
                            "invalid_arguments",
                            "Use at most 32 arguments, each at most 1024 bytes without controls.",
                        );
                    }
                    crate::launch_args::store(&mut next.harness_args, id, arguments.clone());
                } else {
                    next.harness_args.remove(id);
                }
                result["id"] = json!(id);
                result["argumentsRedacted"] = json!(true);
                refresh_harnesses = true;
            }
            Edit::CustomPut { launcher, create } => {
                let custom: crate::custom_harness::CustomHarness =
                    serde_json::from_value(json!(launcher)).unwrap();
                if custom.validate().is_err() {
                    return fail("invalid_arguments","Invalid custom launcher: use custom-ID, name up to 48 characters, supported icon, absolute executable and bounded arguments.");
                }
                let matches = next
                    .custom_harnesses
                    .iter()
                    .filter(|h| h.id == custom.id)
                    .count();
                if (*create && matches != 0) || (!create && matches != 1) {
                    return fail("conflict","Custom launcher already exists for add, or is missing/ambiguous for update.");
                }
                if *create && next.custom_harnesses.len() >= 64 {
                    return fail(
                        "limit_exceeded",
                        "At most 64 custom launchers can be configured through the CLI.",
                    );
                }
                result["id"] = json!(custom.id);
                next.custom_harnesses.retain(|h| h.id != custom.id);
                next.custom_harnesses.push(custom);
                refresh_harnesses = true;
            }
            Edit::CustomRemove { id } => {
                if !next.custom_harnesses.iter().any(|h| h.id == *id) {
                    return fail("not_found", "Unknown custom launcher ID.");
                }
                next.custom_harnesses.retain(|h| h.id != *id);
                if let Some(keys) = &mut next.visible_harnesses {
                    keys.retain(|k| k != id);
                }
                result["id"] = json!(id);
                refresh_harnesses = true;
            }
            Edit::Visibility { keys } => {
                if let Some(keys) = keys {
                    let mut seen = std::collections::HashSet::new();
                    if keys.len() > 128
                        || keys.iter().any(|k| {
                            !seen.insert(k)
                                || (!crate::tmux::HARNESS_KEYS.contains(&k.as_str())
                                    && !next.custom_harnesses.iter().any(|h| h.id == *k))
                        })
                    {
                        return fail(
                            "invalid_arguments",
                            "Use unique known harness IDs, at most 128.",
                        );
                    }
                }
                next.visible_harnesses = keys.clone();
                refresh_harnesses = true;
            }
            Edit::Rescan => refresh_harnesses = true,
            Edit::ThemeReload => {}
        }
        // Do not persist another note's still-debouncing editor text as an
        // incidental settings change; only typed setting fields differ here.
        next.notes = self.state.borrow().notes.clone();
        *self.state.borrow_mut() = next.clone();
        crate::launch_args::install(&next.harness_args);
        if let Edit::Setting { key, .. } = edit {
            match key.as_str() {
                "toolbarSize" => {
                    paint_top_bar_size(&self.hud, next.top_bar_size);
                    self.machine_view.paint_top_bar_size(next.top_bar_size);
                    crate::plugin_ui::slots::place_toolbar(next.toolbar_edge, top_bar_height(next.top_bar_size));
                }
                "toolbarPosition" => self.apply_toolbar_position(),
                "terminalFontFamily"
                | "terminalFallbackFontFamily"
                | "terminalFontSize"
                | "terminalExpandedFontSize"
                | "terminalFontWeight"
                | "terminalFontWeightVariation"
                | "terminalHintStyle"
                | "terminalAntialias"
                | "terminalContrast"
                | "terminalCursorShape"
                | "terminalCursorBlink"
                | "terminalPaddingPx"
                | "terminalHintMetrics"
                | "terminalCellHeightScale"
                | "terminalCellWidthScale"
                | "terminalShaping"
                | "terminalBoldIsBright"
                | "terminalFontPerMonitor" => {
                    self.record_monitor_terminal_font(&next.terminal_font);
                    self.apply_terminal_font();
                }
                "launcherOrder" => {
                    if let Some(bar) = self.cli_harness_bar.borrow().as_ref() { bar.set_order(&next.launcher_order); }
                }
                "toolbarItemOrder" => {
                    if let Some(slots) = crate::plugin_ui::slots::get() { slots.apply_toolbar_order(next.toolbar_item_order.clone()); }
                }
                "editorButtonVisible" => crate::editor::set_button_shown(!next.editor_button_hidden),
                "localAiWidgetVisible" | "localAiAutoHide" | "localAiEndpoints" => {
                    crate::local_ai::apply_config(
                        !next.local_ai_widget_hidden,
                        next.local_ai_auto_hide,
                        next.local_ai_endpoints.clone(),
                    );
                }
                "sleepLockOnAc" => crate::sleep_lock::set_enabled(next.sleep_lock_on_ac),
                "bootAutostart" => crate::boot_autostart::apply(next.boot_autostart),
                "workspaceDefault" => {
                    let directory = crate::state::effective_workspace_dir(&next);
                    self.ws_bar.show_folder(&directory);
                }
                "settingsPanelPosition" | "settingsPanelSize" => {
                    if let Some(panel) = self.settings_layout.borrow().as_ref() {
                        panel.apply_preference(
                            next.settings_panel_pos,
                            next.settings_panel_size
                                .unwrap_or(crate::harness_settings::SETTINGS_PANEL_DEFAULT_SIZE),
                        );
                    }
                }
                _ => {}
            }
        }
        if refresh_harnesses {
            let detected = crate::tmux::detect_harnesses();
            if let Some(bar) = self.cli_harness_bar.borrow().as_ref() {
                bar.apply(&crate::harness_bar::HarnessState {
                    keys: crate::harness_settings::visible_keys(&next, &detected),
                    custom: next.custom_harnesses.iter().map(Into::into).collect(),
                    ready: true,
                });
            }
        }
        if matches!(edit, Edit::ThemeReload) {
            self.reload_theme();
        } else {
            (self.settings_refresh)();
        }
        crate::state::save_state_async(self.state.borrow().clone());
        let after = match self.desktop_snapshot(model) {
            Ok(v) => v,
            Err(_) => return Reply::unknown(&request.request_id),
        };
        Reply::success(
            &request.request_id,
            json!({"epoch":after.epoch,"revision":crate::control_workspace::revision(&self.cli_live_state(),&after),"revisionScope":"workspace","outcome":"applied","result":result,"runningSessionsChanged":false}),
        )
    }
}
