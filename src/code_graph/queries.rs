//! FTS5-backed explore, slice, outline, impact, trace, diff-context, and status queries
//! with AND→OR ranking, path/repo/kind filtering, session-level deduplication, long-line
//! truncation, hard token budgets, and token-savings estimates.
use super::db::{open_db, sync_if_needed};
use super::workspaces::resolve_workspace;
use rusqlite::{params, Connection};
use serde::Serialize;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::process::Command;

pub const DEFAULT_MAX_TOKENS: usize = 2500;
const MAX_LINE_CHARS: usize = 240;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExploreMode {
    #[default]
    Full,
    Outline,
}

impl ExploreMode {
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "full" => Ok(Self::Full),
            "outline" | "compact" => Ok(Self::Outline),
            _ => Err("mode must be 'full' or 'outline'"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ExploreOptions<'a> {
    pub budget_lines: usize,
    pub max_tokens: usize,
    pub mode: ExploreMode,
    pub path_filter: Option<&'a str>,
    pub repo_filter: Option<&'a str>,
    pub kind_filter: Option<&'a str>,
}

impl<'a> Default for ExploreOptions<'a> {
    fn default() -> Self {
        Self {
            budget_lines: 160,
            max_tokens: DEFAULT_MAX_TOKENS,
            mode: ExploreMode::Full,
            path_filter: None,
            repo_filter: None,
            kind_filter: None,
        }
    }
}

impl<'a> ExploreOptions<'a> {
    pub fn with_budget(budget_lines: usize) -> Self {
        Self {
            budget_lines,
            ..Default::default()
        }
    }
}

/// Stateful per-session cache of source slices already returned unchanged to the agent.
#[derive(Clone, Debug, Default)]
pub struct SessionSliceCache {
    entries: HashMap<String, Vec<(usize, usize, i64)>>,
}

impl SessionSliceCache {
    pub fn is_covered(
        &self,
        file_path: &str,
        start_line: usize,
        end_line: usize,
        mtime_ns: i64,
    ) -> bool {
        self.entries.get(file_path).is_some_and(|ranges| {
            ranges
                .iter()
                .any(|&(cs, ce, cm)| cm == mtime_ns && cs <= start_line && ce >= end_line)
        })
    }

    pub fn record(&mut self, file_path: &str, start_line: usize, end_line: usize, mtime_ns: i64) {
        let vec = self.entries.entry(file_path.to_string()).or_default();
        if let Some(existing) = vec
            .iter_mut()
            .find(|(cs, ce, cm)| *cm == mtime_ns && *cs <= start_line && *ce >= end_line)
        {
            let _ = existing;
            return;
        }
        vec.retain(|(cs, ce, cm)| !(*cm == mtime_ns && start_line <= *cs && end_line >= *ce));
        vec.push((start_line, end_line, mtime_ns));
        if vec.len() > 64 {
            let drain = vec.len() - 64;
            vec.drain(..drain);
        }
    }
}

#[derive(Clone, Debug)]
pub struct QueryResult {
    pub text: String,
    pub returned_bytes: usize,
    pub avoided_bytes: usize,
    pub cache_hits: u64,
}

impl QueryResult {
    fn from_text(text: String, avoided_bytes: usize) -> Self {
        let safe = super::redact::redact_tokens(&text);
        let returned_bytes = safe.len();
        Self {
            text: safe,
            returned_bytes,
            avoided_bytes: avoided_bytes.max(returned_bytes),
            cache_hits: 0,
        }
    }

    fn with_cache_hits(mut self, cache_hits: u64) -> Self {
        self.cache_hits = cache_hits;
        self
    }
}

#[derive(Clone, Debug)]
struct SymRow {
    file_path: String,
    repo: String,
    rel_path: String,
    qual_name: String,
    kind: String,
    signature: String,
    start_line: usize,
    end_line: usize,
    mtime_ns: i64,
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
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

fn display_rel<'a>(repo: &str, rel_path: &'a str) -> &'a str {
    let prefix = format!("{repo}:");
    rel_path.strip_prefix(&prefix).unwrap_or(rel_path)
}

fn truncate_line(line: &str) -> Cow<'_, str> {
    let total = line.chars().count();
    if total <= MAX_LINE_CHARS {
        Cow::Borrowed(line)
    } else {
        let mut s: String = line.chars().take(MAX_LINE_CHARS).collect();
        s.push_str(&format!("…[+{} chars]", total - MAX_LINE_CHARS));
        Cow::Owned(s)
    }
}

fn overlap_covered(covered: &[(usize, usize)], s: usize, e: usize) -> bool {
    let span = e.saturating_sub(s) + 1;
    if span == 0 {
        return true;
    }
    covered.iter().any(|&(cs, ce)| {
        let os = s.max(cs);
        let oe = e.min(ce);
        if oe < os {
            false
        } else {
            let ov = oe - os + 1;
            ov * 100 >= span * 85
        }
    })
}

fn symbol_refs(conn: &Connection, file_path: &str, qual_name: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT DISTINCT target_name, target_member FROM edges
         WHERE caller_file = ?1 AND caller_symbol = ?2 LIMIT ?3",
    ) {
        if let Ok(rows) = stmt.query_map(params![file_path, qual_name, limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) {
            out.extend(rows.flatten().map(|(t, m)| {
                if m.is_empty() {
                    t
                } else {
                    format!("{t}.{m}")
                }
            }));
        }
    }
    out
}

fn format_outline_entry(conn: &Connection, row: &SymRow) -> String {
    let disp = display_rel(&row.repo, &row.rel_path);
    let sig: String = row.signature.trim().chars().take(72).collect();
    let refs = symbol_refs(conn, &row.file_path, &row.qual_name, 5);
    let refs_part = if refs.is_empty() {
        String::new()
    } else {
        format!(" -> {}", refs.join(", "))
    };
    if sig.is_empty() {
        format!(
            "{disp}:L{}-L{} [{}] {}{refs_part}",
            row.start_line, row.end_line, row.kind, row.qual_name
        )
    } else {
        format!(
            "{disp}:L{}-L{} [{}] {}  {sig}{refs_part}",
            row.start_line, row.end_line, row.kind, row.qual_name
        )
    }
}

fn format_slice(
    conn: &Connection,
    row: &SymRow,
    context_lines: usize,
    max_lines: usize,
) -> (String, usize, usize, usize, usize) {
    let (lines, full_bytes) = read_lines(&row.file_path);
    let disp = display_rel(&row.repo, &row.rel_path);
    if lines.is_empty() {
        return (
            format!("=== [{}] {disp} (unreadable) ===", row.repo),
            1,
            full_bytes,
            row.start_line,
            row.end_line,
        );
    }
    let s = row.start_line.saturating_sub(context_lines).max(1);
    let e = (row.end_line + context_lines).min(lines.len());
    let span = e.saturating_sub(s) + 1;
    let mut out = vec![format!(
        "=== [{}] {disp}:L{s}-L{e} ({span}L) · {} [{}] ===",
        row.repo, row.qual_name, row.kind
    )];
    if span > max_lines {
        out.push(format!(
            "(truncated: {span}L > max_lines={max_lines}; slice a narrower range/symbol below)"
        ));
        let mut nested = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT name, kind, start_line, end_line, signature FROM symbols
             WHERE file_path = ?1 AND end_line >= ?2 AND start_line <= ?3
               AND NOT (start_line = ?2 AND end_line = ?3)
             ORDER BY start_line LIMIT 25",
        ) {
            if let Ok(rows) = stmt.query_map(params![row.file_path, s as i64, e as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            }) {
                nested.extend(rows.flatten());
            }
        }
        if !nested.is_empty() {
            for ch in nested {
                let sig: String = ch.4.chars().take(72).collect();
                out.push(format!("  L{}-L{} [{}] {}  {sig}", ch.2, ch.3, ch.1, ch.0));
            }
        } else {
            let head_n = (max_lines / 2).max(6).min(span);
            let tail_n = (max_lines / 4).max(3).min(span.saturating_sub(head_n));
            for ln in s..(s + head_n) {
                out.push(format!("{ln}|{}", truncate_line(&lines[ln - 1])));
            }
            let omitted = span.saturating_sub(head_n + tail_n);
            if omitted > 0 {
                out.push(format!("  ... ({omitted} lines omitted) ..."));
            }
            if tail_n > 0 {
                for ln in (e - tail_n + 1)..=e {
                    out.push(format!("{ln}|{}", truncate_line(&lines[ln - 1])));
                }
            }
        }
        let n = out.len();
        return (out.join("\n"), n, full_bytes, s, e);
    }
    let mut prev_blank = false;
    for ln in s..=e {
        let raw = &lines[ln - 1];
        if raw.trim().is_empty() {
            if prev_blank {
                continue;
            }
            prev_blank = true;
            out.push(format!("{ln}|"));
        } else {
            prev_blank = false;
            out.push(format!("{ln}|{}", truncate_line(raw)));
        }
    }
    let refs = symbol_refs(conn, &row.file_path, &row.qual_name, 8);
    if !refs.is_empty() {
        out.push(format!("  -> refs: {}", refs.join(", ")));
    }
    let n = out.len();
    (out.join("\n"), n, full_bytes, s, e)
}

