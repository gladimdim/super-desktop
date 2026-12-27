//! FTS5-backed explore, slice, impact, trace, and status queries with token-savings estimates.
use super::db::{open_db, sync_if_needed};
use super::workspaces::resolve_workspace;
use rusqlite::{params, Connection};
use serde::Serialize;
use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct QueryResult {
    pub text: String,
    pub returned_bytes: usize,
    pub avoided_bytes: usize,
}

impl QueryResult {
    fn from_text(text: String, avoided_bytes: usize) -> Self {
        let safe = super::redact::redact_tokens(&text);
        let returned_bytes = safe.len();
        Self {
            text: safe,
            returned_bytes,
            avoided_bytes: avoided_bytes.max(returned_bytes),
        }
    }
}

struct SymRow {
    file_path: String,
    repo: String,
    rel_path: String,
    qual_name: String,
    kind: String,
    start_line: usize,
    end_line: usize,
}

fn read_lines(path: &str) -> (Vec<String>, usize) {
    match super::redact::read_source_bounded(Path::new(path), 2 * 1024 * 1024) {
        Ok(content) => {
            let bytes = content.len();
            let safe = super::redact::redact_tokens(&content);
            (safe.lines().map(String::from).collect(), bytes)
        }
        Err(_) => (Vec::new(), 0),
    }
}

fn format_slice(
    conn: &Connection,
    row: &SymRow,
    context_lines: usize,
    max_lines: usize,
) -> (String, usize, usize) {
    let (lines, full_bytes) = read_lines(&row.file_path);
    if lines.is_empty() {
        return (
            format!("=== [{}] {} (unreadable) ===", row.repo, row.rel_path),
            1,
            full_bytes,
        );
    }
    let s = row.start_line.saturating_sub(context_lines).max(1);
    let e = (row.end_line + context_lines).min(lines.len());
    let span = e.saturating_sub(s) + 1;
    let mut out = vec![format!(
        "=== [{}] {}:L{}-L{} ({}L) · {} [{}] ===",
        row.repo, row.rel_path, s, e, span, row.qual_name, row.kind
    )];
    if span > max_lines {
        out.push(format!(
            "(truncated: {span}L > max_lines={max_lines}; slice a specific symbol below)"
        ));
        if let Ok(mut stmt) = conn.prepare(
            "SELECT name, kind, start_line, end_line, signature FROM symbols
             WHERE file_path = ?1 ORDER BY start_line LIMIT 40",
        ) {
            if let Ok(rows) = stmt.query_map(params![row.file_path], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            }) {
                for ch in rows.flatten() {
                    let sig: String = ch.4.chars().take(80).collect();
                    out.push(format!("  L{:4}-L{:<4} [{}] {}  {}", ch.2, ch.3, ch.1, ch.0, sig));
                }
            }
        }
        let n = out.len();
        return (out.join("\n"), n, full_bytes);
    }
    for ln in s..=e {
        out.push(format!("{ln:4} | {}", lines[ln - 1]));
    }
    if let Ok(mut stmt) = conn.prepare(
        "SELECT DISTINCT target_name, target_member FROM edges
         WHERE caller_file = ?1 AND caller_symbol = ?2 LIMIT 8",
    ) {
        if let Ok(rows) = stmt.query_map(params![row.file_path, row.qual_name], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) {
            let refs: Vec<String> = rows
                .flatten()
                .map(|(t, m)| if m.is_empty() { t } else { format!("{t}.{m}") })
                .collect();
            if !refs.is_empty() {
                out.push(format!("  -> refs: {}", refs.join(", ")));
            }
        }
    }
    let n = out.len();
    (out.join("\n"), n, full_bytes)
}

fn sanitize_fts_terms(query: &str) -> Vec<String> {
    let stop = [
        "the", "and", "for", "how", "does", "work", "what", "where", "when", "with", "from",
        "into", "this", "that", "about", "find", "show", "code", "file",
    ];
    query
        .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '/')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() >= 2 && !stop.contains(&s.as_str()))
        .take(8)
        .collect()
}

