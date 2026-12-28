//! Atomic SQLite WAL code graph store with FTS5 symbol search and Unity GUID resolution.
use super::extractors::extract_file;
use super::workspaces::{parse_godot_autoloads, walk_root_files, WorkspaceConfig};
use rusqlite::{params, Connection};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{Duration, Instant};

const SCHEMA_REV: i64 = 5;

const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files (
    path TEXT PRIMARY KEY,
    repo TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    ext TEXT NOT NULL,
    mtime_ns INTEGER NOT NULL,
    size INTEGER NOT NULL,
    line_count INTEGER NOT NULL,
    class_name TEXT NOT NULL DEFAULT '',
    extends_name TEXT NOT NULL DEFAULT '',
    doc TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS symbols (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    file_path TEXT NOT NULL REFERENCES files(path) ON DELETE CASCADE,
    repo TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    name TEXT NOT NULL,
    qual_name TEXT NOT NULL,
    kind TEXT NOT NULL,
    signature TEXT NOT NULL DEFAULT '',
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    doc TEXT NOT NULL DEFAULT ''
);
CREATE VIRTUAL TABLE IF NOT EXISTS symbols_fts USING fts5(
    name, qual_name, rel_path, signature,
    content='symbols', content_rowid='id',
    tokenize='unicode61 tokenchars _'
);
CREATE TABLE IF NOT EXISTS edges (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    caller_file TEXT NOT NULL REFERENCES files(path) ON DELETE CASCADE,
    caller_symbol TEXT NOT NULL DEFAULT '',
    caller_line INTEGER NOT NULL DEFAULT 0,
    target_name TEXT NOT NULL,
    target_member TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS guids (
    guid TEXT PRIMARY KEY,
    rel_path TEXT NOT NULL,
    meta_path TEXT NOT NULL REFERENCES files(path) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_files_rel ON files(rel_path);
CREATE INDEX IF NOT EXISTS idx_files_class ON files(class_name);
CREATE INDEX IF NOT EXISTS idx_sym_name ON symbols(name);
CREATE INDEX IF NOT EXISTS idx_sym_qual ON symbols(qual_name);
CREATE INDEX IF NOT EXISTS idx_sym_file ON symbols(file_path);
CREATE INDEX IF NOT EXISTS idx_edge_target ON edges(target_name, target_member);
CREATE INDEX IF NOT EXISTS idx_edge_caller ON edges(caller_file);
";

#[derive(Clone, Debug, Default)]
pub struct SyncStats {
    pub scanned: usize,
    pub added: usize,
    pub updated: usize,
    pub deleted: usize,
    pub rebuilt: bool,
    pub ms: f64,
}

pub fn open_db(path: &Path) -> rusqlite::Result<Connection> {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                Some(format!("Refusing non-regular database path: {}", path.display())),
            ));
        }
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            if parent
                .file_name()
                .is_some_and(|n| n == super::workspaces::REPO_STATE_DIR)
            {
                if let Some(repo_root) = parent.parent() {
                    if !repo_root.as_os_str().is_empty() {
                        super::workspaces::ensure_repo_infrastructure(repo_root).map_err(|e| {
                            rusqlite::Error::SqliteFailure(
                                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                                Some(e.to_string()),
                            )
                        })?;
                    }
                }
            }
            crate::platform::fs::ensure_private_dir(parent).map_err(|e| {
                rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                    Some(e.to_string()),
                )
            })?;
        }
    }
    let mut conn = Connection::open(path)?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    conn.busy_timeout(Duration::from_secs(5))?;
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    let _ = conn.pragma_update(None, "synchronous", "NORMAL");
    let _ = conn.pragma_update(None, "foreign_keys", "ON");
    ensure_schema(&mut conn, false)?;
    Ok(conn)
}

pub fn ensure_schema(conn: &mut Connection, force: bool) -> rusqlite::Result<bool> {
    let cur_rev: Option<i64> = conn
        .query_row("SELECT value FROM meta WHERE key='schema_rev'", [], |r| {
            r.get::<_, String>(0)
        })
        .ok()
        .and_then(|s| s.parse().ok());
    if !force && cur_rev.is_some_and(|r| r >= SCHEMA_REV) {
        return Ok(false);
    }
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "DROP TABLE IF EXISTS guids;
         DROP TABLE IF EXISTS edges;
         DROP TABLE IF EXISTS symbols_fts;
         DROP TABLE IF EXISTS symbols;
         DROP TABLE IF EXISTS files;
         DROP TABLE IF EXISTS meta;",
    )?;
    tx.execute_batch(SCHEMA_SQL)?;
    tx.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES('schema_rev', ?1)",
        params![SCHEMA_REV.to_string()],
    )?;
    tx.commit()?;
    Ok(true)
}

fn load_autoloads(conn: &Connection) -> BTreeMap<String, String> {
    conn.query_row("SELECT value FROM meta WHERE key='autoloads'", [], |r| {
        r.get::<_, String>(0)
    })
    .ok()
    .and_then(|s| serde_json::from_str(&s).ok())
    .unwrap_or_default()
}

