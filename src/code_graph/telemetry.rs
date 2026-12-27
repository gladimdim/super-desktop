//! SQLite WAL telemetry store for per-session opt-in state and token-savings tracking.
use super::settings::{canonical_dir, home_dir, CodeGraphSettings};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeColor {
    /// Disabled globally, not opted into for this terminal, or last query errored.
    Red,
    /// Enabled and opted in, waiting for the first query in this session.
    Yellow,
    /// Enabled, opted in, and actively queried with zero pending error.
    Green,
}

impl BadgeColor {
    pub fn css_class(self) -> &'static str {
        match self {
            Self::Red => "cg-red",
            Self::Yellow => "cg-yellow",
            Self::Green => "cg-green",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Red => "Disabled",
            Self::Yellow => "Ready",
            Self::Green => "Active",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectStats {
    pub queries: u64,
    pub tokens_saved: u64,
    pub returned_tokens: u64,
    pub avoided_tokens: u64,
    pub last_query_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionStats {
    pub session_id: String,
    pub harness: String,
    pub project_dir: String,
    pub opted_in: bool,
    pub queries: u64,
    pub tokens_saved: u64,
    pub returned_tokens: u64,
    pub avoided_tokens: u64,
    pub last_query_at: i64,
    pub last_error: String,
    pub updated_at: i64,
}

impl SessionStats {
    pub fn color(&self, global_enabled: bool) -> BadgeColor {
        if !global_enabled || !self.opted_in || !self.last_error.is_empty() {
            BadgeColor::Red
        } else if self.queries > 0 {
            BadgeColor::Green
        } else {
            BadgeColor::Yellow
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionBadgeState {
    pub color: BadgeColor,
    pub opted_in: bool,
    pub queries: u64,
    pub tokens_saved: u64,
    pub last_error: String,
}

impl Default for SessionBadgeState {
    fn default() -> Self {
        Self {
            color: BadgeColor::Red,
            opted_in: false,
            queries: 0,
            tokens_saved: 0,
            last_error: String::new(),
        }
    }
}

pub fn telemetry_db_path() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home_dir().join(".local/state"));
    base.join("super-desktop/code-graph-telemetry.sqlite")
}

fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn open_telemetry_at(path: &Path) -> rusqlite::Result<Connection> {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                Some(format!("Refusing non-regular telemetry path: {}", path.display())),
            ));
        }
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            crate::platform::fs::ensure_private_dir(parent).map_err(|e| {
                rusqlite::Error::SqliteFailure(
                    rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                    Some(e.to_string()),
                )
            })?;
        }
    }
    let conn = Connection::open(path)?;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    conn.busy_timeout(Duration::from_secs(5))?;
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    let _ = conn.pragma_update(None, "synchronous", "NORMAL");
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sessions (
            session_id TEXT PRIMARY KEY,
            harness TEXT NOT NULL DEFAULT '',
            project_dir TEXT NOT NULL DEFAULT '',
            opted_in INTEGER NOT NULL DEFAULT 0,
            queries INTEGER NOT NULL DEFAULT 0,
            tokens_saved INTEGER NOT NULL DEFAULT 0,
            returned_tokens INTEGER NOT NULL DEFAULT 0,
            avoided_tokens INTEGER NOT NULL DEFAULT 0,
            last_query_at INTEGER NOT NULL DEFAULT 0,
            last_error TEXT NOT NULL DEFAULT '',
            updated_at INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS project_totals (
            project_dir TEXT PRIMARY KEY,
            queries INTEGER NOT NULL DEFAULT 0,
            tokens_saved INTEGER NOT NULL DEFAULT 0,
            returned_tokens INTEGER NOT NULL DEFAULT 0,
            avoided_tokens INTEGER NOT NULL DEFAULT 0,
            last_query_at INTEGER NOT NULL DEFAULT 0
        );",
    )?;
    Ok(conn)
}

fn open() -> Option<Connection> {
    open_telemetry_at(&telemetry_db_path()).ok()
}

pub fn ensure_session_at(
    path: &Path,
    session_id: &str,
    harness: &str,
    project_dir: &str,
    default_opt_in: bool,
) -> rusqlite::Result<()> {
    if session_id.trim().is_empty() {
        return Ok(());
    }
    let conn = open_telemetry_at(path)?;
    let canon = canonical_dir(project_dir);
    let now = now_epoch_secs();
    conn.execute(
        "INSERT OR IGNORE INTO sessions(session_id, harness, project_dir, opted_in, updated_at)
         VALUES(?1, ?2, ?3, ?4, ?5)",
        params![session_id, harness, canon, default_opt_in as i64, now],
    )?;
    Ok(())
}