pub fn query_explore(
    query: &str,
    budget_lines: usize,
    workspace: Option<&Path>,
) -> Result<QueryResult, String> {
    let ws = resolve_workspace(workspace);
    let mut conn = open_db(&ws.db_path).map_err(|e| e.to_string())?;
    let _ = sync_if_needed(&mut conn, &ws, false).map_err(|e| e.to_string())?;

    let terms = sanitize_fts_terms(query);
    let mut scored: Vec<(i32, SymRow)> = Vec::new();
    let mut seen_keys = HashSet::new();

    // 1. Fast FTS5 match first
    if !terms.is_empty() {
        let fts_q = terms
            .iter()
            .filter(|t| !t.contains('/'))
            .map(|t| format!("\"{t}\"*"))
            .collect::<Vec<_>>()
            .join(" OR ");
        if !fts_q.is_empty() {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT s.file_path, s.repo, s.rel_path, s.qual_name, s.kind, s.start_line, s.end_line,
                        bm25(symbols_fts, 4.0, 3.0, 2.0, 1.0) AS score
                 FROM symbols_fts
                 JOIN symbols s ON s.id = symbols_fts.rowid
                 WHERE symbols_fts MATCH ?1
                 ORDER BY score
                 LIMIT 60",
            ) {
                if let Ok(rows) = stmt.query_map(params![fts_q], |r| {
                    Ok((
                        r.get::<_, f64>(7)?,
                        SymRow {
                            file_path: r.get(0)?,
                            repo: r.get(1)?,
                            rel_path: r.get(2)?,
                            qual_name: r.get(3)?,
                            kind: r.get(4)?,
                            start_line: r.get::<_, i64>(5)?.max(1) as usize,
                            end_line: r.get::<_, i64>(6)?.max(1) as usize,
                        },
                    ))
                }) {
                    for (rank_idx, item) in rows.flatten().enumerate() {
                        let key = (item.1.file_path.clone(), item.1.start_line);
                        if seen_keys.insert(key) {
                            scored.push((100 - rank_idx as i32, item.1));
                        }
                    }
                }
            }
        }
    }

    // 2. Fallback / route edge lookup if query contains `/api/v`
    if query.contains("/api/v") {
        let like = format!("%{}%", query.trim());
        if let Ok(mut stmt) = conn.prepare(
            "SELECT DISTINCT f.path, f.repo, f.rel_path, e.caller_symbol, e.kind, e.caller_line
             FROM edges e JOIN files f ON f.path = e.caller_file
             WHERE e.target_name LIKE ?1 LIMIT 20",
        ) {
            if let Ok(rows) = stmt.query_map(params![like], |r| {
                let ln = r.get::<_, i64>(5)?.max(1) as usize;
                Ok(SymRow {
                    file_path: r.get(0)?,
                    repo: r.get(1)?,
                    rel_path: r.get(2)?,
                    qual_name: r.get(3)?,
                    kind: r.get(4)?,
                    start_line: ln.saturating_sub(3).max(1),
                    end_line: ln + 12,
                })
            }) {
                for row in rows.flatten() {
                    let key = (row.file_path.clone(), row.start_line);
                    if seen_keys.insert(key) {
                        scored.push((120, row));
                    }
                }
            }
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0));
    let mut parts = vec![format!(
        "Explore '{}' in '{}' ({}, budget={}L):",
        query, ws.name, ws.profile, budget_lines
    )];
    let mut used = 1usize;
    let mut avoided_bytes = 0usize;
    let mut seen_files = HashSet::new();

    for (_, row) in scored.into_iter().take(20) {
        if used >= budget_lines {
            break;
        }
        let max_here = (budget_lines.saturating_sub(used)).clamp(14, 65);
        let (block, lines_n, full_bytes) = format_slice(&conn, &row, 0, max_here);
        if seen_files.insert(row.file_path.clone()) {
            avoided_bytes += full_bytes;
        }
        parts.push(block);
        used += lines_n + 1;
    }

    if parts.len() == 1 {
        parts.push("No matching symbols found.".into());
    }
    Ok(QueryResult::from_text(parts.join("\n\n"), avoided_bytes))
}