fn is_source_ext_hint(tok: &str) -> bool {
    const EXTS: &[&str] = &[
        ".rs", ".gd", ".gdshader", ".tscn", ".cs", ".shader", ".hlsl", ".h", ".hpp", ".c", ".cpp",
        ".ts", ".tsx", ".js", ".jsx", ".mjs", ".vue", ".svelte", ".astro", ".html", ".htm", ".css",
        ".scss", ".sass", ".sql", ".proto", ".graphql", ".gql", ".sh", ".bash", ".zsh", ".tf",
        ".tfvars", ".dockerfile", ".dart", ".zig", ".ex", ".exs", ".scala", ".sc", ".py", ".go",
        ".java", ".kt", ".swift", ".php", ".rb", ".lua", ".qml", ".wgsl", ".glsl", ".md",
    ];
    let lc = tok.to_ascii_lowercase();
    EXTS.iter().any(|e| lc.ends_with(e))
}

fn split_query_terms(query: &str) -> (Vec<String>, Vec<String>) {
    let stop = [
        "the", "and", "for", "how", "does", "work", "what", "where", "when", "with", "from",
        "into", "this", "that", "about", "find", "show", "code", "file",
    ];
    let mut path_hints = Vec::new();
    let mut fts_terms = Vec::new();
    for raw in query.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}')) {
        let tok = raw.trim().trim_matches(|c: char| matches!(c, '"' | '\'' | '`'));
        if tok.is_empty() {
            continue;
        }
        if (tok.contains('/') || is_source_ext_hint(tok))
            && !tok.contains("://")
            && !tok.starts_with("/api/v")
        {
            path_hints.push(tok.trim_start_matches("./").to_string());
            if let Some(stem) = tok.rsplit('/').next() {
                let stem = stem.split('.').next().unwrap_or(stem);
                if stem.len() >= 2 {
                    let lc = stem.to_ascii_lowercase();
                    if !stop.contains(&lc.as_str()) && !fts_terms.contains(&lc) {
                        fts_terms.push(lc);
                    }
                }
            }
            continue;
        }
        for part in tok.split(|c: char| !c.is_alphanumeric() && c != '_') {
            let lc = part.trim().to_ascii_lowercase();
            if lc.len() >= 2 && !stop.contains(&lc.as_str()) && !fts_terms.contains(&lc) {
                fts_terms.push(lc);
            }
        }
    }
    fts_terms.truncate(8);
    path_hints.truncate(4);
    (path_hints, fts_terms)
}

fn is_test_candidate(rel_path: &str, qual_name: &str) -> bool {
    let rel = rel_path.to_ascii_lowercase();
    let qn = qual_name.to_ascii_lowercase();
    rel.starts_with("tests/")
        || rel.contains("/tests/")
        || rel.contains("_test.")
        || rel.contains(".test.")
        || rel.contains(".spec.")
        || qn.contains("::tests::")
        || qn.starts_with("test_")
}

fn query_wants_tests(query_lc: &str) -> bool {
    query_lc.contains("test")
        || query_lc.contains("spec")
        || query_lc.contains("mock")
        || query_lc.contains("fixture")
}

fn query_wants_docs(query_lc: &str) -> bool {
    query_lc.contains("doc")
        || query_lc.contains("readme")
        || query_lc.contains("guide")
        || query_lc.contains(".md")
}