pub fn ensure_session(session_id: &str, harness: &str, project_dir: &str, default_opt_in: bool) {
    let _ = ensure_session_at(&telemetry_db_path(), session_id, harness, project_dir, default_opt_in);
}

pub fn set_session_opt_in_at(
    path: &Path,
    session_id: &str,
    harness: &str,
    project_dir: &str,
    opted_in: bool,
) -> rusqlite::Result<()> {
    if session_id.trim().is_empty() {
        return Ok(());
    }
    let conn = open_telemetry_at(path)?;
    let canon = canonical_dir(project_dir);
    let now = now_epoch_secs();
    let clear_err = if opted_in { "" } else { "" };
    conn.execute(
        "INSERT INTO sessions(session_id, harness, project_dir, opted_in, last_error, updated_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(session_id) DO UPDATE SET
            harness = CASE WHEN excluded.harness != '' THEN excluded.harness ELSE sessions.harness END,
            project_dir = CASE WHEN excluded.project_dir != '' THEN excluded.project_dir ELSE sessions.project_dir END,
            opted_in = excluded.opted_in,
            last_error = CASE WHEN excluded.opted_in = 1 THEN '' ELSE sessions.last_error END,
            updated_at = excluded.updated_at",
        params![session_id, harness, canon, opted_in as i64, clear_err, now],
    )?;
    Ok(())
}

pub fn set_session_opt_in(session_id: &str, harness: &str, project_dir: &str, opted_in: bool) {
    let _ = set_session_opt_in_at(&telemetry_db_path(), session_id, harness, project_dir, opted_in);
}

pub fn is_session_opted_in_at(
    path: &Path,
    session_id: &str,
    project_dir: &str,
    settings: &CodeGraphSettings,
) -> bool {
    if !settings.enabled {
        return false;
    }
    if session_id.trim().is_empty() {
        return true;
    }
    if let Ok(conn) = open_telemetry_at(path) {
        if let Ok(Some(opted)) = conn
            .query_row(
                "SELECT opted_in FROM sessions WHERE session_id = ?1",
                params![session_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()
        {
            return opted != 0;
        }
    }
    settings.is_project_auto_enabled(project_dir)
}

pub fn is_session_opted_in(
    session_id: &str,
    project_dir: &str,
    settings: &CodeGraphSettings,
) -> bool {
    is_session_opted_in_at(&telemetry_db_path(), session_id, project_dir, settings)
}

pub fn record_query_at(
    path: &Path,
    session_id: &str,
    harness: &str,
    project_dir: &str,
    returned_bytes: usize,
    avoided_bytes: usize,
    error: Option<&str>,
) -> rusqlite::Result<()> {
    let conn = open_telemetry_at(path)?;
    let canon = canonical_dir(project_dir);
    let now = now_epoch_secs();
    let returned_tokens = (returned_bytes / 4) as u64;
    let avoided_tokens = (avoided_bytes / 4) as u64;
    let saved_tokens = avoided_tokens.saturating_sub(returned_tokens);
    let raw_err = error.unwrap_or("");
    let err_str: String = if raw_err.is_empty() {
        String::new()
    } else {
        super::redact::sanitize_output(&super::redact::redact_tokens(raw_err))
            .chars()
            .take(512)
            .collect()
    };
    let ok_query = if error.is_none() { 1i64 } else { 0i64 };

    if !session_id.trim().is_empty() {
        conn.execute(
            "INSERT INTO sessions(
                session_id, harness, project_dir, opted_in,
                queries, tokens_saved, returned_tokens, avoided_tokens,
                last_query_at, last_error, updated_at
            ) VALUES(?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8, ?9, ?8)
            ON CONFLICT(session_id) DO UPDATE SET
                harness = CASE WHEN excluded.harness != '' THEN excluded.harness ELSE sessions.harness END,
                project_dir = CASE WHEN excluded.project_dir != '' THEN excluded.project_dir ELSE sessions.project_dir END,
                queries = sessions.queries + excluded.queries,
                tokens_saved = sessions.tokens_saved + excluded.tokens_saved,
                returned_tokens = sessions.returned_tokens + excluded.returned_tokens,
                avoided_tokens = sessions.avoided_tokens + excluded.avoided_tokens,
                last_query_at = excluded.last_query_at,
                last_error = excluded.last_error,
                updated_at = excluded.updated_at",
            params![
                session_id,
                harness,
                canon,
                ok_query,
                saved_tokens as i64,
                returned_tokens as i64,
                avoided_tokens as i64,
                now,
                err_str
            ],
        )?;
    }

    if !canon.is_empty() && error.is_none() {
        conn.execute(
            "INSERT INTO project_totals(
                project_dir, queries, tokens_saved, returned_tokens, avoided_tokens, last_query_at
            ) VALUES(?1, 1, ?2, ?3, ?4, ?5)
            ON CONFLICT(project_dir) DO UPDATE SET
                queries = project_totals.queries + 1,
                tokens_saved = project_totals.tokens_saved + excluded.tokens_saved,
                returned_tokens = project_totals.returned_tokens + excluded.returned_tokens,
                avoided_tokens = project_totals.avoided_tokens + excluded.avoided_tokens,
                last_query_at = excluded.last_query_at",
            params![
                canon,
                saved_tokens as i64,
                returned_tokens as i64,
                avoided_tokens as i64,
                now
            ],
        )?;
    }
    Ok(())
}