pub fn query_slice(
    targets: &[String],
    max_lines: usize,
    context_lines: usize,
    workspace: Option<&Path>,
) -> Result<QueryResult, String> {
    let ws = resolve_workspace(workspace);
    let mut conn = open_db(&ws.db_path).map_err(|e| e.to_string())?;
    let _ = sync_if_needed(&mut conn, &ws, false).map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    let mut avoided_bytes = 0usize;
    let mut seen_files = HashSet::new();

    for target in targets {
        let t = target.trim();
        // file:L1-L2 range syntax
        if let Some((file_part, range_part)) = t.split_once(':') {
            if let Some((s_str, e_str)) = range_part.trim_start_matches('L').split_once('-') {
                if let (Ok(s), Ok(e)) = (
                    s_str.parse::<usize>(),
                    e_str.trim_start_matches('L').parse::<usize>(),
                ) {
                    let like = format!("%{}", file_part.trim());
                    let file_row: Option<(String, String, String)> = conn
                        .query_row(
                            "SELECT path, repo, rel_path FROM files WHERE rel_path = ?1 OR rel_path LIKE ?2 LIMIT 1",
                            params![file_part.trim(), like],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                        )
                        .ok();
                    if let Some((fp, repo, rel)) = file_row {
                        let row = SymRow {
                            file_path: fp.clone(),
                            repo,
                            rel_path: rel,
                            qual_name: format!("range:L{s}-L{e}"),
                            kind: "range".into(),
                            start_line: s.max(1),
                            end_line: e.max(s),
                        };
                        let (block, _, full) = format_slice(&conn, &row, context_lines, max_lines);
                        if seen_files.insert(fp) {
                            avoided_bytes += full;
                        }
                        out.push(block);
                        continue;
                    }
                }
            }
        }

        let norm_like = format!("%{}%", t.replace("::", "."));
        let mut found = false;
        if let Ok(mut stmt) = conn.prepare(
            "SELECT file_path, repo, rel_path, qual_name, kind, start_line, end_line
             FROM symbols
             WHERE qual_name = ?1 OR name = ?1 OR qual_name LIKE ?2 OR rel_path LIKE ?2
             ORDER BY CASE WHEN qual_name = ?1 THEN 0 WHEN name = ?1 THEN 1 ELSE 2 END
             LIMIT 4",
        ) {
            if let Ok(rows) = stmt.query_map(params![t, norm_like], |r| {
                Ok(SymRow {
                    file_path: r.get(0)?,
                    repo: r.get(1)?,
                    rel_path: r.get(2)?,
                    qual_name: r.get(3)?,
                    kind: r.get(4)?,
                    start_line: r.get::<_, i64>(5)?.max(1) as usize,
                    end_line: r.get::<_, i64>(6)?.max(1) as usize,
                })
            }) {
                for row in rows.flatten() {
                    found = true;
                    let fp = row.file_path.clone();
                    let (block, _, full) = format_slice(&conn, &row, context_lines, max_lines);
                    if seen_files.insert(fp) {
                        avoided_bytes += full;
                    }
                    out.push(block);
                }
            }
        }
        if !found {
            out.push(format!("=== Slice '{t}': not found ==="));
        }
    }

    Ok(QueryResult::from_text(out.join("\n\n"), avoided_bytes))
}

pub fn query_impact(
    symbol: &str,
    depth: usize,
    limit: usize,
    workspace: Option<&Path>,
) -> Result<QueryResult, String> {
    let ws = resolve_workspace(workspace);
    let mut conn = open_db(&ws.db_path).map_err(|e| e.to_string())?;
    let _ = sync_if_needed(&mut conn, &ws, false).map_err(|e| e.to_string())?;

    let max_depth = depth.clamp(1, 4);
    let mut lines = vec![format!(
        "Impact for '{}' in '{}' ({}, depth={}):",
        symbol, ws.name, ws.profile, max_depth
    )];
    let mut visited = HashSet::new();
    let mut frontier = vec![symbol.trim().to_string()];
    let mut avoided_bytes = 0usize;
    let mut seen_files = HashSet::new();

    for hop in 1..=max_depth {
        let mut next = Vec::new();
        let mut hop_hits = Vec::new();
        for cur in &frontier {
            let short = cur.rsplit(&['.', '/', ':'][..]).next().unwrap_or(cur);
            let like = format!("%{cur}%");
            if let Ok(mut stmt) = conn.prepare(
                "SELECT DISTINCT f.path, f.repo, f.rel_path, e.caller_symbol, e.caller_line, e.kind, e.target_name
                 FROM edges e
                 JOIN files f ON f.path = e.caller_file
                 LEFT JOIN guids g ON g.guid = e.target_name
                 WHERE e.target_name = ?1 OR e.target_member = ?2 OR e.target_name LIKE ?3 OR g.rel_path LIKE ?3
                 LIMIT ?4",
            ) {
                if let Ok(rows) = stmt.query_map(params![cur, short, like, limit as i64], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                }) {
                    for (fp, repo, rel, csym, ln, kind) in rows.flatten() {
                        if seen_files.insert(fp.clone()) {
                            if let Ok(m) = fs::metadata(&fp) {
                                avoided_bytes += m.len() as usize;
                            }
                        }
                        if visited.insert(rel.clone()) {
                            next.push(rel.clone());
                            hop_hits.push(format!("  [{repo}] {rel}:L{ln}  {csym} ({kind})"));
                        }
                    }
                }
            }
        }
        if hop_hits.is_empty() {
            break;
        }
        lines.push(format!("=== Hop {hop} ({}) ===", hop_hits.len()));
        lines.extend(hop_hits.into_iter().take(limit));
        frontier = next;
    }

    if lines.len() == 1 {
        lines.push("No direct callers or consumers found.".into());
    }
    Ok(QueryResult::from_text(lines.join("\n"), avoided_bytes))
}