pub fn sync_if_needed(
    conn: &mut Connection,
    ws: &WorkspaceConfig,
    force: bool,
) -> rusqlite::Result<SyncStats> {
    let t0 = Instant::now();
    let rebuilt = if force { ensure_schema(conn, true)? } else { false };

    let mut disk: HashMap<String, (String, String, String, i64, i64)> = HashMap::new();
    for root in &ws.roots {
        for (full, rel, ext) in walk_root_files(root) {
            if let Ok(meta) = fs::metadata(&full) {
                let mtime_ns = meta
                    .mtime()
                    .saturating_mul(1_000_000_000)
                    .saturating_add(meta.mtime_nsec());
                disk.insert(
                    full.to_string_lossy().into_owned(),
                    (root.repo.clone(), rel, ext, mtime_ns, meta.size() as i64),
                );
            }
        }
    }
    for (full, repo, rel_base, prefix) in &ws.extra_files {
        let fn_str = full.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if super::redact::is_sensitive_filename(fn_str) {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(full) {
            if meta.file_type().is_symlink() || !meta.is_file() {
                continue;
            }
            if let Ok(rel_raw) = full.strip_prefix(rel_base) {
                let rel = format!("{prefix}{}", rel_raw.to_string_lossy().replace('\\', "/"));
                let ext = full
                    .extension()
                    .and_then(|s| s.to_str())
                    .map(|e| format!(".{}", e.to_ascii_lowercase()))
                    .unwrap_or_default();
                let mtime_ns = meta
                    .mtime()
                    .saturating_mul(1_000_000_000)
                    .saturating_add(meta.mtime_nsec());
                disk.insert(
                    full.to_string_lossy().into_owned(),
                    (repo.clone(), rel, ext, mtime_ns, meta.size() as i64),
                );
            }
        }
    }

    let mut existing: HashMap<String, (i64, i64)> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT path, mtime_ns, size FROM files")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, (r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))
        })?;
        for row in rows.flatten() {
            existing.insert(row.0, row.1);
        }
    }

    let deleted: Vec<String> = existing
        .keys()
        .filter(|p| !disk.contains_key(*p))
        .cloned()
        .collect();
    let added: Vec<String> = disk
        .keys()
        .filter(|p| !existing.contains_key(*p))
        .cloned()
        .collect();
    let updated: Vec<String> = disk
        .iter()
        .filter_map(|(p, info)| {
            existing
                .get(p)
                .filter(|(m, s)| *m != info.3 || *s != info.4)
                .map(|_| p.clone())
        })
        .collect();

    let mut autoloads = load_autoloads(conn);
    let mut autoload_changed = false;
    if let Some(gd) = &ws.godot_dir {
        let fresh = if ws.autoloads.is_empty() {
            parse_godot_autoloads(gd)
        } else {
            ws.autoloads.clone()
        };
        if fresh != autoloads {
            autoloads = fresh;
            autoload_changed = true;
        }
    }

    if !deleted.is_empty()
        || !added.is_empty()
        || !updated.is_empty()
        || rebuilt
        || autoload_changed
    {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if autoload_changed {
            let json = serde_json::to_string(&autoloads).unwrap_or_else(|_| "{}".into());
            tx.execute(
                "INSERT OR REPLACE INTO meta(key, value) VALUES('autoloads', ?1)",
                params![json],
            )?;
        }
        {
            let mut del_file = tx.prepare("DELETE FROM files WHERE path = ?1")?;
            for p in deleted.iter().chain(updated.iter()) {
                del_file.execute(params![p])?;
            }
        }
        {
            let mut ins_file = tx.prepare(
                "INSERT INTO files(path, repo, rel_path, ext, mtime_ns, size, line_count, class_name, extends_name, doc)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?;
            let mut ins_sym = tx.prepare(
                "INSERT INTO symbols(file_path, repo, rel_path, name, qual_name, kind, signature, start_line, end_line, doc)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?;
            let mut ins_edge = tx.prepare(
                "INSERT INTO edges(caller_file, caller_symbol, caller_line, target_name, target_member, kind)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            let mut ins_guid = tx.prepare(
                "INSERT OR REPLACE INTO guids(guid, rel_path, meta_path) VALUES(?1, ?2, ?3)",
            )?;
            for p in added.iter().chain(updated.iter()) {
                let (repo, rel, ext, mtime_ns, size) = &disk[p];
                let Ok(text) = super::redact::read_source_bounded(Path::new(p), 2 * 1024 * 1024) else {
                    continue;
                };
                let (meta, syms, edges) = extract_file(Path::new(p), rel, ext, &text, &autoloads);
                let safe_meta_doc = super::redact::redact_tokens(&meta.doc);
                ins_file.execute(params![
                    p,
                    repo,
                    rel,
                    ext,
                    mtime_ns,
                    size,
                    meta.line_count as i64,
                    meta.class_name,
                    meta.extends_name,
                    safe_meta_doc
                ])?;
                if let Some((guid, cs_rel)) = meta.unity_guid {
                    ins_guid.execute(params![guid, cs_rel, p])?;
                }
                for (name, qname, kind, sig, sl, el, doc) in syms {
                    let safe_sig = super::redact::redact_tokens(&sig);
                    let safe_doc = super::redact::redact_tokens(&doc);
                    ins_sym.execute(params![
                        p, repo, rel, name, qname, kind, safe_sig, sl as i64, el as i64, safe_doc
                    ])?;
                }
                for (csym, cln, tname, tmem, kind) in edges {
                    ins_edge.execute(params![p, csym, cln as i64, tname, tmem, kind])?;
                }
            }
        }
        // Keep FTS5 external-content table perfectly synced after bulk mutations
        tx.execute_batch("INSERT INTO symbols_fts(symbols_fts) VALUES('rebuild');")?;
        tx.commit()?;
    }

    Ok(SyncStats {
        scanned: disk.len(),
        added: added.len(),
        updated: updated.len(),
        deleted: deleted.len(),
        rebuilt,
        ms: (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0,
    })
}