pub fn record_query(
    session_id: &str,
    harness: &str,
    project_dir: &str,
    returned_bytes: usize,
    avoided_bytes: usize,
    error: Option<&str>,
) {
    let _ = record_query_at(
        &telemetry_db_path(),
        session_id,
        harness,
        project_dir,
        returned_bytes,
        avoided_bytes,
        error,
    );
}

pub fn session_state_at(
    path: &Path,
    session_id: &str,
    project_dir: &str,
    settings: &CodeGraphSettings,
) -> SessionBadgeState {
    if !settings.enabled {
        return SessionBadgeState {
            color: BadgeColor::Red,
            opted_in: false,
            queries: 0,
            tokens_saved: 0,
            last_error: String::new(),
        };
    }
    let default_opt = settings.is_project_auto_enabled(project_dir);
    let row = open_telemetry_at(path).ok().and_then(|conn| {
        conn.query_row(
            "SELECT opted_in, queries, tokens_saved, last_error FROM sessions WHERE session_id = ?1",
            params![session_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)? != 0,
                    r.get::<_, i64>(1)?.max(0) as u64,
                    r.get::<_, i64>(2)?.max(0) as u64,
                    r.get::<_, String>(3)?,
                ))
            },
        )
        .optional()
        .ok()
        .flatten()
    });
    let (opted_in, queries, tokens_saved, last_error) = row.unwrap_or((default_opt, 0, 0, String::new()));
    let color = if !opted_in || !last_error.is_empty() {
        BadgeColor::Red
    } else if queries > 0 {
        BadgeColor::Green
    } else {
        BadgeColor::Yellow
    };
    SessionBadgeState {
        color,
        opted_in,
        queries,
        tokens_saved,
        last_error,
    }
}

pub fn session_state(
    session_id: &str,
    project_dir: &str,
    settings: &CodeGraphSettings,
) -> SessionBadgeState {
    session_state_at(&telemetry_db_path(), session_id, project_dir, settings)
}

pub fn all_project_stats() -> BTreeMap<String, ProjectStats> {
    let mut map = BTreeMap::new();
    let Some(conn) = open() else { return map };
    let Ok(mut stmt) = conn.prepare(
        "SELECT project_dir, queries, tokens_saved, returned_tokens, avoided_tokens, last_query_at
         FROM project_totals",
    ) else {
        return map;
    };
    if let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            ProjectStats {
                queries: r.get::<_, i64>(1)?.max(0) as u64,
                tokens_saved: r.get::<_, i64>(2)?.max(0) as u64,
                returned_tokens: r.get::<_, i64>(3)?.max(0) as u64,
                avoided_tokens: r.get::<_, i64>(4)?.max(0) as u64,
                last_query_at: r.get::<_, i64>(5)?,
            },
        ))
    }) {
        for item in rows.flatten() {
            map.insert(item.0, item.1);
        }
    }
    map
}

pub fn total_stats() -> ProjectStats {
    let mut tot = ProjectStats::default();
    for s in all_project_stats().values() {
        tot.queries += s.queries;
        tot.tokens_saved += s.tokens_saved;
        tot.returned_tokens += s.returned_tokens;
        tot.avoided_tokens += s.avoided_tokens;
        tot.last_query_at = tot.last_query_at.max(s.last_query_at);
    }
    tot
}