fn lexical_normalize(path: &Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn path_matches_filter(
    file_path: &str,
    repo: &str,
    rel_path: &str,
    filter: &str,
    git_root: &Path,
) -> bool {
    let norm = filter
        .trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_end_matches('/')
        .to_string();
    if norm.is_empty() {
        return true;
    }
    let norm_lc = norm.to_ascii_lowercase();
    let rel_lc = rel_path.to_ascii_lowercase();
    let disp_lc = display_rel(repo, rel_path).to_ascii_lowercase();
    let fp_lc = file_path.replace('\\', "/").to_ascii_lowercase();
    if rel_lc.contains(&norm_lc) || disp_lc.contains(&norm_lc) || fp_lc.contains(&norm_lc) {
        return true;
    }
    // Resolve workspace-relative paths inside git_root only (e.g. `src/sub/...`)
    let canon_root = lexical_normalize(git_root);
    let joined = lexical_normalize(&git_root.join(&norm));
    if joined.starts_with(&canon_root) {
        let joined_s = joined.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
        if !joined_s.is_empty() && fp_lc.starts_with(&joined_s) {
            return true;
        }
    }
    if let Ok(canon) = fs::canonicalize(git_root.join(&norm)) {
        if canon.starts_with(&canon_root) {
            let cs = canon.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
            if fp_lc.starts_with(&cs) {
                return true;
            }
        }
    }
    false
}

fn matches_filters(row: &SymRow, opts: &ExploreOptions<'_>, git_root: &Path) -> bool {
    if let Some(rf) = opts.repo_filter.map(str::trim).filter(|s| !s.is_empty()) {
        if !row.repo.eq_ignore_ascii_case(rf) {
            return false;
        }
    }
    if let Some(kf) = opts.kind_filter.map(str::trim).filter(|s| !s.is_empty()) {
        if !row.kind.to_ascii_lowercase().contains(&kf.to_ascii_lowercase()) {
            return false;
        }
    }
    if let Some(pf) = opts.path_filter.map(str::trim).filter(|s| !s.is_empty()) {
        if !path_matches_filter(&row.file_path, &row.repo, &row.rel_path, pf, git_root) {
            return false;
        }
    }
    true
}

fn query_explore_inner(
    query: &str,
    opts: &ExploreOptions<'_>,
    workspace: Option<&Path>,
    mut cache: Option<&mut SessionSliceCache>,
) -> Result<QueryResult, String> {
    let ws = resolve_workspace(workspace);
    let mut conn = open_db(&ws.db_path).map_err(|e| e.to_string())?;
    let _ = sync_if_needed(&mut conn, &ws, false).map_err(|e| e.to_string())?;

    let (path_hints, terms) = split_query_terms(query);
    let query_lc = query.to_ascii_lowercase();
    let wants_tests = query_wants_tests(&query_lc);
    let wants_docs = query_wants_docs(&query_lc);
    let has_scope_filter = opts.repo_filter.is_some_and(|s| !s.trim().is_empty())
        || opts.path_filter.is_some_and(|s| !s.trim().is_empty());
    let primary_repo = ws.roots.first().map(|r| r.repo.as_str()).unwrap_or("");

    let mut scored: Vec<(i32, SymRow)> = Vec::new();
    let mut seen_keys = HashSet::new();
    let push_hit = |scored: &mut Vec<(i32, SymRow)>,
                    seen_keys: &mut HashSet<(String, usize)>,
                    base_score: i32,
                    row: SymRow| {
        if !matches_filters(&row, opts, &ws.git_root) {
            return;
        }
        let key = (row.file_path.clone(), row.start_line);
        if !seen_keys.insert(key) {
            return;
        }
        let mut score = base_score;
        if !primary_repo.is_empty() && !has_scope_filter && !wants_docs {
            if row.repo == primary_repo {
                score += 30;
            } else {
                score -= 35;
            }
        }
        if !wants_tests && is_test_candidate(&row.rel_path, &row.qual_name) {
            score -= 45;
        }
        if !wants_docs && (row.rel_path.ends_with(".md") || row.kind == "doc_section") {
            score -= 25;
        }
        scored.push((score, row));
    };

    let sym_select = "SELECT s.file_path, s.repo, s.rel_path, s.qual_name, s.kind, s.signature, s.start_line, s.end_line, COALESCE(f.mtime_ns, 0)";
    let row_mapper = |r: &rusqlite::Row<'_>| -> rusqlite::Result<SymRow> {
        Ok(SymRow {
            file_path: r.get(0)?,
            repo: r.get(1)?,
            rel_path: r.get(2)?,
            qual_name: r.get(3)?,
            kind: r.get(4)?,
            signature: r.get(5)?,
            start_line: r.get::<_, i64>(6)?.max(1) as usize,
            end_line: r.get::<_, i64>(7)?.max(1) as usize,
            mtime_ns: r.get::<_, i64>(8)?,
        })
    };

    // Phase 0: Exact symbol name / qual_name match (always outranks fuzzy primary-repo hits)
    {
        let mut exact_cands: Vec<String> = Vec::new();
        for tok in query.split_whitespace() {
            let clean = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | ',' | ';' | '(' | ')'));
            if clean.len() < 2 {
                continue;
            }
            if !exact_cands.iter().any(|c| c == clean) {
                exact_cands.push(clean.to_string());
            }
            let short = clean.rsplit(&['.', ':'][..]).next().unwrap_or(clean);
            if short.len() >= 2 && !exact_cands.iter().any(|c| c == short) {
                exact_cands.push(short.to_string());
            }
        }
        exact_cands.truncate(8);
        for cand in exact_cands {
            let sql = format!(
                "{sym_select}
                 FROM symbols s
                 LEFT JOIN files f ON f.path = s.file_path
                 WHERE s.qual_name = ?1 OR s.name = ?1
                 LIMIT 20"
            );
            if let Ok(mut stmt) = conn.prepare(&sql) {
                if let Ok(rows) = stmt.query_map(params![cand], row_mapper) {
                    for row in rows.flatten() {
                        push_hit(&mut scored, &mut seen_keys, 220, row);
                    }
                }
            }
        }
    }

    // Phase 1: AND FTS5 match (strict high-precision)
    if terms.len() >= 2 {
        let fts_and = terms
            .iter()
            .map(|t| format!("\"{t}\"*"))
            .collect::<Vec<_>>()
            .join(" AND ");
        let sql = format!(
            "{sym_select}, bm25(symbols_fts, 4.0, 3.0, 2.0, 1.0) AS score
             FROM symbols_fts
             JOIN symbols s ON s.id = symbols_fts.rowid
             LEFT JOIN files f ON f.path = s.file_path
             WHERE symbols_fts MATCH ?1
             ORDER BY score LIMIT 40"
        );
        if let Ok(mut stmt) = conn.prepare(&sql) {
            if let Ok(rows) = stmt.query_map(params![fts_and], |r| Ok((r.get::<_, f64>(9)?, row_mapper(r)?))) {
                for (rank_idx, item) in rows.flatten().enumerate() {
                    push_hit(&mut scored, &mut seen_keys, 140 - rank_idx as i32, item.1);
                }
            }
        }
    }

    // Phase 2: Path hint & explicit path_filter matching
    let mut path_queries: Vec<String> = path_hints.clone();
    if let Some(pf) = opts.path_filter.map(str::trim).filter(|s| !s.is_empty()) {
        path_queries.push(pf.to_string());
    }
    for ph in path_queries {
        let like = format!("%{ph}%");
        let joined_like = format!(
            "{}%",
            lexical_normalize(&ws.git_root.join(&ph))
                .to_string_lossy()
                .replace('\\', "/")
        );
        let sql = format!(
            "{sym_select}
             FROM symbols s
             LEFT JOIN files f ON f.path = s.file_path
             WHERE s.rel_path LIKE ?1 OR s.file_path LIKE ?2
             ORDER BY s.start_line ASC LIMIT 40"
        );
        if let Ok(mut stmt) = conn.prepare(&sql) {
            if let Ok(rows) = stmt.query_map(params![like, joined_like], row_mapper) {
                for row in rows.flatten() {
                    push_hit(&mut scored, &mut seen_keys, 125, row);
                }
            }
        }
    }

    // Phase 3: OR FTS5 fallback with matched-term coverage bonus
    if scored.len() < 8 && !terms.is_empty() {
        let fts_or = terms
            .iter()
            .map(|t| format!("\"{t}\"*"))
            .collect::<Vec<_>>()
            .join(" OR ");
        let sql = format!(
            "{sym_select}, bm25(symbols_fts, 4.0, 3.0, 2.0, 1.0) AS score
             FROM symbols_fts
             JOIN symbols s ON s.id = symbols_fts.rowid
             LEFT JOIN files f ON f.path = s.file_path
             WHERE symbols_fts MATCH ?1
             ORDER BY score LIMIT 60"
        );
        if let Ok(mut stmt) = conn.prepare(&sql) {
            if let Ok(rows) = stmt.query_map(params![fts_or], |r| Ok((r.get::<_, f64>(9)?, row_mapper(r)?))) {
                for (rank_idx, item) in rows.flatten().enumerate() {
                    let hay = format!(
                        "{} {} {} {}",
                        item.1.qual_name, item.1.rel_path, item.1.signature, item.1.kind
                    )
                    .to_ascii_lowercase();
                    let matched = terms.iter().filter(|t| hay.contains(t.as_str())).count() as i32;
                    push_hit(&mut scored, &mut seen_keys, 70 + matched * 20 - rank_idx as i32, item.1);
                }
            }
        }
    }

    // Phase 4: HTTP route edge lookup
    if query.contains("/api/v") {
        let like = format!("%{}%", query.trim());
        if let Ok(mut stmt) = conn.prepare(
            "SELECT DISTINCT f.path, f.repo, f.rel_path, e.caller_symbol, e.kind, e.caller_line, COALESCE(f.mtime_ns, 0)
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
                    signature: String::new(),
                    start_line: ln.saturating_sub(3).max(1),
                    end_line: ln + 12,
                    mtime_ns: r.get(6)?,
                })
            }) {
                for row in rows.flatten() {
                    push_hit(&mut scored, &mut seen_keys, 130, row);
                }
            }
        }
    }

    scored.sort_by_key(|a| std::cmp::Reverse(a.0));
    let max_bytes = opts.max_tokens.saturating_mul(4).max(400);
    let mode_tag = match opts.mode {
        ExploreMode::Full => "full",
        ExploreMode::Outline => "outline",
    };
    let mut parts = vec![format!(
        "Explore '{query}' in '{}' ({}, mode={mode_tag}, budget={}L/{}t):",
        ws.name, ws.profile, opts.budget_lines, opts.max_tokens
    )];
    let mut used_lines = 1usize;
    let mut used_bytes = parts[0].len();
    let mut avoided_bytes = 0usize;
    let mut cache_hits = 0u64;
    let mut seen_files = HashSet::new();
    let mut covered_ranges: HashMap<String, Vec<(usize, usize)>> = HashMap::new();

    for (_, row) in scored.into_iter().take(40) {
        if used_lines >= opts.budget_lines || used_bytes >= max_bytes {
            break;
        }
        let file_cov = covered_ranges.entry(row.file_path.clone()).or_default();
        if overlap_covered(file_cov, row.start_line, row.end_line) {
            continue;
        }

        match opts.mode {
            ExploreMode::Outline => {
                let entry = format_outline_entry(&conn, &row);
                if used_bytes + entry.len() + 1 > max_bytes && parts.len() > 1 {
                    break;
                }
                if seen_files.insert(row.file_path.clone()) {
                    if let Ok(m) = fs::metadata(&row.file_path) {
                        avoided_bytes += m.len() as usize;
                    }
                }
                used_bytes += entry.len() + 1;
                used_lines += 1;
                file_cov.push((row.start_line, row.end_line));
                parts.push(entry);
            }
            ExploreMode::Full => {
                if let Some(c) = cache.as_deref() {
                    if c.is_covered(&row.file_path, row.start_line, row.end_line, row.mtime_ns) {
                        cache_hits += 1;
                        let disp = display_rel(&row.repo, &row.rel_path);
                        let stub = format!(
                            "=== [{}] {disp}:L{}-L{} · {} [{}] (unchanged; already sent in session — call code_slice to re-read) ===",
                            row.repo, row.start_line, row.end_line, row.qual_name, row.kind
                        );
                        if seen_files.insert(row.file_path.clone()) {
                            if let Ok(m) = fs::metadata(&row.file_path) {
                                avoided_bytes += m.len() as usize;
                            }
                        }
                        used_bytes += stub.len() + 2;
                        used_lines += 1;
                        file_cov.push((row.start_line, row.end_line));
                        parts.push(stub);
                        continue;
                    }
                }
                let max_here = opts.budget_lines.saturating_sub(used_lines).clamp(14, 65);
                let (block, lines_n, full_bytes, s, e) = format_slice(&conn, &row, 0, max_here);
                if used_bytes + block.len() + 2 > max_bytes && parts.len() > 1 {
                    // Fallback to a compact outline line if full block exceeds remaining token budget.
                    let entry = format_outline_entry(&conn, &row);
                    if used_bytes + entry.len() < max_bytes {
                        if seen_files.insert(row.file_path.clone()) {
                            avoided_bytes += full_bytes;
                        }
                        used_bytes += entry.len() + 1;
                        used_lines += 1;
                        parts.push(entry);
                        continue;
                    }
                    break;
                }
                if seen_files.insert(row.file_path.clone()) {
                    avoided_bytes += full_bytes;
                }
                if let Some(c) = cache.as_deref_mut() {
                    c.record(&row.file_path, s, e, row.mtime_ns);
                }
                file_cov.push((s, e));
                used_bytes += block.len() + 2;
                used_lines += lines_n + 1;
                parts.push(block);
            }
        }
    }

    if parts.len() == 1 {
        parts.push("No matching symbols found.".into());
    }
    let sep = if opts.mode == ExploreMode::Outline { "\n" } else { "\n\n" };
    Ok(QueryResult::from_text(parts.join(sep), avoided_bytes).with_cache_hits(cache_hits))
}