pub fn query_trace(
    source: &str,
    target: &str,
    max_hops: usize,
    workspace: Option<&Path>,
) -> Result<QueryResult, String> {
    let ws = resolve_workspace(workspace);
    let mut conn = open_db(&ws.db_path).map_err(|e| e.to_string())?;
    let _ = sync_if_needed(&mut conn, &ws, false).map_err(|e| e.to_string())?;

    let mut q = VecDeque::new();
    let mut visited = HashSet::new();
    q.push_back(vec![source.trim().to_string()]);
    visited.insert(source.trim().to_ascii_lowercase());
    let target_lc = target.trim().to_ascii_lowercase();

    while let Some(path) = q.pop_front() {
        if path.len() > max_hops.clamp(1, 6) {
            continue;
        }
        let last = path.last().unwrap();
        let like = format!("%{last}%");
        let mut nexts = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT DISTINCT e.target_name FROM edges e
             JOIN files f ON f.path = e.caller_file
             WHERE f.rel_path LIKE ?1 OR e.caller_symbol LIKE ?1
             LIMIT 30",
        ) {
            if let Ok(rows) = stmt.query_map(params![like], |r| r.get::<_, String>(0)) {
                nexts.extend(rows.flatten());
            }
        }
        for n in nexts {
            let mut next_path = path.clone();
            next_path.push(n.clone());
            if n.to_ascii_lowercase().contains(&target_lc) {
                return Ok(QueryResult::from_text(
                    format!("Trace ({} hops): {}", next_path.len() - 1, next_path.join(" -> ")),
                    4096,
                ));
            }
            if visited.insert(n.to_ascii_lowercase()) {
                q.push_back(next_path);
            }
        }
    }

    Ok(QueryResult::from_text(
        format!("No trace found from '{source}' to '{target}' within {max_hops} hops."),
        2048,
    ))
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusSync {
    pub scanned: usize,
    pub added: usize,
    pub updated: usize,
    pub deleted: usize,
    pub rebuilt: bool,
    pub ms: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusTotals {
    pub files: i64,
    pub symbols: i64,
    pub edges: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusRepo {
    pub repo: String,
    pub files: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusData {
    pub workspace: String,
    pub profile: String,
    pub git_root: String,
    pub db_path: String,
    pub db_bytes: u64,
    pub sync: StatusSync,
    pub totals: StatusTotals,
    pub repos: Vec<StatusRepo>,
}

pub fn query_status_data(
    workspace: Option<&Path>,
    force_rebuild: bool,
) -> Result<StatusData, String> {
    let ws = resolve_workspace(workspace);
    let mut conn = open_db(&ws.db_path).map_err(|e| e.to_string())?;
    let sync = sync_if_needed(&mut conn, &ws, force_rebuild).map_err(|e| e.to_string())?;
    let n_files: i64 = conn
        .query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))
        .unwrap_or(0);
    let n_syms: i64 = conn
        .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))
        .unwrap_or(0);
    let n_edges: i64 = conn
        .query_row("SELECT COUNT(*) FROM edges", [], |r| r.get(0))
        .unwrap_or(0);
    let db_bytes = fs::metadata(&ws.db_path).map(|m| m.len()).unwrap_or(0);
    let mut repos = Vec::new();
    if let Ok(mut stmt) =
        conn.prepare("SELECT repo, COUNT(*) FROM files GROUP BY repo ORDER BY repo")
    {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok(StatusRepo {
                repo: r.get(0)?,
                files: r.get(1)?,
            })
        }) {
            repos.extend(rows.flatten());
        }
    }
    Ok(StatusData {
        workspace: ws.name,
        profile: ws.profile.to_string(),
        git_root: ws.git_root.to_string_lossy().into_owned(),
        db_path: ws.db_path.to_string_lossy().into_owned(),
        db_bytes,
        sync: StatusSync {
            scanned: sync.scanned,
            added: sync.added,
            updated: sync.updated,
            deleted: sync.deleted,
            rebuilt: sync.rebuilt,
            ms: sync.ms,
        },
        totals: StatusTotals {
            files: n_files,
            symbols: n_syms,
            edges: n_edges,
        },
        repos,
    })
}

pub fn query_status(workspace: Option<&Path>, force_rebuild: bool) -> Result<String, String> {
    let data = query_status_data(workspace, force_rebuild)?;
    let db_kb = data.db_bytes as f64 / 1024.0;
    let mut out = vec![
        format!("Workspace: {} (profile={})", data.workspace, data.profile),
        format!("DB: {} ({db_kb:.1} KB)", data.db_path),
        format!(
            "Sync: scanned={} added={} updated={} deleted={} rebuilt={} in {:.2} ms",
            data.sync.scanned,
            data.sync.added,
            data.sync.updated,
            data.sync.deleted,
            data.sync.rebuilt,
            data.sync.ms
        ),
        format!(
            "Totals: {} files, {} symbols, {} edges",
            data.totals.files, data.totals.symbols, data.totals.edges
        ),
    ];
    for r in data.repos {
        out.push(format!("  {:<14}: {} files", r.repo, r.files));
    }
    Ok(out.join("\n"))
}