pub fn all_sessions_at(path: &Path) -> Vec<SessionStats> {
    let mut out = Vec::new();
    let Ok(conn) = open_telemetry_at(path) else {
        return out;
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT session_id, harness, project_dir, opted_in, queries, tokens_saved,
                returned_tokens, avoided_tokens, last_query_at, last_error, updated_at
         FROM sessions
         ORDER BY tokens_saved DESC, queries DESC, updated_at DESC
         LIMIT 50",
    ) else {
        return out;
    };
    if let Ok(rows) = stmt.query_map([], |r| {
        Ok(SessionStats {
            session_id: r.get(0)?,
            harness: r.get(1)?,
            project_dir: r.get(2)?,
            opted_in: r.get::<_, i64>(3)? != 0,
            queries: r.get::<_, i64>(4)?.max(0) as u64,
            tokens_saved: r.get::<_, i64>(5)?.max(0) as u64,
            returned_tokens: r.get::<_, i64>(6)?.max(0) as u64,
            avoided_tokens: r.get::<_, i64>(7)?.max(0) as u64,
            last_query_at: r.get(8)?,
            last_error: r.get(9)?,
            updated_at: r.get(10)?,
        })
    }) {
        out.extend(rows.flatten());
    }
    out
}

pub fn all_sessions() -> Vec<SessionStats> {
    all_sessions_at(&telemetry_db_path())
}

pub fn reduction_pct(saved: u64, avoided: u64) -> u64 {
    if avoided == 0 {
        0
    } else {
        ((saved * 100) / avoided).min(100)
    }
}

pub fn format_relative_time(epoch_secs: i64) -> String {
    format_relative_time_from(epoch_secs, now_epoch_secs())
}

pub fn format_relative_time_from(epoch_secs: i64, now_secs: i64) -> String {
    if epoch_secs <= 0 {
        return "never".to_string();
    }
    let diff = now_secs.saturating_sub(epoch_secs).max(0);
    if diff < 60 {
        "just now".to_string()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3600)
    } else {
        format!("{}d ago", diff / 86_400)
    }
}

pub fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_transitions_and_token_savings_accumulate() {
        let dir = std::env::temp_dir().join(format!("sd-cg-tel-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let tmp = dir.join("telemetry.sqlite");

        let mut settings = CodeGraphSettings::default();
        // Global OFF -> Red
        let st = session_state_at(&tmp, "s1", "/proj/a", &settings);
        assert_eq!(st.color, BadgeColor::Red);

        // Global ON, not opted in -> Red
        settings.enabled = true;
        ensure_session_at(&tmp, "s1", "claude", "/proj/a", false).unwrap();
        let st = session_state_at(&tmp, "s1", "/proj/a", &settings);
        assert_eq!(st.color, BadgeColor::Red);
        assert!(!is_session_opted_in_at(&tmp, "s1", "/proj/a", &settings));

        // Opted in, no queries yet -> Yellow
        set_session_opt_in_at(&tmp, "s1", "claude", "/proj/a", true).unwrap();
        let st = session_state_at(&tmp, "s1", "/proj/a", &settings);
        assert_eq!(st.color, BadgeColor::Yellow);
        assert!(is_session_opted_in_at(&tmp, "s1", "/proj/a", &settings));

        // First successful query -> Green + tokens saved
        record_query_at(&tmp, "s1", "claude", "/proj/a", 2000, 42000, None).unwrap();
        let st = session_state_at(&tmp, "s1", "/proj/a", &settings);
        assert_eq!(st.color, BadgeColor::Green);
        assert_eq!(st.queries, 1);
        assert_eq!(st.tokens_saved, 10_000);
        assert_eq!(format_tokens(st.tokens_saved), "10.0k");

        // Error -> Red
        record_query_at(&tmp, "s1", "claude", "/proj/a", 0, 0, Some("boom")).unwrap();
        let st = session_state_at(&tmp, "s1", "/proj/a", &settings);
        assert_eq!(st.color, BadgeColor::Red);

        // Re-toggle clears error -> Green (since queries > 0)
        set_session_opt_in_at(&tmp, "s1", "claude", "/proj/a", true).unwrap();
        let st = session_state_at(&tmp, "s1", "/proj/a", &settings);
        assert_eq!(st.color, BadgeColor::Green);

        // all_sessions returns recorded session stats
        let sessions = all_sessions_at(&tmp);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session_id, "s1");
        assert_eq!(sessions[0].tokens_saved, 10_000);
        assert_eq!(sessions[0].color(true), BadgeColor::Green);
        assert_eq!(sessions[0].color(false), BadgeColor::Red);

        assert_eq!(reduction_pct(0, 0), 0);
        assert_eq!(reduction_pct(8200, 9800), 83);
        assert_eq!(format_relative_time_from(0, 200_000), "never");
        assert_eq!(format_relative_time_from(200_000 - 30, 200_000), "just now");
        assert_eq!(format_relative_time_from(200_000 - 300, 200_000), "5m ago");
        assert_eq!(format_relative_time_from(200_000 - 7200, 200_000), "2h ago");
        assert_eq!(format_relative_time_from(200_000 - 172_800, 200_000), "2d ago");

        let _ = fs::remove_dir_all(&dir);
    }
}