pub fn query_explore_with(
    query: &str,
    opts: &ExploreOptions<'_>,
    workspace: Option<&Path>,
    cache: Option<&mut SessionSliceCache>,
) -> Result<QueryResult, String> {
    query_explore_inner(query, opts, workspace, cache)
}

pub fn query_explore(
    query: &str,
    budget_lines: usize,
    workspace: Option<&Path>,
) -> Result<QueryResult, String> {
    query_explore_inner(query, &ExploreOptions::with_budget(budget_lines), workspace, None)
}

pub fn query_slice_with(
    targets: &[String],
    max_lines: usize,
    context_lines: usize,
    max_tokens: usize,
    workspace: Option<&Path>,
    mut cache: Option<&mut SessionSliceCache>,
) -> Result<QueryResult, String> {
    let ws = resolve_workspace(workspace);
    let mut conn = open_db(&ws.db_path).map_err(|e| e.to_string())?;
    let _ = sync_if_needed(&mut conn, &ws, false).map_err(|e| e.to_string())?;

    let max_bytes = max_tokens.saturating_mul(4).max(400);
    let mut out = Vec::new();
    let mut used_bytes = 0usize;
    let mut avoided_bytes = 0usize;
    let mut seen_files = HashSet::new();
    let mut covered_ranges: HashMap<String, Vec<(usize, usize)>> = HashMap::new();

    for target in targets {
        if used_bytes >= max_bytes && !out.is_empty() {
            out.push(format!("(stopped at max_tokens={max_tokens} budget)"));
            break;
        }
        let t = target.trim();
        // file:L1-L2 range syntax
        if let Some((file_part, range_part)) = t.split_once(':') {
            if let Some((s_str, e_str)) = range_part.trim_start_matches('L').split_once('-') {
                if let (Ok(s), Ok(e)) = (
                    s_str.parse::<usize>(),
                    e_str.trim_start_matches('L').parse::<usize>(),
                ) {
                    let fspec = file_part.trim().replace('\\', "/");
                    let resolved = lexical_normalize(&ws.git_root.join(&fspec))
                        .to_string_lossy()
                        .replace('\\', "/");
                    let like = format!("%{fspec}");
                    let file_row: Option<(String, String, String, i64)> = conn
                        .query_row(
                            "SELECT path, repo, rel_path, COALESCE(mtime_ns, 0) FROM files
                             WHERE rel_path = ?1 OR path = ?2 OR rel_path LIKE ?3
                             ORDER BY CASE WHEN rel_path = ?1 THEN 0 WHEN path = ?2 THEN 1 ELSE 2 END
                             LIMIT 1",
                            params![fspec, resolved, like],
                            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                        )
                        .ok();
                    if let Some((fp, repo, rel, mtime_ns)) = file_row {
                        let row = SymRow {
                            file_path: fp.clone(),
                            repo,
                            rel_path: rel,
                            qual_name: format!("range:L{s}-L{e}"),
                            kind: "range".into(),
                            signature: String::new(),
                            start_line: s.max(1),
                            end_line: e.max(s),
                            mtime_ns,
                        };
                        let (block, _, full, rs, re) = format_slice(&conn, &row, context_lines, max_lines);
                        let file_cov = covered_ranges.entry(fp.clone()).or_default();
                        if !overlap_covered(file_cov, rs, re) {
                            if seen_files.insert(fp.clone()) {
                                avoided_bytes += full;
                            }
                            if let Some(c) = cache.as_deref_mut() {
                                c.record(&fp, rs, re, mtime_ns);
                            }
                            file_cov.push((rs, re));
                            used_bytes += block.len() + 2;
                            out.push(block);
                        }
                        continue;
                    }
                }
            }
        }

        let exact_like = format!("%{}%", escape_like(t));
        let dot_like = format!("%{}%", escape_like(&t.replace("::", ".")));
        let mut found = false;
        if let Ok(mut stmt) = conn.prepare(
            "SELECT s.file_path, s.repo, s.rel_path, s.qual_name, s.kind, s.signature, s.start_line, s.end_line, COALESCE(f.mtime_ns, 0)
             FROM symbols s
             LEFT JOIN files f ON f.path = s.file_path
             WHERE s.qual_name = ?1 OR s.name = ?1 OR s.qual_name LIKE ?2 ESCAPE '\\' OR s.qual_name LIKE ?3 ESCAPE '\\' OR s.rel_path LIKE ?3 ESCAPE '\\'
             ORDER BY CASE WHEN s.qual_name = ?1 THEN 0 WHEN s.name = ?1 THEN 1 ELSE 2 END
             LIMIT 4",
        ) {
            if let Ok(rows) = stmt.query_map(params![t, exact_like, dot_like], |r| {
                Ok(SymRow {
                    file_path: r.get(0)?,
                    repo: r.get(1)?,
                    rel_path: r.get(2)?,
                    qual_name: r.get(3)?,
                    kind: r.get(4)?,
                    signature: r.get(5)?,
                    start_line: r.get::<_, i64>(6)?.max(1) as usize,
                    end_line: r.get::<_, i64>(7)?.max(1) as usize,
                    mtime_ns: r.get(8)?,
                })
            }) {
                for row in rows.flatten() {
                    if used_bytes >= max_bytes && !out.is_empty() {
                        break;
                    }
                    found = true;
                    let fp = row.file_path.clone();
                    let mtime_ns = row.mtime_ns;
                    let (block, _, full, rs, re) = format_slice(&conn, &row, context_lines, max_lines);
                    let file_cov = covered_ranges.entry(fp.clone()).or_default();
                    if overlap_covered(file_cov, rs, re) {
                        continue;
                    }
                    if seen_files.insert(fp.clone()) {
                        avoided_bytes += full;
                    }
                    if let Some(c) = cache.as_deref_mut() {
                        c.record(&fp, rs, re, mtime_ns);
                    }
                    file_cov.push((rs, re));
                    used_bytes += block.len() + 2;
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

pub fn query_slice(
    targets: &[String],
    max_lines: usize,
    context_lines: usize,
    workspace: Option<&Path>,
) -> Result<QueryResult, String> {
    query_slice_with(targets, max_lines, context_lines, DEFAULT_MAX_TOKENS, workspace, None)
}

pub fn query_outline(
    file_spec: &str,
    max_symbols: usize,
    workspace: Option<&Path>,
) -> Result<QueryResult, String> {
    let ws = resolve_workspace(workspace);
    let mut conn = open_db(&ws.db_path).map_err(|e| e.to_string())?;
    let _ = sync_if_needed(&mut conn, &ws, false).map_err(|e| e.to_string())?;

    let spec = file_spec.trim().replace('\\', "/").trim_start_matches("./").to_string();
    if spec.is_empty() {
        return Err("File path must be non-empty.".into());
    }
    let resolved = lexical_normalize(&ws.git_root.join(&spec))
        .to_string_lossy()
        .replace('\\', "/");
    let primary_repo = ws.roots.first().map(|r| r.repo.as_str()).unwrap_or("");
    let suffix_like = format!("%/{spec}");
    let any_like = format!("%{spec}%");
    let file_row: Option<(String, String, String, i64, i64)> = conn
        .query_row(
            "SELECT path, repo, rel_path, line_count, size
             FROM files
             WHERE rel_path = ?1 OR path = ?2 OR rel_path LIKE ?3 OR rel_path LIKE ?4
             ORDER BY
                CASE WHEN rel_path = ?1 THEN 0 WHEN path = ?2 THEN 1 WHEN rel_path LIKE ?3 THEN 2 ELSE 3 END,
                CASE WHEN repo = ?5 THEN 0 ELSE 1 END,
                LENGTH(rel_path) ASC
             LIMIT 1",
            params![spec, resolved, suffix_like, any_like, primary_repo],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .ok();
    let Some((fp, repo, rel_path, line_count, file_size)) = file_row else {
        return Ok(QueryResult::from_text(
            format!("Outline '{spec}': file not found in index."),
            0,
        ));
    };

    let limit = max_symbols.clamp(5, 250);
    let mut syms = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT file_path, repo, rel_path, qual_name, kind, signature, start_line, end_line, 0
         FROM symbols
         WHERE file_path = ?1
         ORDER BY start_line ASC
         LIMIT ?2",
    ) {
        if let Ok(rows) = stmt.query_map(params![fp, limit as i64], |r| {
            Ok(SymRow {
                file_path: r.get(0)?,
                repo: r.get(1)?,
                rel_path: r.get(2)?,
                qual_name: r.get(3)?,
                kind: r.get(4)?,
                signature: r.get(5)?,
                start_line: r.get::<_, i64>(6)?.max(1) as usize,
                end_line: r.get::<_, i64>(7)?.max(1) as usize,
                mtime_ns: 0,
            })
        }) {
            syms.extend(rows.flatten());
        }
    }

    let disp = display_rel(&repo, &rel_path);
    let mut out = vec![format!(
        "Outline [{repo}] {disp} ({line_count}L, {} symbols):",
        syms.len()
    )];
    if syms.is_empty() {
        out.push("  (no indexed symbols)".into());
    } else {
        for sym in &syms {
            let sig: String = sym.signature.trim().chars().take(72).collect();
            let refs = symbol_refs(&conn, &sym.file_path, &sym.qual_name, 5);
            let refs_part = if refs.is_empty() {
                String::new()
            } else {
                format!(" -> {}", refs.join(", "))
            };
            out.push(format!(
                "  L{}-L{} [{}] {}  {sig}{refs_part}",
                sym.start_line, sym.end_line, sym.kind, sym.qual_name
            ));
        }
    }
    Ok(QueryResult::from_text(out.join("\n"), file_size.max(0) as usize))
}

fn parse_unified_zero_diff(diff_text: &str) -> BTreeMap<String, Vec<(usize, usize)>> {
    let mut map: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
    let mut cur_file: Option<String> = None;
    for line in diff_text.lines() {
        if let Some(rest) = line.strip_prefix("+++ ") {
            let raw = rest.trim();
            if raw.is_empty() || raw == "/dev/null" {
                cur_file = None;
            } else {
                let clean = raw
                    .strip_prefix("b/")
                    .or_else(|| raw.strip_prefix("w/"))
                    .or_else(|| raw.strip_prefix("i/"))
                    .unwrap_or(raw);
                cur_file = Some(clean.to_string());
            }
            continue;
        }
        if let Some(ref f) = cur_file {
            if let Some(hunk) = line.strip_prefix("@@ ") {
                if let Some(plus_part) = hunk.split_whitespace().find(|p| p.starts_with('+')) {
                    let nums = &plus_part[1..];
                    let (start_s, count_s) = nums.split_once(',').unwrap_or((nums, "1"));
                    if let (Ok(start), Ok(count)) = (start_s.parse::<usize>(), count_s.parse::<usize>()) {
                        let s = start.max(1);
                        let e = s + count.max(1) - 1;
                        map.entry(f.clone()).or_default().push((s, e));
                    }
                }
            }
        }
    }
    map
}

pub fn query_diff_context(
    base: Option<&str>,
    staged: bool,
    max_tokens: usize,
    workspace: Option<&Path>,
) -> Result<QueryResult, String> {
    if let Some(b) = base {
        let trimmed = b.trim();
        if trimmed.is_empty()
            || trimmed.len() > 128
            || trimmed.starts_with('-')
            || trimmed.chars().any(char::is_control)
        {
            return Err("Invalid git base ref.".into());
        }
    }
    let ws = resolve_workspace(workspace);
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(&ws.git_root)
        .args([
            "diff",
            "--unified=0",
            "--no-color",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
        ]);
    if staged {
        cmd.arg("--cached");
    } else if let Some(b) = base.map(str::trim).filter(|s| !s.is_empty()) {
        cmd.arg(b);
    } else {
        // Prefer diff vs HEAD when HEAD exists so both staged and unstaged edits appear.
        let has_head = Command::new("git")
            .arg("-C")
            .arg(&ws.git_root)
            .args(["rev-parse", "--verify", "HEAD"])
            .output()
            .is_ok_and(|o| o.status.success());
        if has_head {
            cmd.arg("HEAD");
        }
    }
    let output = cmd.output().map_err(|e| format!("Failed to run git diff: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git diff failed: {}", stderr.trim()));
    }
    let diff_text = String::from_utf8_lossy(&output.stdout);
    let changed = parse_unified_zero_diff(&diff_text);
    if changed.is_empty() {
        return Ok(QueryResult::from_text("No git diff changes found.".into(), 0));
    }

    let mut conn = open_db(&ws.db_path).map_err(|e| e.to_string())?;
    let _ = sync_if_needed(&mut conn, &ws, false).map_err(|e| e.to_string())?;

    let max_bytes = max_tokens.saturating_mul(4).max(400);
    let mut parts = vec![format!(
        "Diff context in '{}' ({} changed files, max_tokens={max_tokens}):",
        ws.name,
        changed.len()
    )];
    let mut used_bytes = parts[0].len();
    let mut avoided_bytes = 0usize;
    let mut seen_files = HashSet::new();
    let mut covered_ranges: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    let mut modified_symbols: Vec<String> = Vec::new();

    for (rel, ranges) in &changed {
        if used_bytes >= max_bytes {
            parts.push(format!("(stopped at max_tokens={max_tokens} budget)"));
            break;
        }
        let suffix_like = format!("%/{rel}");
        let file_row: Option<(String, String, String, i64)> = conn
            .query_row(
                "SELECT path, repo, rel_path, COALESCE(mtime_ns, 0) FROM files
                 WHERE rel_path = ?1 OR rel_path LIKE ?2
                 LIMIT 1",
                params![rel, suffix_like],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok();
        let Some((fp, repo, db_rel, mtime_ns)) = file_row else {
            continue;
        };

        let mut matched_rows: Vec<SymRow> = Vec::new();
        for &(hs, he) in ranges {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT file_path, repo, rel_path, qual_name, kind, signature, start_line, end_line, ?4
                 FROM symbols
                 WHERE file_path = ?1 AND end_line >= ?2 AND start_line <= ?3
                 ORDER BY (end_line - start_line) ASC
                 LIMIT 3",
            ) {
                if let Ok(rows) = stmt.query_map(params![fp, hs as i64, he as i64, mtime_ns], |r| {
                    Ok(SymRow {
                        file_path: r.get(0)?,
                        repo: r.get(1)?,
                        rel_path: r.get(2)?,
                        qual_name: r.get(3)?,
                        kind: r.get(4)?,
                        signature: r.get(5)?,
                        start_line: r.get::<_, i64>(6)?.max(1) as usize,
                        end_line: r.get::<_, i64>(7)?.max(1) as usize,
                        mtime_ns: r.get(8)?,
                    })
                }) {
                    matched_rows.extend(rows.flatten());
                }
            }
        }
        if matched_rows.is_empty() {
            for &(hs, he) in ranges.iter().take(4) {
                matched_rows.push(SymRow {
                    file_path: fp.clone(),
                    repo: repo.clone(),
                    rel_path: db_rel.clone(),
                    qual_name: format!("hunk:L{hs}-L{he}"),
                    kind: "hunk".into(),
                    signature: String::new(),
                    start_line: hs.saturating_sub(3).max(1),
                    end_line: he + 3,
                    mtime_ns,
                });
            }
        }

        for row in matched_rows {
            if used_bytes >= max_bytes {
                break;
            }
            let file_cov = covered_ranges.entry(fp.clone()).or_default();
            if overlap_covered(file_cov, row.start_line, row.end_line) {
                continue;
            }
            let (block, _, full, rs, re) = format_slice(&conn, &row, 0, 80);
            if used_bytes + block.len() + 2 > max_bytes && parts.len() > 1 {
                let entry = format_outline_entry(&conn, &row);
                if used_bytes + entry.len() < max_bytes {
                    used_bytes += entry.len() + 1;
                    parts.push(entry);
                }
                continue;
            }
            if seen_files.insert(fp.clone()) {
                avoided_bytes += full;
            }
            if row.kind != "hunk" && !modified_symbols.contains(&row.qual_name) {
                modified_symbols.push(row.qual_name.clone());
            }
            file_cov.push((rs, re));
            used_bytes += block.len() + 2;
            parts.push(block);
        }
    }

    // Direct 1-hop callers of modified symbols
    if !modified_symbols.is_empty() && used_bytes < max_bytes {
        let mut callers = Vec::new();
        let mut seen_callers = HashSet::new();
        for sym in modified_symbols.iter().take(12) {
            let short = sym.rsplit(&['.', '/', ':'][..]).next().unwrap_or(sym);
            if short.len() < 2 {
                continue;
            }
            if let Ok(mut stmt) = conn.prepare(
                "SELECT DISTINCT f.path, f.repo, f.rel_path, e.caller_symbol, e.caller_line, e.kind
                 FROM edges e
                 JOIN files f ON f.path = e.caller_file
                 WHERE e.target_name = ?1 OR e.target_name = ?2 OR e.target_member = ?2
                 LIMIT 8",
            ) {
                if let Ok(rows) = stmt.query_map(params![sym, short], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                }) {
                    for (cfp, crepo, crel, csym, cln, ckind) in rows.flatten() {
                        let disp = display_rel(&crepo, &crel);
                        let line = format!("  {disp}:L{cln}  {csym} ({ckind}) -> {short}");
                        if seen_callers.insert(line.clone()) {
                            if seen_files.insert(cfp.clone()) {
                                if let Ok(m) = fs::metadata(&cfp) {
                                    avoided_bytes += m.len() as usize;
                                }
                            }
                            callers.push(line);
                        }
                    }
                }
            }
        }
        if !callers.is_empty() {
            let mut sec = vec!["=== Direct Callers (hop=1) ===".to_string()];
            for c in callers.into_iter().take(30) {
                if used_bytes + c.len() + 1 > max_bytes {
                    break;
                }
                used_bytes += c.len() + 1;
                sec.push(c);
            }
            if sec.len() > 1 {
                parts.push(sec.join("\n"));
            }
        }
    }

    Ok(QueryResult::from_text(parts.join("\n\n"), avoided_bytes))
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
    let mut visited: HashSet<(String, String)> = HashSet::new();
    let mut seen_frontier: HashSet<String> = HashSet::new();
    let start_sym = symbol.trim().to_string();
    seen_frontier.insert(start_sym.clone());
    let mut frontier = vec![start_sym];
    let mut avoided_bytes = 0usize;
    let mut seen_files = HashSet::new();

    for hop in 1..=max_depth {
        let mut next = Vec::new();
        let mut hop_hits = Vec::new();
        for cur in &frontier {
            let short = cur.rsplit(&['.', '/', ':'][..]).next().unwrap_or(cur);
            let like = format!("%{}%", escape_like(cur));
            if let Ok(mut stmt) = conn.prepare(
                "SELECT DISTINCT f.path, f.repo, f.rel_path, e.caller_symbol, e.caller_line, e.kind, e.target_name
                 FROM edges e
                 JOIN files f ON f.path = e.caller_file
                 LEFT JOIN guids g ON g.guid = e.target_name
                 WHERE e.target_name = ?1 OR e.target_member = ?2 OR e.target_name LIKE ?3 ESCAPE '\\' OR g.rel_path LIKE ?3 ESCAPE '\\'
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
                        if visited.insert((rel.clone(), csym.clone())) {
                            if !csym.is_empty() && seen_frontier.insert(csym.clone()) {
                                next.push(csym.clone());
                            }
                            if seen_frontier.insert(rel.clone()) {
                                next.push(rel.clone());
                            }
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
        let like = format!("%{}%", escape_like(last));
        let mut nexts: Vec<(String, String)> = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT DISTINCT e.target_name, e.target_member FROM edges e
             JOIN files f ON f.path = e.caller_file
             WHERE f.rel_path LIKE ?1 ESCAPE '\\' OR e.caller_symbol LIKE ?1 ESCAPE '\\'
             LIMIT 30",
        ) {
            if let Ok(rows) = stmt.query_map(params![like], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            }) {
                nexts.extend(rows.flatten());
            }
        }
        for (tname, tmem) in nexts {
            let label = if tmem.is_empty() {
                tname.clone()
            } else {
                format!("{tname}::{tmem}")
            };
            let mut next_path = path.clone();
            next_path.push(label.clone());
            let label_lc = label.to_ascii_lowercase();
            let tname_lc = tname.to_ascii_lowercase();
            let tmem_lc = tmem.to_ascii_lowercase();
            if label_lc.contains(&target_lc)
                || tname_lc.contains(&target_lc)
                || (!tmem_lc.is_empty() && tmem_lc.contains(&target_lc))
            {
                return Ok(QueryResult::from_text(
                    format!("Trace ({} hops): {}", next_path.len() - 1, next_path.join(" -> ")),
                    4096,
                ));
            }
            if visited.insert(label_lc) {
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

#[derive(Clone, Debug)]
pub struct SearchOptions<'a> {
    pub path_filter: Option<&'a str>,
    pub repo_filter: Option<&'a str>,
    pub literal: bool,
    pub ignore_case: bool,
    pub context_lines: usize,
    pub expand: bool,
    pub max_matches: usize,
    pub max_tokens: usize,
}

impl<'a> Default for SearchOptions<'a> {
    fn default() -> Self {
        Self {
            path_filter: None,
            repo_filter: None,
            literal: false,
            ignore_case: false,
            context_lines: 0,
            expand: false,
            max_matches: 40,
            max_tokens: DEFAULT_MAX_TOKENS,
        }
    }
}

/// Graph-aware regex/literal body search over indexed files, grouped by enclosing symbol.
pub fn query_search(
    pattern: &str,
    opts: &SearchOptions<'_>,
    workspace: Option<&Path>,
    mut cache: Option<&mut SessionSliceCache>,
) -> Result<QueryResult, String> {
    let raw_pat = pattern.trim();
    if raw_pat.is_empty() {
        return Err("Search pattern must be non-empty.".into());
    }
    let pat_src = if opts.literal {
        regex::escape(raw_pat)
    } else {
        raw_pat.to_string()
    };
    let rx = regex::RegexBuilder::new(&pat_src)
        .case_insensitive(opts.ignore_case)
        .size_limit(2 * 1024 * 1024)
        .build()
        .map_err(|e| format!("Invalid search regex: {e}"))?;

    let ws = resolve_workspace(workspace);
    let mut conn = open_db(&ws.db_path).map_err(|e| e.to_string())?;
    let _ = sync_if_needed(&mut conn, &ws, false).map_err(|e| e.to_string())?;

    let primary_repo = ws.roots.first().map(|r| r.repo.as_str()).unwrap_or("");
    let max_matches = opts.max_matches.clamp(1, 200);
    let max_bytes = opts.max_tokens.saturating_mul(4).max(400);
    let ctx = opts.context_lines.min(5);

    let mut files = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT path, repo, rel_path, size, COALESCE(mtime_ns, 0)
         FROM files
         ORDER BY CASE WHEN repo = ?1 THEN 0 ELSE 1 END, rel_path ASC",
    ) {
        if let Ok(rows) = stmt.query_map(params![primary_repo], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?.max(0) as usize,
                r.get::<_, i64>(4)?,
            ))
        }) {
            files.extend(rows.flatten());
        }
    }

    let mut parts = vec![format!(
        "Search '{raw_pat}' in '{}' ({}, max_matches={max_matches}/{}t):",
        ws.name, ws.profile, opts.max_tokens
    )];
    let mut used_bytes = parts[0].len();
    let mut total_hits = 0usize;
    let mut matched_files = 0usize;
    let mut avoided_bytes = 0usize;
    let mut cache_hits = 0u64;
    let mut seen_files = HashSet::new();
    let mut covered_ranges: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
    let mut truncated = false;

    for (fp, repo, rel, file_size, mtime_ns) in files {
        if total_hits >= max_matches || used_bytes >= max_bytes {
            truncated = true;
            break;
        }
        if let Some(rf) = opts.repo_filter.map(str::trim).filter(|s| !s.is_empty()) {
            if !repo.eq_ignore_ascii_case(rf) {
                continue;
            }
        }
        if let Some(pf) = opts.path_filter.map(str::trim).filter(|s| !s.is_empty()) {
            if !path_matches_filter(&fp, &repo, &rel, pf, &ws.git_root) {
                continue;
            }
        }

        // Fast path: skip redacting files that cannot match at all.
        let Ok(raw_content) = super::redact::read_source_bounded(Path::new(&fp), 2 * 1024 * 1024) else {
            continue;
        };
        if !rx.is_match(&raw_content) {
            continue;
        }
        let full_bytes = raw_content.len();
        let safe = super::redact::redact_tokens(&raw_content);
        let lines: Vec<String> = safe.lines().map(String::from).collect();
        if lines.is_empty() {
            continue;
        }
        // Re-match on redacted lines so secrets can never act as a match oracle.
        let mut hit_lines = Vec::new();
        for (idx, line) in lines.iter().enumerate() {
            if rx.is_match(line) {
                hit_lines.push(idx + 1);
                if total_hits + hit_lines.len() >= max_matches {
                    truncated = true;
                    break;
                }
            }
        }
        if hit_lines.is_empty() {
            continue;
        }
        matched_files += 1;
        if seen_files.insert(fp.clone()) {
            avoided_bytes += full_bytes.max(file_size);
        }

        // Group matched lines by tightest enclosing symbol
        let mut groups: Vec<(SymRow, Vec<usize>)> = Vec::new();
        for ln in hit_lines {
            let sym: Option<SymRow> = conn
                .query_row(
                    "SELECT file_path, repo, rel_path, qual_name, kind, signature, start_line, end_line, ?3
                     FROM symbols
                     WHERE file_path = ?1 AND start_line <= ?2 AND end_line >= ?2
                     ORDER BY (end_line - start_line) ASC
                     LIMIT 1",
                    params![fp, ln as i64, mtime_ns],
                    |r| {
                        Ok(SymRow {
                            file_path: r.get(0)?,
                            repo: r.get(1)?,
                            rel_path: r.get(2)?,
                            qual_name: r.get(3)?,
                            kind: r.get(4)?,
                            signature: r.get(5)?,
                            start_line: r.get::<_, i64>(6)?.max(1) as usize,
                            end_line: r.get::<_, i64>(7)?.max(1) as usize,
                            mtime_ns: r.get(8)?,
                        })
                    },
                )
                .ok();
            let row = sym.unwrap_or_else(|| SymRow {
                file_path: fp.clone(),
                repo: repo.clone(),
                rel_path: rel.clone(),
                qual_name: format!("file:L{ln}"),
                kind: "match".into(),
                signature: String::new(),
                start_line: ln,
                end_line: ln,
                mtime_ns,
            });
            if let Some(last) = groups
                .iter_mut()
                .find(|(g, _)| g.qual_name == row.qual_name && g.start_line == row.start_line)
            {
                last.1.push(ln);
            } else {
                groups.push((row, vec![ln]));
            }
            total_hits += 1;
        }

        for (row, lns) in groups {
            if used_bytes >= max_bytes {
                truncated = true;
                break;
            }
            if opts.expand {
                let file_cov = covered_ranges.entry(row.file_path.clone()).or_default();
                if overlap_covered(file_cov, row.start_line, row.end_line) {
                    continue;
                }
                if let Some(c) = cache.as_deref() {
                    if c.is_covered(&row.file_path, row.start_line, row.end_line, row.mtime_ns) {
                        cache_hits += 1;
                        let disp = display_rel(&row.repo, &row.rel_path);
                        let stub = format!(
                            "=== [{}] {disp}:L{}-L{} · {} [{}] (unchanged; already sent in session — call code_slice to re-read) ===",
                            row.repo, row.start_line, row.end_line, row.qual_name, row.kind
                        );
                        used_bytes += stub.len() + 2;
                        file_cov.push((row.start_line, row.end_line));
                        parts.push(stub);
                        continue;
                    }
                }
                let (block, _, _, rs, re) = format_slice(&conn, &row, 0, 80);
                if used_bytes + block.len() + 2 > max_bytes && parts.len() > 1 {
                    truncated = true;
                    break;
                }
                if let Some(c) = cache.as_deref_mut() {
                    c.record(&row.file_path, rs, re, row.mtime_ns);
                }
                file_cov.push((rs, re));
                used_bytes += block.len() + 2;
                parts.push(block);
            } else {
                let disp = display_rel(&row.repo, &row.rel_path);
                let mut block = vec![format!(
                    "=== [{}] {disp}:L{}-L{} · {} [{}] ===",
                    row.repo, row.start_line, row.end_line, row.qual_name, row.kind
                )];
                let hit_set: HashSet<usize> = lns.iter().copied().collect();
                let mut emitted: HashSet<usize> = HashSet::new();
                for &ln in &lns {
                    let s = ln.saturating_sub(ctx).max(1);
                    let e = (ln + ctx).min(lines.len());
                    for k in s..=e {
                        if emitted.insert(k) {
                            let mark = if hit_set.contains(&k) { ">" } else { "" };
                            block.push(format!("{k}{mark}|{}", truncate_line(&lines[k - 1])));
                        }
                    }
                }
                let joined = block.join("\n");
                if used_bytes + joined.len() + 2 > max_bytes && parts.len() > 1 {
                    truncated = true;
                    break;
                }
                used_bytes += joined.len() + 2;
                parts.push(joined);
            }
        }
    }

    if total_hits == 0 {
        parts.push("No matches found.".into());
    } else if truncated {
        parts.push(format!(
            "(showing {total_hits} hits across {matched_files} files; refine path/repo or raise max_tokens/max_matches)"
        ));
    }
    Ok(QueryResult::from_text(parts.join("\n\n"), avoided_bytes).with_cache_hits(cache_hits))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_truncation_and_overlap_dedup_and_diff_parser_work() {
        let long_line = "x".repeat(MAX_LINE_CHARS + 120);
        let t = truncate_line(&long_line);
        assert!(t.contains("…[+120 chars]"));
        assert!(t.len() < long_line.len());
        assert_eq!(truncate_line("short"), "short");

        assert_eq!(display_rel("desktop", "desktop:src/main.rs"), "src/main.rs");
        assert_eq!(display_rel("desktop", "src/main.rs"), "src/main.rs");

        assert!(overlap_covered(&[(10, 40)], 12, 38));
        assert!(!overlap_covered(&[(10, 15)], 10, 40));

        let mut cache = SessionSliceCache::default();
        assert!(!cache.is_covered("/a.rs", 10, 20, 100));
        cache.record("/a.rs", 1, 50, 100);
        assert!(cache.is_covered("/a.rs", 10, 20, 100));
        // Invalidated when mtime changes
        assert!(!cache.is_covered("/a.rs", 10, 20, 101));

        let diff = "\
diff --git a/src/app.rs b/src/app.rs
--- a/src/app.rs
+++ b/src/app.rs
@@ -10,0 +11,3 @@
+fn added() {}
";
        let parsed = parse_unified_zero_diff(diff);
        assert_eq!(parsed.get("src/app.rs").unwrap(), &vec![(11, 13)]);
    }

    #[test]
    fn explore_outline_path_filter_session_cache_and_diff_context_work() {
        let tmp = std::env::temp_dir().join(format!("sd-cg-opt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let repo = tmp.join("repo");
        fs::create_dir_all(repo.join("src/alpha")).unwrap();
        fs::create_dir_all(repo.join("tests")).unwrap();
        let long_const = format!("const HUGE: &str = \"{}\";\n", "a".repeat(600));
        fs::write(
            repo.join("src/alpha/engine.rs"),
            format!(
                "pub fn compute_price(x: i32) -> i32 {{\n    x * 2\n}}\n{long_const}pub fn run_billing() -> i32 {{\n    engine::compute_price(21)\n}}\n"
            ),
        )
        .unwrap();
        fs::write(
            repo.join("tests/engine_test.rs"),
            "fn test_compute_price() {\n    let _ = compute_price(2);\n}\n",
        )
        .unwrap();
        let _ = Command::new("git").args(["init", "-q"]).current_dir(&repo).status();
        let _ = Command::new("git").args(["config", "user.email", "test@example.com"]).current_dir(&repo).status();
        let _ = Command::new("git").args(["config", "user.name", "Test"]).current_dir(&repo).status();
        let _ = Command::new("git").args(["add", "."]).current_dir(&repo).status();
        let _ = Command::new("git").args(["commit", "-q", "-m", "init"]).current_dir(&repo).status();

        // Point XDG_CACHE_HOME nowhere global — use a temp path via query helpers directly against repo
        let mut cache = SessionSliceCache::default();
        let opts = ExploreOptions {
            budget_lines: 120,
            max_tokens: 500,
            mode: ExploreMode::Full,
            path_filter: None,
            repo_filter: None,
            kind_filter: None,
        };
        let r1 = query_explore_with("src/alpha/engine.rs compute_price", &opts, Some(&repo), Some(&mut cache)).unwrap();
        assert!(r1.text.contains("compute_price"));
        // Main source should appear before test file
        let idx_src = r1.text.find("src/alpha/engine.rs").unwrap();
        if let Some(idx_test) = r1.text.find("tests/engine_test.rs") {
            assert!(idx_src < idx_test);
        }
        // Long line is truncated
        if r1.text.contains("HUGE") {
            assert!(r1.text.contains("…[+"));
        }
        // Second call hits session cache
        let r2 = query_explore_with("src/alpha/engine.rs compute_price", &opts, Some(&repo), Some(&mut cache)).unwrap();
        assert!(r2.text.contains("already sent in session"));

        // Outline mode is compact
        let ro = query_explore_with(
            "compute_price",
            &ExploreOptions { mode: ExploreMode::Outline, ..opts.clone() },
            Some(&repo),
            None,
        )
        .unwrap();
        assert!(ro.text.contains("mode=outline"));
        assert!(ro.text.contains("compute_price"));

        // Single-file outline
        let fo = query_outline("engine.rs", 50, Some(&repo)).unwrap();
        assert!(fo.text.contains("Outline ["));
        assert!(fo.text.contains("compute_price"));
        assert!(fo.text.contains("run_billing"));

        // Flag injection rejected for diff-context base
        assert!(query_diff_context(Some("--stat"), false, 1000, Some(&repo)).is_err());

        // Modify compute_price (with changed byte length to avoid same-ms racy-git stat)
        let updated = format!(
            "pub fn compute_price(x: i32) -> i32 {{\n    x * 3 + 1\n}}\n{long_const}pub fn run_billing() -> i32 {{\n    compute_price(21)\n}}\n"
        );
        fs::write(repo.join("src/alpha/engine.rs"), updated).unwrap();
        let dc = query_diff_context(None, false, 1500, Some(&repo)).unwrap();
        assert!(dc.text.contains("compute_price"), "diff context:\n{}", dc.text);
        assert!(dc.text.contains("run_billing"), "diff context callers:\n{}", dc.text);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn code_search_groups_by_symbol_supports_regex_expand_and_path_filter() {
        let tmp = std::env::temp_dir().join(format!("sd-cg-search-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let repo = tmp.join("repo");
        fs::create_dir_all(repo.join("src/multiplayer")).unwrap();
        fs::write(
            repo.join("src/multiplayer/cannons.rs"),
            "pub fn can_fire(active_id: i32) -> bool {\n    let held = cannons.held(active_id);\n    held > 0\n}\npub fn other() -> i32 { 1 }\n",
        )
        .unwrap();
        fs::write(
            repo.join("src/unrelated.rs"),
            "pub fn unrelated() -> i32 { let active_id = 9; active_id }\n",
        )
        .unwrap();
        let _ = Command::new("git").args(["init", "-q"]).current_dir(&repo).status();

        let opts = SearchOptions {
            path_filter: Some("src/multiplayer/"),
            ..Default::default()
        };
        let res = query_search(r"active_id|cannons\.held", &opts, Some(&repo), None).unwrap();
        assert!(res.text.contains("can_fire"), "search:\n{}", res.text);
        assert!(res.text.contains("2>|    let held = cannons.held(active_id);"), "search:\n{}", res.text);
        assert!(!res.text.contains("unrelated.rs"), "path filter failed:\n{}", res.text);

        // Literal mode treats dot literally without regex errors
        let lit = query_search("cannons.held", &SearchOptions { literal: true, ..opts.clone() }, Some(&repo), None).unwrap();
        assert!(lit.text.contains("cannons.held"));

        // Invalid regex returns an error
        assert!(query_search("[unclosed", &opts, Some(&repo), None).is_err());

        // Expand mode uses SessionSliceCache
        let mut cache = SessionSliceCache::default();
        let e1 = query_search("cannons.held", &SearchOptions { expand: true, literal: true, ..opts.clone() }, Some(&repo), Some(&mut cache)).unwrap();
        assert!(e1.text.contains("pub fn can_fire"));
        let e2 = query_search("cannons.held", &SearchOptions { expand: true, literal: true, ..opts }, Some(&repo), Some(&mut cache)).unwrap();
        assert!(e2.text.contains("already sent in session"));

        // Workspace-relative path matching works for outline & slice
        let outl = query_outline("src/multiplayer/cannons.rs", 20, Some(&repo)).unwrap();
        assert!(outl.text.contains("can_fire"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn impact_multi_hop_trace_member_slice_colons_and_concurrent_sync() {
        let repo = std::env::temp_dir().join(format!("sd-cg-graph-fixes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&repo);
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(repo.join("src")).unwrap();
        fs::write(
            repo.join("src/app.rs"),
            "pub fn leaf_target() {}\npub fn mid_one() { app::leaf_target(); }\npub fn mid_two() { app::leaf_target(); }\npub fn entry_top() { app::mid_one(); }\n",
        )
        .unwrap();

        let imp = query_impact("leaf_target", 3, 25, Some(&repo)).unwrap();
        assert!(imp.text.contains("mid_one"), "missing mid_one: {}", imp.text);
        assert!(imp.text.contains("mid_two"), "missing second caller in same file: {}", imp.text);
        assert!(imp.text.contains("entry_top"), "missing multi-hop caller entry_top: {}", imp.text);

        let tr = query_trace("entry_top", "app::leaf_target", 4, Some(&repo)).unwrap();
        assert!(tr.text.contains("app::leaf_target"), "trace missed target_member: {}", tr.text);

        let sl = query_slice(&["app::mid_one".into()], 40, 0, Some(&repo)).unwrap();
        assert!(sl.text.contains("pub fn mid_one()"), "slice missed partial :: lookup: {}", sl.text);

        // Concurrent sync_if_needed across two threads must not hit DEFERRED SQLITE_BUSY.
        let repo2 = repo.clone();
        let t1 = std::thread::spawn(move || {
            let ws = resolve_workspace(Some(&repo2));
            let mut c = open_db(&ws.db_path).unwrap();
            sync_if_needed(&mut c, &ws, false).unwrap();
        });
        let ws = resolve_workspace(Some(&repo));
        let mut c = open_db(&ws.db_path).unwrap();
        sync_if_needed(&mut c, &ws, false).unwrap();
        t1.join().unwrap();

        let _ = fs::remove_dir_all(&repo);
    }
}
