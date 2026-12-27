//! CLI entry point for `super-desktop code-graph ...`.
use super::mcp;
use super::queries::{query_explore, query_impact, query_slice, query_status, query_trace};
use super::settings;
use super::telemetry;
use super::SUPPORTED_LANGUAGES;
use std::path::PathBuf;

fn flag_value(args: &[String], name: &str) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == name {
            return args.get(i + 1).cloned();
        }
        i += 1;
    }
    None
}

fn positional(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if matches!(
            args[i].as_str(),
            "--workspace" | "--session" | "--budget" | "--depth" | "--limit"
        ) {
            i += 2;
            continue;
        }
        if args[i].starts_with("--") {
            i += 1;
            continue;
        }
        out.push(args[i].clone());
        i += 1;
    }
    out
}

pub fn run(args: &[String]) -> i32 {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    let ws = flag_value(rest, "--workspace").map(PathBuf::from);
    let session = flag_value(rest, "--session");

    match sub {
        "serve" => mcp::serve(session, ws.map(|p| p.to_string_lossy().into_owned())),
        "enable" => {
            let mut s = settings::load().unwrap_or_default();
            s.enabled = true;
            match settings::save(&s) {
                Ok(()) => {
                    println!("Code Graph MCP enabled.");
                    0
                }
                Err(e) => {
                    eprintln!("Failed to save Code Graph settings: {e}");
                    1
                }
            }
        }
        "disable" => {
            let mut s = settings::load().unwrap_or_default();
            s.enabled = false;
            match settings::save(&s) {
                Ok(()) => {
                    println!("Code Graph MCP disabled.");
                    0
                }
                Err(e) => {
                    eprintln!("Failed to save Code Graph settings: {e}");
                    1
                }
            }
        }
        "wire" => {
            let exe = settings::executable();
            println!("Wiring Code Graph MCP -> {} code-graph serve", exe.display());
            let mut ok_all = true;
            for r in settings::wire_harnesses(&exe) {
                println!(
                    "  [{}] {}: {}",
                    if r.ok { "OK" } else { "SKIP" },
                    r.label,
                    r.message
                );
                if !r.ok {
                    ok_all = false;
                }
            }
            if ok_all { 0 } else { 0 }
        }
        "init-project" => {
            let pos = positional(rest);
            let dir = pos
                .first()
                .cloned()
                .or_else(|| ws.map(|p| p.to_string_lossy().into_owned()))
                .or_else(|| std::env::current_dir().ok().map(|p| p.to_string_lossy().into_owned()))
                .unwrap_or_default();
            let updated = settings::ensure_project_instructions(&dir);
            println!(
                "Code Graph instructions {}: {dir}",
                if updated { "updated" } else { "already configured" }
            );
            0
        }
        "stats" => {
            let tot = telemetry::total_stats();
            println!(
                "Code Graph Totals: {} queries, ~{} tokens saved (returned ~{}, avoided ~{})",
                tot.queries,
                telemetry::format_tokens(tot.tokens_saved),
                telemetry::format_tokens(tot.returned_tokens),
                telemetry::format_tokens(tot.avoided_tokens)
            );
            for (proj, st) in telemetry::all_project_stats() {
                println!(
                    "  {proj}: {} queries, ~{} tokens saved",
                    st.queries,
                    telemetry::format_tokens(st.tokens_saved)
                );
            }
            0
        }
        "status" | "graph" => {
            let rebuild = rest.iter().any(|a| a == "--rebuild");
            match query_status(ws.as_deref(), rebuild) {
                Ok(text) => {
                    println!("{text}\nLanguages: {SUPPORTED_LANGUAGES}");
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        "explore" => {
            let pos = positional(rest);
            let q = pos.join(" ");
            let budget = flag_value(rest, "--budget")
                .and_then(|s| s.parse().ok())
                .unwrap_or(160);
            match query_explore(&q, budget, ws.as_deref()) {
                Ok(r) => {
                    println!("{}", r.text);
                    telemetry::record_query(
                        session.as_deref().unwrap_or(""),
                        "cli",
                        &ws.map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_else(|| std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()),
                        r.returned_bytes,
                        r.avoided_bytes,
                        None,
                    );
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        "slice" => {
            let pos = positional(rest);
            match query_slice(&pos, 220, 0, ws.as_deref()) {
                Ok(r) => {
                    println!("{}", r.text);
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        "impact" => {
            let pos = positional(rest);
            let sym = pos.first().map(String::as_str).unwrap_or("");
            let depth = flag_value(rest, "--depth").and_then(|s| s.parse().ok()).unwrap_or(2);
            let limit = flag_value(rest, "--limit").and_then(|s| s.parse().ok()).unwrap_or(25);
            match query_impact(sym, depth, limit, ws.as_deref()) {
                Ok(r) => {
                    println!("{}", r.text);
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        "trace" => {
            let pos = positional(rest);
            let src = pos.first().map(String::as_str).unwrap_or("");
            let dst = pos.get(1).map(String::as_str).unwrap_or("");
            match query_trace(src, dst, 5, ws.as_deref()) {
                Ok(r) => {
                    println!("{}", r.text);
                    0
                }
                Err(e) => {
                    eprintln!("{e}");
                    1
                }
            }
        }
        _ => {
            eprintln!(
                "Usage: super-desktop code-graph <serve|enable|disable|wire|status|stats|explore|slice|impact|trace>"
            );
            2
        }
    }
}
