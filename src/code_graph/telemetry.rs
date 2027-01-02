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

#[derive(Clone, Debug, PartialEq)]
pub struct HarnessRate {
    pub harness: &'static str,
    pub label: &'static str,
    pub default_usd_per_1m: f64,
    pub reference_model: &'static str,
}

/// Default conservative input-token API pricing per 1M input tokens.
/// Users can override any harness rate (including $0 for local models) in Settings.
pub const DEFAULT_HARNESS_RATES: &[HarnessRate] = &[
    HarnessRate { harness: "claude", label: "Claude Code", default_usd_per_1m: 3.00, reference_model: "Claude Sonnet input" },
    HarnessRate { harness: "codex", label: "OpenAI Codex", default_usd_per_1m: 2.50, reference_model: "GPT / Codex input" },
    HarnessRate { harness: "antigravity", label: "Antigravity", default_usd_per_1m: 1.25, reference_model: "Gemini Pro input" },
    HarnessRate { harness: "opencode", label: "OpenCode", default_usd_per_1m: 0.00, reference_model: "Local / custom" },
    HarnessRate { harness: "grok", label: "Grok CLI", default_usd_per_1m: 3.00, reference_model: "Grok input" },
    HarnessRate { harness: "cursor", label: "Cursor", default_usd_per_1m: 3.00, reference_model: "Claude/GPT input" },
    HarnessRate { harness: "dsh", label: "DeepSeek", default_usd_per_1m: 0.28, reference_model: "DeepSeek input" },
    HarnessRate { harness: "kimi", label: "Kimi", default_usd_per_1m: 0.60, reference_model: "Kimi input" },
    HarnessRate { harness: "qwen", label: "Qwen", default_usd_per_1m: 0.00, reference_model: "Local / Qwen input" },
    HarnessRate { harness: "hermes", label: "Hermes", default_usd_per_1m: 0.00, reference_model: "Local / custom" },
    HarnessRate { harness: "copilot", label: "Copilot", default_usd_per_1m: 2.50, reference_model: "Copilot API equiv." },
    HarnessRate { harness: "mcp", label: "MCP Client", default_usd_per_1m: 2.50, reference_model: "Avg frontier input" },
    HarnessRate { harness: "cli", label: "CLI", default_usd_per_1m: 2.50, reference_model: "Avg frontier input" },
];

pub fn canonical_harness(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "" => "unknown".to_string(),
        "agy" => "antigravity".to_string(),
        other => other.to_string(),
    }
}

pub fn default_input_cost_per_million(harness: &str) -> f64 {
    let key = canonical_harness(harness);
    if key == "shell" {
        return 0.0;
    }
    DEFAULT_HARNESS_RATES
        .iter()
        .find(|r| r.harness == key)
        .map(|r| r.default_usd_per_1m)
        .unwrap_or(2.50)
}

pub fn effective_input_cost_per_million(harness: &str, cfg: &CodeGraphSettings) -> f64 {
    let key = canonical_harness(harness);
    if let Some(&override_val) = cfg.harness_input_cost_per_million.get(&key) {
        if override_val.is_finite() && (0.0..=1000.0).contains(&override_val) {
            return override_val;
        }
    }
    default_input_cost_per_million(&key)
}

pub fn estimate_cost_usd(tokens: u64, usd_per_million: f64) -> f64 {
    if tokens == 0 || !usd_per_million.is_finite() || usd_per_million <= 0.0 {
        return 0.0;
    }
    (tokens as f64 / 1_000_000.0) * usd_per_million
}

pub fn format_usd(usd: f64) -> String {
    if !usd.is_finite() || usd <= 0.0 {
        "$0.00".to_string()
    } else if usd < 0.01 {
        "<$0.01".to_string()
    } else if usd >= 1000.0 {
        format!("${usd:.0}")
    } else if usd >= 100.0 {
        format!("${usd:.1}")
    } else {
        format!("${usd:.2}")
    }
}

pub fn context_windows_saved(tokens_saved: u64) -> f64 {
    tokens_saved as f64 / 200_000.0
}

pub fn compression_ratio(avoided: u64, returned: u64) -> f64 {
    if avoided == 0 {
        0.0
    } else if returned == 0 {
        avoided as f64
    } else {
        avoided as f64 / returned as f64
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DailyPoint {
    pub day: String,
    pub queries: u64,
    pub errors: u64,
    pub tokens_saved: u64,
    pub returned_tokens: u64,
    pub avoided_tokens: u64,
    pub latency_ms_sum: u64,
    pub est_usd_saved: f64,
    pub by_harness: BTreeMap<String, u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HarnessStats {
    pub harness: String,
    pub queries: u64,
    pub errors: u64,
    pub tokens_saved: u64,
    pub returned_tokens: u64,
    pub avoided_tokens: u64,
    pub latency_ms_sum: u64,
    pub rate_usd_per_1m: f64,
    pub est_usd_saved: f64,
}

impl HarnessStats {
    pub fn avg_latency_ms(&self) -> Option<f64> {
        let total_calls = self.queries + self.errors;
        if total_calls == 0 || self.latency_ms_sum == 0 {
            None
        } else {
            Some(self.latency_ms_sum as f64 / total_calls as f64)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolStats {
    pub tool_name: String,
    pub queries: u64,
    pub errors: u64,
    pub tokens_saved: u64,
    pub returned_tokens: u64,
    pub avoided_tokens: u64,
    pub latency_ms_sum: u64,
}

impl ToolStats {
    pub fn avg_latency_ms(&self) -> Option<f64> {
        let total_calls = self.queries + self.errors;
        if total_calls == 0 || self.latency_ms_sum == 0 {
            None
        } else {
            Some(self.latency_ms_sum as f64 / total_calls as f64)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeriodProjectStats {
    pub project_dir: String,
    pub queries: u64,
    pub errors: u64,
    pub tokens_saved: u64,
    pub returned_tokens: u64,
    pub avoided_tokens: u64,
    pub est_usd_saved: f64,
    pub last_day: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnalyticsSnapshot {
    pub days_window: Option<usize>,
    pub total_queries: u64,
    pub total_errors: u64,
    pub total_tokens_saved: u64,
    pub total_returned_tokens: u64,
    pub total_avoided_tokens: u64,
    pub total_est_usd_saved: f64,
    pub avg_latency_ms: Option<f64>,
    pub prev_period_tokens_saved: Option<u64>,
    pub active_days: usize,
    pub peak_day: Option<(String, u64)>,
    pub daily: Vec<DailyPoint>,
    pub by_harness: Vec<HarnessStats>,
    pub by_tool: Vec<ToolStats>,
    pub by_project: Vec<PeriodProjectStats>,
}

/// Howard Hinnant's civil-from-days / days-from-civil algorithms (proleptic Gregorian).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + if m <= 2 { 1 } else { 0 }, m as u32, d as u32)
}

pub fn utc_day_from_epoch(epoch_secs: i64) -> String {
    let days = epoch_secs.div_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn local_day_from_epoch(epoch_secs: i64) -> String {
    let t = epoch_secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ptr = unsafe { libc::localtime_r(&t, &mut tm) };
    if ptr.is_null() {
        return utc_day_from_epoch(epoch_secs);
    }
    let y = tm.tm_year as i64 + 1900;
    let m = (tm.tm_mon + 1).clamp(1, 12) as u32;
    let d = tm.tm_mday.clamp(1, 31) as u32;
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn local_hour_from_epoch(epoch_secs: i64) -> u32 {
    let t = epoch_secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ptr = unsafe { libc::localtime_r(&t, &mut tm) };
    if ptr.is_null() {
        return (epoch_secs.rem_euclid(86_400) / 3600) as u32;
    }
    tm.tm_hour.clamp(0, 23) as u32
}

pub fn today_local_day() -> String {
    local_day_from_epoch(now_epoch_secs())
}

pub fn parse_day_to_ordinal(day: &str) -> Option<i64> {
    let mut parts = day.trim().split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let ord = days_from_civil(y, m, d);
    let (cy, cm, cd) = civil_from_days(ord);
    if cy == y && cm == m && cd == d {
        Some(ord)
    } else {
        None
    }
}

pub fn ordinal_to_day(ord: i64) -> String {
    let (y, m, d) = civil_from_days(ord);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn shift_day(day: &str, delta_days: i64) -> Option<String> {
    let ord = parse_day_to_ordinal(day)?;
    Some(ordinal_to_day(ord + delta_days))
}

pub fn day_range_ending(end_day: &str, count: usize) -> Vec<String> {
    if count == 0 {
        return Vec::new();
    }
    let Some(end_ord) = parse_day_to_ordinal(end_day) else {
        return vec![end_day.to_string()];
    };
    let start_ord = end_ord - (count as i64 - 1);
    (start_ord..=end_ord).map(ordinal_to_day).collect()
}

pub fn format_short_day(day: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = day.split('-');
    let _y = parts.next();
    let m: Option<usize> = parts.next().and_then(|v| v.parse().ok());
    let d: Option<u32> = parts.next().and_then(|v| v.parse().ok());
    match (m, d) {
        (Some(m), Some(d)) if (1..=12).contains(&m) => format!("{} {d}", MONTHS[m - 1]),
        _ => day.to_string(),
    }
}

pub fn telemetry_db_path() -> std::io::Result<PathBuf> {
    if let Some(dir) = std::env::var_os("SD_CODE_GRAPH_STATE_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Ok(dir.join("super-desktop/code-graph-telemetry.sqlite"));
    }
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home_dir().map(|h| h.join(".local/state")))
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "No user state directory")
        })?;
    Ok(base.join("super-desktop/code-graph-telemetry.sqlite"))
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
    let user_ver: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap_or(0);
    if user_ver >= 3 {
        return Ok(conn);
    }
    let _ = conn.pragma_update(None, "journal_mode", "WAL");
    let _ = conn.pragma_update(None, "synchronous", "NORMAL");
    if user_ver < 1 {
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
            );
            CREATE TABLE IF NOT EXISTS daily_stats (
                day TEXT NOT NULL,
                harness TEXT NOT NULL DEFAULT '',
                project_dir TEXT NOT NULL DEFAULT '',
                tool_name TEXT NOT NULL DEFAULT '',
                queries INTEGER NOT NULL DEFAULT 0,
                errors INTEGER NOT NULL DEFAULT 0,
                tokens_saved INTEGER NOT NULL DEFAULT 0,
                returned_tokens INTEGER NOT NULL DEFAULT 0,
                avoided_tokens INTEGER NOT NULL DEFAULT 0,
                latency_ms_sum INTEGER NOT NULL DEFAULT 0,
                latency_max_ms INTEGER NOT NULL DEFAULT 0,
                fast_queries INTEGER NOT NULL DEFAULT 0,
                cache_hits INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (day, harness, project_dir, tool_name)
            );
            CREATE INDEX IF NOT EXISTS idx_daily_stats_day ON daily_stats(day);
            CREATE TABLE IF NOT EXISTS hourly_stats (
                day TEXT NOT NULL,
                hour INTEGER NOT NULL,
                queries INTEGER NOT NULL DEFAULT 0,
                errors INTEGER NOT NULL DEFAULT 0,
                tokens_saved INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (day, hour)
            );
            CREATE INDEX IF NOT EXISTS idx_hourly_stats_day ON hourly_stats(day);
            CREATE TABLE IF NOT EXISTS telemetry_meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );",
        )?;
        backfill_daily_stats_once(&conn)?;
        backfill_hourly_stats_once(&conn)?;
    } else {
        if user_ver < 2 {
            migrate_v1_to_v2(&conn)?;
        }
        backfill_hourly_stats_once(&conn)?;
    }
    let _ = conn.pragma_update(None, "user_version", 3);
    Ok(conn)
}

fn migrate_v1_to_v2(conn: &Connection) -> rusqlite::Result<()> {
    let mut existing_cols = std::collections::HashSet::new();
    if let Ok(mut stmt) = conn.prepare("PRAGMA table_info(daily_stats)") {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) {
            existing_cols.extend(rows.flatten());
        }
    }
    for (col, ddl) in [
        ("latency_max_ms", "ALTER TABLE daily_stats ADD COLUMN latency_max_ms INTEGER NOT NULL DEFAULT 0"),
        ("fast_queries", "ALTER TABLE daily_stats ADD COLUMN fast_queries INTEGER NOT NULL DEFAULT 0"),
        ("cache_hits", "ALTER TABLE daily_stats ADD COLUMN cache_hits INTEGER NOT NULL DEFAULT 0"),
    ] {
        if !existing_cols.contains(col) {
            conn.execute(ddl, [])?;
        }
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS hourly_stats (
            day TEXT NOT NULL,
            hour INTEGER NOT NULL,
            queries INTEGER NOT NULL DEFAULT 0,
            errors INTEGER NOT NULL DEFAULT 0,
            tokens_saved INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (day, hour)
        );
        CREATE INDEX IF NOT EXISTS idx_hourly_stats_day ON hourly_stats(day);
        CREATE TABLE IF NOT EXISTS telemetry_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );",
    )?;
    Ok(())
}

fn backfill_hourly_stats_once(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS hourly_stats (
            day TEXT NOT NULL,
            hour INTEGER NOT NULL,
            queries INTEGER NOT NULL DEFAULT 0,
            errors INTEGER NOT NULL DEFAULT 0,
            tokens_saved INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (day, hour)
        );
        CREATE INDEX IF NOT EXISTS idx_hourly_stats_day ON hourly_stats(day);
        CREATE TABLE IF NOT EXISTS telemetry_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );",
    )?;
    let done: Option<String> = conn
        .query_row(
            "SELECT value FROM telemetry_meta WHERE key = 'hourly_backfilled_v1'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if done.is_some() {
        return Ok(());
    }
    let existing: i64 = conn
        .query_row("SELECT COUNT(*) FROM hourly_stats", [], |r| r.get(0))
        .unwrap_or(0);
    if existing == 0 {
        let mut rows_buf = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT queries, tokens_saved, last_query_at, updated_at
             FROM sessions
             WHERE queries > 0 AND (last_query_at > 0 OR updated_at > 0)",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?.max(0),
                    r.get::<_, i64>(1)?.max(0),
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            }) {
                rows_buf.extend(rows.flatten());
            }
        }
        for (q, saved, last_q, upd) in rows_buf {
            let ts = if last_q > 0 { last_q } else { upd };
            if ts <= 0 {
                continue;
            }
            let day = local_day_from_epoch(ts);
            let hour = local_hour_from_epoch(ts) as i64;
            conn.execute(
                "INSERT INTO hourly_stats(day, hour, queries, errors, tokens_saved)
                 VALUES(?1, ?2, ?3, 0, ?4)
                 ON CONFLICT(day, hour) DO UPDATE SET
                     queries = hourly_stats.queries + excluded.queries,
                     tokens_saved = hourly_stats.tokens_saved + excluded.tokens_saved",
                params![day, hour, q, saved],
            )?;
        }
    }
    conn.execute(
        "INSERT OR REPLACE INTO telemetry_meta(key, value) VALUES('hourly_backfilled_v1', '1')",
        [],
    )?;
    Ok(())
}

fn backfill_daily_stats_once(conn: &Connection) -> rusqlite::Result<()> {
    let done: Option<String> = conn
        .query_row(
            "SELECT value FROM telemetry_meta WHERE key = 'daily_backfilled_v1'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if done.is_some() {
        return Ok(());
    }
    let existing: i64 = conn
        .query_row("SELECT COUNT(*) FROM daily_stats", [], |r| r.get(0))
        .unwrap_or(0);
    if existing == 0 {
        let now = now_epoch_secs();
        let mut sess_rows = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT harness, project_dir, queries, tokens_saved, returned_tokens, avoided_tokens, last_query_at, updated_at
             FROM sessions
             WHERE queries > 0",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?.max(0),
                    r.get::<_, i64>(3)?.max(0),
                    r.get::<_, i64>(4)?.max(0),
                    r.get::<_, i64>(5)?.max(0),
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                ))
            }) {
                sess_rows.extend(rows.flatten());
            }
        }
        let mut by_project_seen: BTreeMap<String, (i64, i64, i64, i64)> = BTreeMap::new();
        for (harness, project_dir, q, saved, ret, avoided, last_q, upd) in sess_rows {
            let ts = if last_q > 0 {
                last_q
            } else if upd > 0 {
                upd
            } else {
                now
            };
            let day = local_day_from_epoch(ts);
            let h = canonical_harness(&harness);
            let canon = canonical_dir(&project_dir);
            conn.execute(
                "INSERT INTO daily_stats(
                    day, harness, project_dir, tool_name,
                    queries, errors, tokens_saved, returned_tokens, avoided_tokens, latency_ms_sum
                ) VALUES(?1, ?2, ?3, 'legacy', ?4, 0, ?5, ?6, ?7, 0)
                ON CONFLICT(day, harness, project_dir, tool_name) DO UPDATE SET
                    queries = daily_stats.queries + excluded.queries,
                    tokens_saved = daily_stats.tokens_saved + excluded.tokens_saved,
                    returned_tokens = daily_stats.returned_tokens + excluded.returned_tokens,
                    avoided_tokens = daily_stats.avoided_tokens + excluded.avoided_tokens",
                params![day, h, canon, q, saved, ret, avoided],
            )?;
            let entry = by_project_seen.entry(canon).or_insert((0, 0, 0, 0));
            entry.0 += q;
            entry.1 += saved;
            entry.2 += ret;
            entry.3 += avoided;
        }
        let mut proj_rows = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT project_dir, queries, tokens_saved, returned_tokens, avoided_tokens, last_query_at
             FROM project_totals
             WHERE queries > 0",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?.max(0),
                    r.get::<_, i64>(2)?.max(0),
                    r.get::<_, i64>(3)?.max(0),
                    r.get::<_, i64>(4)?.max(0),
                    r.get::<_, i64>(5)?,
                ))
            }) {
                proj_rows.extend(rows.flatten());
            }
        }
        for (project_dir, q, saved, ret, avoided, last_q) in proj_rows {
            let canon = canonical_dir(&project_dir);
            let seen = by_project_seen.get(&canon).copied().unwrap_or((0, 0, 0, 0));
            let rem_q = (q - seen.0).max(0);
            let rem_saved = (saved - seen.1).max(0);
            let rem_ret = (ret - seen.2).max(0);
            let rem_avoided = (avoided - seen.3).max(0);
            if rem_q > 0 || rem_saved > 0 {
                let ts = if last_q > 0 { last_q } else { now };
                let day = local_day_from_epoch(ts);
                conn.execute(
                    "INSERT INTO daily_stats(
                        day, harness, project_dir, tool_name,
                        queries, errors, tokens_saved, returned_tokens, avoided_tokens, latency_ms_sum
                    ) VALUES(?1, 'cli', ?2, 'legacy', ?3, 0, ?4, ?5, ?6, 0)
                    ON CONFLICT(day, harness, project_dir, tool_name) DO UPDATE SET
                        queries = daily_stats.queries + excluded.queries,
                        tokens_saved = daily_stats.tokens_saved + excluded.tokens_saved,
                        returned_tokens = daily_stats.returned_tokens + excluded.returned_tokens,
                        avoided_tokens = daily_stats.avoided_tokens + excluded.avoided_tokens",
                    params![day, canon, rem_q, rem_saved, rem_ret, rem_avoided],
                )?;
            }
        }
    }
    conn.execute(
        "INSERT OR REPLACE INTO telemetry_meta(key, value) VALUES('daily_backfilled_v1', '1')",
        [],
    )?;
    Ok(())
}

pub fn open_readonly_or_init() -> Option<Connection> {
    open()
}

fn open() -> Option<Connection> {
    open_telemetry_at(&telemetry_db_path().ok()?).ok()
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
    if let Ok(path) = telemetry_db_path() {
        let _ = ensure_session_at(&path, session_id, harness, project_dir, default_opt_in);
    }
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
    conn.execute(
        "INSERT INTO sessions(session_id, harness, project_dir, opted_in, last_error, updated_at)
         VALUES(?1, ?2, ?3, ?4, '', ?5)
         ON CONFLICT(session_id) DO UPDATE SET
            harness = CASE WHEN excluded.harness != '' THEN excluded.harness ELSE sessions.harness END,
            project_dir = CASE WHEN excluded.project_dir != '' THEN excluded.project_dir ELSE sessions.project_dir END,
            opted_in = excluded.opted_in,
            last_error = CASE WHEN excluded.opted_in = 1 THEN '' ELSE sessions.last_error END,
            updated_at = excluded.updated_at",
        params![session_id, harness, canon, opted_in as i64, now],
    )?;
    Ok(())
}

pub fn set_session_opt_in(session_id: &str, harness: &str, project_dir: &str, opted_in: bool) {
    if let Ok(path) = telemetry_db_path() {
        let _ = set_session_opt_in_at(&path, session_id, harness, project_dir, opted_in);
    }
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
    let Ok(path) = telemetry_db_path() else {
        return settings.is_project_auto_enabled(project_dir);
    };
    is_session_opted_in_at(&path, session_id, project_dir, settings)
}

#[allow(clippy::too_many_arguments)]
pub fn record_query_with_meta_at(
    path: &Path,
    session_id: &str,
    harness: &str,
    project_dir: &str,
    tool_name: &str,
    returned_bytes: usize,
    avoided_bytes: usize,
    latency_ms: u64,
    cache_hits: u64,
    error: Option<&str>,
    now_secs: i64,
) -> rusqlite::Result<()> {
    let conn = open_telemetry_at(path)?;
    let canon = canonical_dir(project_dir);
    let now = now_secs;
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
    let err_inc = if error.is_some() { 1i64 } else { 0i64 };
    let fast_inc = if error.is_none() && latency_ms < 50 { 1i64 } else { 0i64 };
    let clamped_lat = latency_ms.min(i64::MAX as u64) as i64;
    let clamped_hits = cache_hits.min(i64::MAX as u64) as i64;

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

    let day = local_day_from_epoch(now);
    let hour = local_hour_from_epoch(now) as i64;
    let h = canonical_harness(harness);
    let tool = tool_name.trim();
    conn.execute(
        "INSERT INTO daily_stats(
            day, harness, project_dir, tool_name,
            queries, errors, tokens_saved, returned_tokens, avoided_tokens,
            latency_ms_sum, latency_max_ms, fast_queries, cache_hits
        ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
        ON CONFLICT(day, harness, project_dir, tool_name) DO UPDATE SET
            queries = daily_stats.queries + excluded.queries,
            errors = daily_stats.errors + excluded.errors,
            tokens_saved = daily_stats.tokens_saved + excluded.tokens_saved,
            returned_tokens = daily_stats.returned_tokens + excluded.returned_tokens,
            avoided_tokens = daily_stats.avoided_tokens + excluded.avoided_tokens,
            latency_ms_sum = daily_stats.latency_ms_sum + excluded.latency_ms_sum,
            latency_max_ms = MAX(daily_stats.latency_max_ms, excluded.latency_max_ms),
            fast_queries = daily_stats.fast_queries + excluded.fast_queries,
            cache_hits = daily_stats.cache_hits + excluded.cache_hits",
        params![
            day,
            h,
            canon,
            tool,
            ok_query,
            err_inc,
            saved_tokens as i64,
            returned_tokens as i64,
            avoided_tokens as i64,
            clamped_lat,
            clamped_lat,
            fast_inc,
            clamped_hits
        ],
    )?;

    conn.execute(
        "INSERT INTO hourly_stats(day, hour, queries, errors, tokens_saved)
         VALUES(?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(day, hour) DO UPDATE SET
             queries = hourly_stats.queries + excluded.queries,
             errors = hourly_stats.errors + excluded.errors,
             tokens_saved = hourly_stats.tokens_saved + excluded.tokens_saved",
        params![day, hour, ok_query, err_inc, saved_tokens as i64],
    )?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn record_query_with_meta(
    session_id: &str,
    harness: &str,
    project_dir: &str,
    tool_name: &str,
    returned_bytes: usize,
    avoided_bytes: usize,
    latency_ms: u64,
    cache_hits: u64,
    error: Option<&str>,
) {
    if let Ok(path) = telemetry_db_path() {
        let _ = record_query_with_meta_at(
            &path,
            session_id,
            harness,
            project_dir,
            tool_name,
            returned_bytes,
            avoided_bytes,
            latency_ms,
            cache_hits,
            error,
            now_epoch_secs(),
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub fn record_query_detailed_at(
    path: &Path,
    session_id: &str,
    harness: &str,
    project_dir: &str,
    tool_name: &str,
    returned_bytes: usize,
    avoided_bytes: usize,
    latency_ms: u64,
    error: Option<&str>,
    now_secs: i64,
) -> rusqlite::Result<()> {
    record_query_with_meta_at(
        path,
        session_id,
        harness,
        project_dir,
        tool_name,
        returned_bytes,
        avoided_bytes,
        latency_ms,
        0,
        error,
        now_secs,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn record_query_detailed(
    session_id: &str,
    harness: &str,
    project_dir: &str,
    tool_name: &str,
    returned_bytes: usize,
    avoided_bytes: usize,
    latency_ms: u64,
    error: Option<&str>,
) {
    if let Ok(path) = telemetry_db_path() {
        let _ = record_query_detailed_at(
            &path,
            session_id,
            harness,
            project_dir,
            tool_name,
            returned_bytes,
            avoided_bytes,
            latency_ms,
            error,
            now_epoch_secs(),
        );
    }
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
    record_query_detailed_at(
        path,
        session_id,
        harness,
        project_dir,
        "",
        returned_bytes,
        avoided_bytes,
        0,
        error,
        now_epoch_secs(),
    )
}

pub fn record_query(
    session_id: &str,
    harness: &str,
    project_dir: &str,
    returned_bytes: usize,
    avoided_bytes: usize,
    error: Option<&str>,
) {
    if let Ok(path) = telemetry_db_path() {
        let _ = record_query_at(
            &path,
            session_id,
            harness,
            project_dir,
            returned_bytes,
            avoided_bytes,
            error,
        );
    }
}

pub fn session_state_on_conn(
    conn: Option<&Connection>,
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
    let row = conn.and_then(|c| {
        c.query_row(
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

pub fn session_state_at(
    path: &Path,
    session_id: &str,
    project_dir: &str,
    settings: &CodeGraphSettings,
) -> SessionBadgeState {
    if !settings.enabled {
        return session_state_on_conn(None, session_id, project_dir, settings);
    }
    let conn = open_telemetry_at(path).ok();
    session_state_on_conn(conn.as_ref(), session_id, project_dir, settings)
}

pub fn session_state(
    session_id: &str,
    project_dir: &str,
    settings: &CodeGraphSettings,
) -> SessionBadgeState {
    match telemetry_db_path() {
        Ok(path) => session_state_at(&path, session_id, project_dir, settings),
        Err(_) => session_state_on_conn(None, session_id, project_dir, settings),
    }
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
    match telemetry_db_path() {
        Ok(path) => all_sessions_at(&path),
        Err(_) => Vec::new(),
    }
}

pub fn reduction_pct(saved: u64, avoided: u64) -> u64 {
    (saved * 100)
        .checked_div(avoided)
        .map(|p| p.min(100))
        .unwrap_or(0)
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

pub fn analytics_snapshot_at(
    path: &Path,
    cfg: &CodeGraphSettings,
    days_window: Option<usize>,
    today_day: &str,
) -> AnalyticsSnapshot {
    let mut snap = AnalyticsSnapshot {
        days_window,
        ..Default::default()
    };
    let start_day = days_window.and_then(|n| shift_day(today_day, -(n.saturating_sub(1) as i64)));
    let prev_range = days_window.and_then(|n| {
        let end_prev = shift_day(today_day, -(n as i64))?;
        let start_prev = shift_day(&end_prev, -(n.saturating_sub(1) as i64))?;
        Some((start_prev, end_prev))
    });

    let mut daily_map: BTreeMap<String, DailyPoint> = BTreeMap::new();
    let mut harness_map: BTreeMap<String, HarnessStats> = BTreeMap::new();
    let mut tool_map: BTreeMap<String, ToolStats> = BTreeMap::new();
    let mut project_map: BTreeMap<String, PeriodProjectStats> = BTreeMap::new();
    let mut total_latency_ms = 0u64;
    let mut latency_calls = 0u64;
    let mut min_seen_day: Option<String> = None;

    if let Ok(conn) = open_telemetry_at(path) {
        if let (Some(ref p_start), Some(ref p_end)) = (&prev_range.as_ref().map(|r| r.0.clone()), &prev_range.as_ref().map(|r| r.1.clone())) {
            if let Ok((pq, ps)) = conn.query_row(
                "SELECT COALESCE(SUM(queries), 0), COALESCE(SUM(tokens_saved), 0)
                 FROM daily_stats
                 WHERE day >= ?1 AND day <= ?2",
                params![p_start, p_end],
                |r| Ok((r.get::<_, i64>(0)?.max(0) as u64, r.get::<_, i64>(1)?.max(0) as u64)),
            ) {
                if pq > 0 {
                    snap.prev_period_tokens_saved = Some(ps);
                }
            }
        }

        let sql = if start_day.is_some() {
            "SELECT day, harness, project_dir, tool_name, queries, errors, tokens_saved, returned_tokens, avoided_tokens, latency_ms_sum
             FROM daily_stats
             WHERE day >= ?1 AND day <= ?2
             ORDER BY day ASC"
        } else {
            "SELECT day, harness, project_dir, tool_name, queries, errors, tokens_saved, returned_tokens, avoided_tokens, latency_ms_sum
             FROM daily_stats
             ORDER BY day ASC"
        };

        if let Ok(mut stmt) = conn.prepare(sql) {
            let mut collect = |day: String,
                               harness: String,
                               project_dir: String,
                               tool_name: String,
                               queries: u64,
                               errors: u64,
                               saved: u64,
                               ret: u64,
                               avoided: u64,
                               lat: u64| {
                if min_seen_day.as_deref().is_none_or(|m| day.as_str() < m) {
                    min_seen_day = Some(day.clone());
                }
                let h = canonical_harness(&harness);
                let rate = effective_input_cost_per_million(&h, cfg);
                let usd = estimate_cost_usd(saved, rate);

                snap.total_queries += queries;
                snap.total_errors += errors;
                snap.total_tokens_saved += saved;
                snap.total_returned_tokens += ret;
                snap.total_avoided_tokens += avoided;
                snap.total_est_usd_saved += usd;
                if lat > 0 {
                    total_latency_ms += lat;
                    latency_calls += queries + errors;
                }

                let dp = daily_map.entry(day.clone()).or_insert_with(|| DailyPoint {
                    day: day.clone(),
                    ..Default::default()
                });
                dp.queries += queries;
                dp.errors += errors;
                dp.tokens_saved += saved;
                dp.returned_tokens += ret;
                dp.avoided_tokens += avoided;
                dp.latency_ms_sum += lat;
                dp.est_usd_saved += usd;
                if saved > 0 {
                    *dp.by_harness.entry(h.clone()).or_insert(0) += saved;
                }

                let hs = harness_map.entry(h.clone()).or_insert_with(|| HarnessStats {
                    harness: h.clone(),
                    rate_usd_per_1m: rate,
                    ..Default::default()
                });
                hs.queries += queries;
                hs.errors += errors;
                hs.tokens_saved += saved;
                hs.returned_tokens += ret;
                hs.avoided_tokens += avoided;
                hs.latency_ms_sum += lat;
                hs.est_usd_saved += usd;

                let tkey = if tool_name.trim().is_empty() {
                    "legacy".to_string()
                } else {
                    tool_name.trim().to_string()
                };
                let ts = tool_map.entry(tkey.clone()).or_insert_with(|| ToolStats {
                    tool_name: tkey,
                    ..Default::default()
                });
                ts.queries += queries;
                ts.errors += errors;
                ts.tokens_saved += saved;
                ts.returned_tokens += ret;
                ts.avoided_tokens += avoided;
                ts.latency_ms_sum += lat;

                if !project_dir.trim().is_empty() {
                    let ps = project_map
                        .entry(project_dir.clone())
                        .or_insert_with(|| PeriodProjectStats {
                            project_dir,
                            ..Default::default()
                        });
                    ps.queries += queries;
                    ps.errors += errors;
                    ps.tokens_saved += saved;
                    ps.returned_tokens += ret;
                    ps.avoided_tokens += avoided;
                    ps.est_usd_saved += usd;
                    if day > ps.last_day {
                        ps.last_day = day;
                    }
                }
            };

            let row_fn = |r: &rusqlite::Row<'_>| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?.max(0) as u64,
                    r.get::<_, i64>(5)?.max(0) as u64,
                    r.get::<_, i64>(6)?.max(0) as u64,
                    r.get::<_, i64>(7)?.max(0) as u64,
                    r.get::<_, i64>(8)?.max(0) as u64,
                    r.get::<_, i64>(9)?.max(0) as u64,
                ))
            };
            if let Some(ref sd) = start_day {
                if let Ok(rows) = stmt.query_map(params![sd, today_day], row_fn) {
                    for row in rows.flatten() {
                        collect(row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7, row.8, row.9);
                    }
                }
            } else if let Ok(rows) = stmt.query_map([], row_fn) {
                for row in rows.flatten() {
                    collect(row.0, row.1, row.2, row.3, row.4, row.5, row.6, row.7, row.8, row.9);
                }
            }
        }
    }

    if latency_calls > 0 && total_latency_ms > 0 {
        snap.avg_latency_ms = Some(total_latency_ms as f64 / latency_calls as f64);
    }

    let axis_days = if let Some(n) = days_window {
        day_range_ending(today_day, n)
    } else if let Some(min_day) = min_seen_day {
        let min_ord = parse_day_to_ordinal(&min_day).unwrap_or(0);
        let today_ord = parse_day_to_ordinal(today_day).unwrap_or(min_ord);
        let span = (today_ord - min_ord + 1).clamp(7, 90) as usize;
        day_range_ending(today_day, span)
    } else {
        day_range_ending(today_day, 14)
    };

    for d in axis_days {
        let pt = daily_map.remove(&d).unwrap_or_else(|| DailyPoint {
            day: d.clone(),
            ..Default::default()
        });
        if pt.queries > 0 || pt.tokens_saved > 0 {
            snap.active_days += 1;
            if snap
                .peak_day
                .as_ref()
                .is_none_or(|(_, best)| pt.tokens_saved > *best)
            {
                snap.peak_day = Some((pt.day.clone(), pt.tokens_saved));
            }
        }
        snap.daily.push(pt);
    }

    let mut harnesses: Vec<HarnessStats> = harness_map.into_values().collect();
    harnesses.sort_by(|a, b| {
        b.tokens_saved
            .cmp(&a.tokens_saved)
            .then_with(|| b.queries.cmp(&a.queries))
            .then_with(|| a.harness.cmp(&b.harness))
    });
    snap.by_harness = harnesses;

    let mut tools: Vec<ToolStats> = tool_map.into_values().collect();
    tools.sort_by(|a, b| {
        b.tokens_saved
            .cmp(&a.tokens_saved)
            .then_with(|| b.queries.cmp(&a.queries))
            .then_with(|| a.tool_name.cmp(&b.tool_name))
    });
    snap.by_tool = tools;

    let mut projects: Vec<PeriodProjectStats> = project_map.into_values().collect();
    projects.sort_by(|a, b| {
        b.tokens_saved
            .cmp(&a.tokens_saved)
            .then_with(|| b.queries.cmp(&a.queries))
            .then_with(|| a.project_dir.cmp(&b.project_dir))
    });
    snap.by_project = projects;

    snap
}

pub fn analytics_snapshot(cfg: &CodeGraphSettings, days_window: Option<usize>) -> AnalyticsSnapshot {
    let today = today_local_day();
    match telemetry_db_path() {
        Ok(path) => analytics_snapshot_at(&path, cfg, days_window, &today),
        Err(_) => AnalyticsSnapshot {
            days_window,
            ..Default::default()
        },
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowRollup {
    pub queries: u64,
    pub errors: u64,
    pub tokens_saved: u64,
    pub returned_tokens: u64,
    pub avoided_tokens: u64,
    pub reduction_pct: u64,
    pub est_usd_saved: f64,
    pub compression_ratio: f64,
    pub context_windows_saved: f64,
    pub avg_latency_ms: Option<f64>,
    pub max_latency_ms: u64,
    pub fast_queries: u64,
    pub fast_pct: u64,
    pub cache_hits: u64,
    pub active_days: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowsComparison {
    pub today: WindowRollup,
    pub days_7: WindowRollup,
    pub days_30: WindowRollup,
    pub all_time: WindowRollup,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreakSummary {
    pub current_days: usize,
    pub longest_days: usize,
    pub total_active_days: usize,
    pub active_today: bool,
    pub first_active_day: Option<String>,
    pub last_active_day: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeakDayInfo {
    pub day: String,
    pub short_day: String,
    pub queries: u64,
    pub tokens_saved: u64,
    pub est_usd_saved: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PeriodComparison {
    pub prev_queries: u64,
    pub prev_tokens_saved: u64,
    pub prev_est_usd_saved: f64,
    pub tokens_delta_pct: Option<i64>,
    pub queries_delta_pct: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HourlyBucket {
    pub hour: u32,
    pub queries: u64,
    pub errors: u64,
    pub tokens_saved: u64,
    pub today_queries: u64,
    pub today_tokens_saved: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RollupExtras {
    pub latency_ms_sum: u64,
    pub latency_calls: u64,
    pub max_latency_ms: u64,
    pub fast_queries: u64,
    pub cache_hits: u64,
}

impl RollupExtras {
    pub fn avg_latency_ms(&self) -> Option<f64> {
        if self.latency_calls == 0 || self.latency_ms_sum == 0 {
            None
        } else {
            Some(self.latency_ms_sum as f64 / self.latency_calls as f64)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtensionCount {
    pub ext: String,
    pub files: u64,
    pub lines: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SymbolKindCount {
    pub kind: String,
    pub count: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoGraphInfo {
    pub project_dir: String,
    pub git_root: String,
    pub auto_enabled: bool,
    pub indexed: bool,
    pub files: u64,
    pub lines: u64,
    pub source_bytes: u64,
    pub symbols: u64,
    pub edges: u64,
    pub index_db_bytes: u64,
    pub top_extensions: Vec<ExtensionCount>,
    pub top_symbol_kinds: Vec<SymbolKindCount>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GraphInventory {
    pub tracked_repos: usize,
    pub indexed_repos: usize,
    pub auto_enabled_repos: usize,
    pub total_files: u64,
    pub total_lines: u64,
    pub total_source_bytes: u64,
    pub total_symbols: u64,
    pub total_edges: u64,
    pub total_index_bytes: u64,
    pub by_extension: Vec<ExtensionCount>,
    pub by_symbol_kind: Vec<SymbolKindCount>,
    pub by_repo: BTreeMap<String, RepoGraphInfo>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtendedAnalytics {
    pub window: WindowRollup,
    pub windows: WindowsComparison,
    pub streaks: StreakSummary,
    pub window_peak: Option<PeakDayInfo>,
    pub all_time_peak: Option<PeakDayInfo>,
    pub prev_period: Option<PeriodComparison>,
    pub hourly: Vec<HourlyBucket>,
    pub daily_extras: BTreeMap<String, RollupExtras>,
    pub harness_extras: BTreeMap<String, RollupExtras>,
    pub tool_extras: BTreeMap<String, RollupExtras>,
    pub project_extras: BTreeMap<String, RollupExtras>,
    pub graph_inventory: GraphInventory,
}

fn is_safe_tag(raw: &str, max_len: usize) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= max_len
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'.' | b'#')
        })
}

fn delta_pct(curr: u64, prev: u64) -> Option<i64> {
    if prev == 0 {
        None
    } else {
        let diff = curr as i128 - prev as i128;
        let pct = (diff * 100) / (prev as i128);
        Some(pct.clamp(-9999, 99_999) as i64)
    }
}

#[derive(Clone, Default)]
struct RawRollup {
    queries: u64,
    errors: u64,
    tokens_saved: u64,
    returned_tokens: u64,
    avoided_tokens: u64,
    est_usd_saved: f64,
    latency_ms_sum: u64,
    latency_calls: u64,
    max_latency_ms: u64,
    fast_queries: u64,
    cache_hits: u64,
    active_days_set: std::collections::BTreeSet<String>,
}

impl RawRollup {
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        day: &str,
        queries: u64,
        errors: u64,
        saved: u64,
        ret: u64,
        avoided: u64,
        usd: f64,
        lat_sum: u64,
        lat_max: u64,
        fast_q: u64,
        hits: u64,
    ) {
        self.queries += queries;
        self.errors += errors;
        self.tokens_saved += saved;
        self.returned_tokens += ret;
        self.avoided_tokens += avoided;
        self.est_usd_saved += usd;
        if lat_sum > 0 {
            self.latency_ms_sum += lat_sum;
            self.latency_calls += queries + errors;
        }
        self.max_latency_ms = self.max_latency_ms.max(lat_max);
        self.fast_queries += fast_q;
        self.cache_hits += hits;
        if queries > 0 || saved > 0 {
            self.active_days_set.insert(day.to_string());
        }
    }

    fn finish(&self) -> WindowRollup {
        let avg_latency_ms = if self.latency_calls == 0 || self.latency_ms_sum == 0 {
            None
        } else {
            Some(self.latency_ms_sum as f64 / self.latency_calls as f64)
        };
        let fast_pct = (self.fast_queries * 100)
            .checked_div(self.queries)
            .map(|p| p.min(100))
            .unwrap_or(0);
        WindowRollup {
            queries: self.queries,
            errors: self.errors,
            tokens_saved: self.tokens_saved,
            returned_tokens: self.returned_tokens,
            avoided_tokens: self.avoided_tokens,
            reduction_pct: reduction_pct(self.tokens_saved, self.avoided_tokens),
            est_usd_saved: self.est_usd_saved,
            compression_ratio: compression_ratio(self.avoided_tokens, self.returned_tokens),
            context_windows_saved: context_windows_saved(self.tokens_saved),
            avg_latency_ms,
            max_latency_ms: self.max_latency_ms,
            fast_queries: self.fast_queries,
            fast_pct,
            cache_hits: self.cache_hits,
            active_days: self.active_days_set.len(),
        }
    }
}

/// Strictly read-only inspection of an existing `<git_root>/.codegraphtool/index.sqlite`.
/// Never creates files or directories, rejects symlinks and foreign-UID files, and reads
/// only structural numeric aggregates (files, lines, symbols, edges, extensions, kinds).
pub fn inspect_repo_graph_readonly(project_dir: &str, auto_enabled: bool) -> RepoGraphInfo {
    use std::os::unix::fs::MetadataExt;
    let canon = canonical_dir(project_dir);
    let p = Path::new(if canon.is_empty() { project_dir } else { &canon });
    let git_root = if p.is_absolute() && p.is_dir() {
        super::workspaces::find_git_root(p)
    } else {
        p.to_path_buf()
    };
    let mut info = RepoGraphInfo {
        project_dir: if canon.is_empty() {
            project_dir.to_string()
        } else {
            canon
        },
        git_root: git_root.to_string_lossy().into_owned(),
        auto_enabled,
        ..Default::default()
    };
    let cg_dir = git_root.join(".codegraphtool");
    let db_path = cg_dir.join("index.sqlite");
    let my_uid = unsafe { libc::getuid() };
    let Ok(dir_meta) = fs::symlink_metadata(&cg_dir) else {
        return info;
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() || dir_meta.uid() != my_uid {
        return info;
    }
    let Ok(db_meta) = fs::symlink_metadata(&db_path) else {
        return info;
    };
    if db_meta.file_type().is_symlink() || !db_meta.is_file() || db_meta.uid() != my_uid {
        return info;
    }
    let mut db_bytes = db_meta.len();
    let wal_path = cg_dir.join("index.sqlite-wal");
    if let Ok(wal_meta) = fs::symlink_metadata(&wal_path) {
        if !wal_meta.file_type().is_symlink() && wal_meta.is_file() && wal_meta.uid() == my_uid {
            db_bytes = db_bytes.saturating_add(wal_meta.len());
        }
    }
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(&db_path, flags) else {
        return info;
    };
    let _ = conn.busy_timeout(Duration::from_millis(200));

    let Ok((files, lines, source_bytes)) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(line_count), 0), COALESCE(SUM(size), 0) FROM files",
        [],
        |r| {
            Ok((
                r.get::<_, i64>(0)?.max(0) as u64,
                r.get::<_, i64>(1)?.max(0) as u64,
                r.get::<_, i64>(2)?.max(0) as u64,
            ))
        },
    ) else {
        return info;
    };
    let symbols: u64 = conn
        .query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get::<_, i64>(0))
        .map(|v| v.max(0) as u64)
        .unwrap_or(0);
    let edges: u64 = conn
        .query_row("SELECT COUNT(*) FROM edges", [], |r| r.get::<_, i64>(0))
        .map(|v| v.max(0) as u64)
        .unwrap_or(0);

    let mut top_extensions = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT LOWER(TRIM(ext)), COUNT(*), COALESCE(SUM(line_count), 0)
         FROM files
         WHERE TRIM(ext) != ''
         GROUP BY LOWER(TRIM(ext))
         ORDER BY COALESCE(SUM(line_count), 0) DESC, COUNT(*) DESC
         LIMIT 32",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?.max(0) as u64,
                r.get::<_, i64>(2)?.max(0) as u64,
            ))
        }) {
            for (ext, f_cnt, l_cnt) in rows.flatten() {
                let clean = ext.trim_start_matches('.').to_string();
                if is_safe_tag(&clean, 16) {
                    top_extensions.push(ExtensionCount {
                        ext: clean,
                        files: f_cnt,
                        lines: l_cnt,
                    });
                }
            }
        }
    }

    let mut top_symbol_kinds = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT LOWER(TRIM(kind)), COUNT(*)
         FROM symbols
         WHERE TRIM(kind) != ''
         GROUP BY LOWER(TRIM(kind))
         ORDER BY COUNT(*) DESC, LOWER(TRIM(kind)) ASC
         LIMIT 24",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u64))
        }) {
            for (kind, cnt) in rows.flatten() {
                if is_safe_tag(&kind, 24) {
                    top_symbol_kinds.push(SymbolKindCount { kind, count: cnt });
                }
            }
        }
    }

    info.indexed = true;
    info.files = files;
    info.lines = lines;
    info.source_bytes = source_bytes;
    info.symbols = symbols;
    info.edges = edges;
    info.index_db_bytes = db_bytes;
    info.top_extensions = top_extensions;
    info.top_symbol_kinds = top_symbol_kinds;
    info
}

pub fn build_graph_inventory(cfg: &CodeGraphSettings, extra_dirs: &[String]) -> GraphInventory {
    let mut candidate_dirs = std::collections::BTreeSet::new();
    let mut auto_on_count = 0usize;
    for (dir, &enabled) in &cfg.auto_projects {
        if enabled {
            auto_on_count += 1;
        }
        let c = canonical_dir(dir);
        if !c.is_empty() {
            candidate_dirs.insert(c);
        }
    }
    for dir in extra_dirs {
        let c = canonical_dir(dir);
        if !c.is_empty() {
            candidate_dirs.insert(c);
        }
    }

    let mut inv = GraphInventory {
        tracked_repos: candidate_dirs.len(),
        auto_enabled_repos: auto_on_count,
        ..Default::default()
    };
    let mut seen_git_roots = std::collections::BTreeSet::new();
    let mut ext_totals: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut kind_totals: BTreeMap<String, u64> = BTreeMap::new();

    for dir in candidate_dirs {
        let auto_on = cfg.is_project_auto_enabled(&dir);
        let info = inspect_repo_graph_readonly(&dir, auto_on);
        if info.indexed && seen_git_roots.insert(info.git_root.clone()) {
            inv.indexed_repos += 1;
            inv.total_files += info.files;
            inv.total_lines += info.lines;
            inv.total_source_bytes += info.source_bytes;
            inv.total_symbols += info.symbols;
            inv.total_edges += info.edges;
            inv.total_index_bytes += info.index_db_bytes;
            for ec in &info.top_extensions {
                let entry = ext_totals.entry(ec.ext.clone()).or_insert((0, 0));
                entry.0 += ec.files;
                entry.1 += ec.lines;
            }
            for kc in &info.top_symbol_kinds {
                *kind_totals.entry(kc.kind.clone()).or_insert(0) += kc.count;
            }
        }
        inv.by_repo.insert(dir, info);
    }

    let mut exts: Vec<ExtensionCount> = ext_totals
        .into_iter()
        .map(|(ext, (files, lines))| ExtensionCount { ext, files, lines })
        .collect();
    exts.sort_by(|a, b| {
        b.lines
            .cmp(&a.lines)
            .then_with(|| b.files.cmp(&a.files))
            .then_with(|| a.ext.cmp(&b.ext))
    });
    exts.truncate(12);
    inv.by_extension = exts;

    let mut kinds: Vec<SymbolKindCount> = kind_totals
        .into_iter()
        .map(|(kind, count)| SymbolKindCount { kind, count })
        .collect();
    kinds.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.kind.cmp(&b.kind)));
    kinds.truncate(10);
    inv.by_symbol_kind = kinds;

    inv
}

fn compute_streaks(active_day_totals: &BTreeMap<String, (u64, u64, f64)>, today_day: &str) -> StreakSummary {
    let active_days: Vec<&String> = active_day_totals
        .iter()
        .filter(|(_, &(q, saved, _))| q > 0 || saved > 0)
        .map(|(d, _)| d)
        .collect();
    if active_days.is_empty() {
        return StreakSummary::default();
    }
    let first_active_day = active_days.first().map(|s| (*s).clone());
    let last_active_day = active_days.last().map(|s| (*s).clone());
    let active_ords: std::collections::BTreeSet<i64> = active_days
        .iter()
        .filter_map(|d| parse_day_to_ordinal(d))
        .collect();

    let mut longest = 0usize;
    let mut run = 0usize;
    let mut prev_ord: Option<i64> = None;
    for &ord in &active_ords {
        if prev_ord.is_some_and(|p| ord == p + 1) {
            run += 1;
        } else {
            run = 1;
        }
        longest = longest.max(run);
        prev_ord = Some(ord);
    }

    let today_ord = parse_day_to_ordinal(today_day);
    let active_today = today_ord.is_some_and(|o| active_ords.contains(&o));
    let mut current = 0usize;
    if let Some(t_ord) = today_ord {
        let mut cursor = if active_ords.contains(&t_ord) {
            Some(t_ord)
        } else if active_ords.contains(&(t_ord - 1)) {
            Some(t_ord - 1)
        } else {
            None
        };
        while let Some(c) = cursor {
            if active_ords.contains(&c) {
                current += 1;
                cursor = Some(c - 1);
            } else {
                break;
            }
        }
    }

    StreakSummary {
        current_days: current,
        longest_days: longest,
        total_active_days: active_days.len(),
        active_today,
        first_active_day,
        last_active_day,
    }
}

pub fn extended_analytics_at(
    path: &Path,
    cfg: &CodeGraphSettings,
    days_window: Option<usize>,
    today_day: &str,
    extra_project_dirs: &[String],
) -> ExtendedAnalytics {
    let mut out = ExtendedAnalytics {
        hourly: (0..24)
            .map(|hour| HourlyBucket {
                hour,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };

    let start_window = days_window.and_then(|n| shift_day(today_day, -(n.saturating_sub(1) as i64)));
    let start_7 = shift_day(today_day, -6);
    let start_30 = shift_day(today_day, -29);
    let prev_range = days_window.and_then(|n| {
        let end_prev = shift_day(today_day, -(n as i64))?;
        let start_prev = shift_day(&end_prev, -(n.saturating_sub(1) as i64))?;
        Some((start_prev, end_prev))
    });

    let mut roll_window = RawRollup::default();
    let mut roll_today = RawRollup::default();
    let mut roll_7 = RawRollup::default();
    let mut roll_30 = RawRollup::default();
    let mut roll_all = RawRollup::default();
    let mut roll_prev = RawRollup::default();

    let mut all_days_agg: BTreeMap<String, (u64, u64, f64)> = BTreeMap::new();
    let mut win_days_agg: BTreeMap<String, (u64, u64, f64)> = BTreeMap::new();
    let mut seen_projects: Vec<String> = extra_project_dirs.to_vec();

    let add_extra = |slot: &mut RollupExtras, q: u64, err: u64, lat_sum: u64, lat_max: u64, fast_q: u64, hits: u64| {
        if lat_sum > 0 {
            slot.latency_ms_sum += lat_sum;
            slot.latency_calls += q + err;
        }
        slot.max_latency_ms = slot.max_latency_ms.max(lat_max);
        slot.fast_queries += fast_q;
        slot.cache_hits += hits;
    };

    if let Ok(conn) = open_telemetry_at(path) {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT day, harness, project_dir, tool_name,
                    queries, errors, tokens_saved, returned_tokens, avoided_tokens,
                    latency_ms_sum, latency_max_ms, fast_queries, cache_hits
             FROM daily_stats
             ORDER BY day ASC",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?.max(0) as u64,
                    r.get::<_, i64>(5)?.max(0) as u64,
                    r.get::<_, i64>(6)?.max(0) as u64,
                    r.get::<_, i64>(7)?.max(0) as u64,
                    r.get::<_, i64>(8)?.max(0) as u64,
                    r.get::<_, i64>(9)?.max(0) as u64,
                    r.get::<_, i64>(10)?.max(0) as u64,
                    r.get::<_, i64>(11)?.max(0) as u64,
                    r.get::<_, i64>(12)?.max(0) as u64,
                ))
            }) {
                for (day, harness, project_dir, tool_name, q, err, saved, ret, avoided, lat_sum, lat_max, fast_q, hits) in rows.flatten() {
                    let h = canonical_harness(&harness);
                    let rate = effective_input_cost_per_million(&h, cfg);
                    let usd = estimate_cost_usd(saved, rate);
                    if !project_dir.trim().is_empty() {
                        seen_projects.push(project_dir.clone());
                    }

                    if day.as_str() <= today_day {
                        roll_all.add(&day, q, err, saved, ret, avoided, usd, lat_sum, lat_max, fast_q, hits);
                        let all_d = all_days_agg.entry(day.clone()).or_insert((0, 0, 0.0));
                        all_d.0 += q;
                        all_d.1 += saved;
                        all_d.2 += usd;
                    }
                    if day == today_day {
                        roll_today.add(&day, q, err, saved, ret, avoided, usd, lat_sum, lat_max, fast_q, hits);
                    }
                    if start_7.as_deref().is_some_and(|s7| day.as_str() >= s7 && day.as_str() <= today_day) {
                        roll_7.add(&day, q, err, saved, ret, avoided, usd, lat_sum, lat_max, fast_q, hits);
                    }
                    if start_30.as_deref().is_some_and(|s30| day.as_str() >= s30 && day.as_str() <= today_day) {
                        roll_30.add(&day, q, err, saved, ret, avoided, usd, lat_sum, lat_max, fast_q, hits);
                    }
                    if let Some((ref ps, ref pe)) = prev_range {
                        if day.as_str() >= ps.as_str() && day.as_str() <= pe.as_str() {
                            roll_prev.add(&day, q, err, saved, ret, avoided, usd, lat_sum, lat_max, fast_q, hits);
                        }
                    }

                    let in_window = match start_window {
                        Some(ref sw) => day.as_str() >= sw.as_str() && day.as_str() <= today_day,
                        None => true,
                    };
                    if in_window {
                        roll_window.add(&day, q, err, saved, ret, avoided, usd, lat_sum, lat_max, fast_q, hits);
                        let win_d = win_days_agg.entry(day.clone()).or_insert((0, 0, 0.0));
                        win_d.0 += q;
                        win_d.1 += saved;
                        win_d.2 += usd;

                        add_extra(
                            out.daily_extras.entry(day.clone()).or_default(),
                            q,
                            err,
                            lat_sum,
                            lat_max,
                            fast_q,
                            hits,
                        );
                        add_extra(
                            out.harness_extras.entry(h).or_default(),
                            q,
                            err,
                            lat_sum,
                            lat_max,
                            fast_q,
                            hits,
                        );
                        let tkey = if tool_name.trim().is_empty() {
                            "legacy".to_string()
                        } else {
                            tool_name.trim().to_string()
                        };
                        add_extra(
                            out.tool_extras.entry(tkey).or_default(),
                            q,
                            err,
                            lat_sum,
                            lat_max,
                            fast_q,
                            hits,
                        );
                        if !project_dir.trim().is_empty() {
                            add_extra(
                                out.project_extras.entry(project_dir).or_default(),
                                q,
                                err,
                                lat_sum,
                                lat_max,
                                fast_q,
                                hits,
                            );
                        }
                    }
                }
            }
        }

        if let Ok(mut stmt) = conn.prepare(
            "SELECT day, hour, queries, errors, tokens_saved FROM hourly_stats",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?.clamp(0, 23) as usize,
                    r.get::<_, i64>(2)?.max(0) as u64,
                    r.get::<_, i64>(3)?.max(0) as u64,
                    r.get::<_, i64>(4)?.max(0) as u64,
                ))
            }) {
                for (day, hour, q, err, saved) in rows.flatten() {
                    let in_window = match start_window {
                        Some(ref sw) => day.as_str() >= sw.as_str() && day.as_str() <= today_day,
                        None => true,
                    };
                    if in_window {
                        out.hourly[hour].queries += q;
                        out.hourly[hour].errors += err;
                        out.hourly[hour].tokens_saved += saved;
                    }
                    if day == today_day {
                        out.hourly[hour].today_queries += q;
                        out.hourly[hour].today_tokens_saved += saved;
                    }
                }
            }
        }
    }

    // Reconcile all-time rollup with project_totals if legacy pre-daily totals exceed daily_stats
    let proj_map = if path == telemetry_db_path().unwrap_or_default() {
        all_project_stats()
    } else {
        let mut m = BTreeMap::new();
        if let Ok(conn) = open_telemetry_at(path) {
            if let Ok(mut stmt) = conn.prepare(
                "SELECT project_dir, queries, tokens_saved, returned_tokens, avoided_tokens, last_query_at FROM project_totals",
            ) {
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
                    for (dir, st) in rows.flatten() {
                        seen_projects.push(dir.clone());
                        m.insert(dir, st);
                    }
                }
            }
        }
        m
    };
    for dir in proj_map.keys() {
        seen_projects.push(dir.clone());
    }
    let mut legacy_tot = ProjectStats::default();
    for st in proj_map.values() {
        legacy_tot.queries += st.queries;
        legacy_tot.tokens_saved += st.tokens_saved;
        legacy_tot.returned_tokens += st.returned_tokens;
        legacy_tot.avoided_tokens += st.avoided_tokens;
    }

    out.window = roll_window.finish();
    let mut all_finished = roll_all.finish();
    if legacy_tot.tokens_saved > all_finished.tokens_saved || legacy_tot.queries > all_finished.queries {
        all_finished.queries = all_finished.queries.max(legacy_tot.queries);
        all_finished.tokens_saved = all_finished.tokens_saved.max(legacy_tot.tokens_saved);
        all_finished.returned_tokens = all_finished.returned_tokens.max(legacy_tot.returned_tokens);
        all_finished.avoided_tokens = all_finished.avoided_tokens.max(legacy_tot.avoided_tokens);
        all_finished.reduction_pct = reduction_pct(all_finished.tokens_saved, all_finished.avoided_tokens);
        all_finished.compression_ratio = compression_ratio(all_finished.avoided_tokens, all_finished.returned_tokens);
        all_finished.context_windows_saved = context_windows_saved(all_finished.tokens_saved);
    }
    out.windows = WindowsComparison {
        today: roll_today.finish(),
        days_7: roll_7.finish(),
        days_30: roll_30.finish(),
        all_time: all_finished,
    };

    out.streaks = compute_streaks(&all_days_agg, today_day);
    let pick_peak = |m: &BTreeMap<String, (u64, u64, f64)>| -> Option<PeakDayInfo> {
        m.iter()
            .filter(|(_, &(q, saved, _))| q > 0 || saved > 0)
            .max_by(|(da, &(qa, sa, _)), (db, &(qb, sb, _))| {
                sa.cmp(&sb).then_with(|| qa.cmp(&qb)).then_with(|| da.cmp(db))
            })
            .map(|(day, &(queries, tokens_saved, est_usd_saved))| PeakDayInfo {
                short_day: format_short_day(day),
                day: day.clone(),
                queries,
                tokens_saved,
                est_usd_saved,
            })
    };
    out.window_peak = pick_peak(&win_days_agg);
    out.all_time_peak = pick_peak(&all_days_agg);

    if prev_range.is_some() {
        let prev_fin = roll_prev.finish();
        out.prev_period = Some(PeriodComparison {
            prev_queries: prev_fin.queries,
            prev_tokens_saved: prev_fin.tokens_saved,
            prev_est_usd_saved: prev_fin.est_usd_saved,
            tokens_delta_pct: delta_pct(out.window.tokens_saved, prev_fin.tokens_saved),
            queries_delta_pct: delta_pct(out.window.queries, prev_fin.queries),
        });
    }

    out.graph_inventory = build_graph_inventory(cfg, &seen_projects);
    out
}

pub fn extended_analytics(cfg: &CodeGraphSettings, days_window: Option<usize>) -> ExtendedAnalytics {
    let today = today_local_day();
    let sessions = all_sessions();
    let sess_dirs: Vec<String> = sessions
        .iter()
        .map(|s| s.project_dir.clone())
        .filter(|s| !s.trim().is_empty())
        .collect();
    match telemetry_db_path() {
        Ok(path) => extended_analytics_at(&path, cfg, days_window, &today, &sess_dirs),
        Err(_) => ExtendedAnalytics::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_analytics_pricing_and_calendar_helpers_work() {
        // Calendar boundaries including leap years
        assert_eq!(shift_day("2024-02-28", 1).as_deref(), Some("2024-02-29"));
        assert_eq!(shift_day("2024-02-29", 1).as_deref(), Some("2024-03-01"));
        assert_eq!(shift_day("2025-03-01", -1).as_deref(), Some("2025-02-28"));
        assert_eq!(format_short_day("2026-12-27"), "Dec 27");
        assert_eq!(day_range_ending("2026-12-27", 3), vec!["2026-12-25", "2026-12-26", "2026-12-27"]);

        // Formatters & derived metrics
        assert_eq!(format_usd(0.0), "$0.00");
        assert_eq!(format_usd(0.004), "<$0.01");
        assert_eq!(format_usd(4.825), "$4.83");
        assert_eq!(format_usd(123.4), "$123.4");
        assert_eq!(format_usd(1250.0), "$1250");
        assert!((context_windows_saved(400_000) - 2.0).abs() < 1e-6);
        assert!((compression_ratio(10_000, 2_000) - 5.0).abs() < 1e-6);

        let dir = std::env::temp_dir().join(format!("sd-cg-daily-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let tmp = dir.join("telemetry.sqlite");

        // Record across two days in current 7d window and one day in previous 7d window
        let day_today = 1_798_372_800i64; // 2026-12-27T12:00:00Z
        let today_str = local_day_from_epoch(day_today);
        let day_minus_2 = day_today - 2 * 86_400;
        let day_minus_9 = day_today - 9 * 86_400;

        record_query_detailed_at(&tmp, "s1", "claude", "/proj/a", "code_explore", 4_000, 44_000, 12, None, day_today).unwrap();
        record_query_detailed_at(&tmp, "s2", "agy", "/proj/a", "code_slice", 8_000, 88_000, 8, None, day_today).unwrap();
        record_query_detailed_at(&tmp, "s2", "agy", "/proj/b", "code_impact", 0, 0, 4, Some("oops"), day_today).unwrap();
        record_query_detailed_at(&tmp, "s3", "opencode", "/proj/b", "code_trace", 2_000, 42_000, 6, None, day_minus_2).unwrap();
        record_query_detailed_at(&tmp, "s1", "claude", "/proj/a", "code_explore", 4_000, 24_000, 10, None, day_minus_9).unwrap();

        let mut cfg = CodeGraphSettings::default();
        let snap7 = analytics_snapshot_at(&tmp, &cfg, Some(7), &today_str);
        assert_eq!(snap7.daily.len(), 7);
        assert_eq!(snap7.total_queries, 3);
        assert_eq!(snap7.total_errors, 1);
        assert_eq!(snap7.total_tokens_saved, 40_000); // 10k + 20k + 10k
        assert_eq!(snap7.prev_period_tokens_saved, Some(5_000));
        assert_eq!(snap7.active_days, 2);
        // claude: 10k @ $3 = $0.03, antigravity: 20k @ $1.25 = $0.025, opencode: 10k @ $0 = $0
        assert!((snap7.total_est_usd_saved - 0.055).abs() < 1e-6);
        assert_eq!(snap7.by_harness.len(), 3);
        assert_eq!(snap7.by_tool.len(), 4);
        assert_eq!(snap7.by_project.len(), 2);

        // Override opencode rate to $2.00/1M and verify cost recalculates
        cfg.set_harness_input_cost("opencode", 2.00);
        let snap7_custom = analytics_snapshot_at(&tmp, &cfg, Some(7), &today_str);
        assert!((snap7_custom.total_est_usd_saved - 0.075).abs() < 1e-6);

        // All-time includes the day -9 query too
        let snap_all = analytics_snapshot_at(&tmp, &cfg, None, &today_str);
        assert_eq!(snap_all.total_queries, 4);
        assert_eq!(snap_all.total_tokens_saved, 45_000);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_sessions_and_project_totals_backfill_once() {
        let dir = std::env::temp_dir().join(format!("sd-cg-backfill-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let tmp = dir.join("telemetry.sqlite");

        // Create a pre-upgrade DB containing only sessions + project_totals
        {
            let conn = Connection::open(&tmp).unwrap();
            conn.execute_batch(
                "CREATE TABLE sessions (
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
                CREATE TABLE project_totals (
                    project_dir TEXT PRIMARY KEY,
                    queries INTEGER NOT NULL DEFAULT 0,
                    tokens_saved INTEGER NOT NULL DEFAULT 0,
                    returned_tokens INTEGER NOT NULL DEFAULT 0,
                    avoided_tokens INTEGER NOT NULL DEFAULT 0,
                    last_query_at INTEGER NOT NULL DEFAULT 0
                );
                INSERT INTO sessions VALUES('s1', 'antigravity', '/proj/x', 1, 5, 50000, 10000, 60000, 1798372800, '', 1798372800);
                INSERT INTO project_totals VALUES('/proj/x', 7, 65000, 13000, 78000, 1798372800);",
            )
            .unwrap();
        }

        let cfg = CodeGraphSettings::default();
        let day = local_day_from_epoch(1_798_372_800);
        let snap = analytics_snapshot_at(&tmp, &cfg, None, &day);
        assert_eq!(snap.total_queries, 7);
        assert_eq!(snap.total_tokens_saved, 65_000);
        // Opening again must not double-count
        let snap2 = analytics_snapshot_at(&tmp, &cfg, None, &day);
        assert_eq!(snap2.total_queries, 7);
        assert_eq!(snap2.total_tokens_saved, 65_000);

        let _ = fs::remove_dir_all(&dir);
    }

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

    #[test]
    fn extended_analytics_migrates_v1_tracks_streaks_hourly_cache_and_graph_inventory() {
        let dir = std::env::temp_dir().join(format!("sd-cg-ext-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let tmp = dir.join("telemetry.sqlite");

        // Simulate a user_version = 1 database without v2 columns/hourly_stats
        {
            let conn = Connection::open(&tmp).unwrap();
            conn.execute_batch(
                "CREATE TABLE sessions (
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
                CREATE TABLE project_totals (
                    project_dir TEXT PRIMARY KEY,
                    queries INTEGER NOT NULL DEFAULT 0,
                    tokens_saved INTEGER NOT NULL DEFAULT 0,
                    returned_tokens INTEGER NOT NULL DEFAULT 0,
                    avoided_tokens INTEGER NOT NULL DEFAULT 0,
                    last_query_at INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE daily_stats (
                    day TEXT NOT NULL,
                    harness TEXT NOT NULL DEFAULT '',
                    project_dir TEXT NOT NULL DEFAULT '',
                    tool_name TEXT NOT NULL DEFAULT '',
                    queries INTEGER NOT NULL DEFAULT 0,
                    errors INTEGER NOT NULL DEFAULT 0,
                    tokens_saved INTEGER NOT NULL DEFAULT 0,
                    returned_tokens INTEGER NOT NULL DEFAULT 0,
                    avoided_tokens INTEGER NOT NULL DEFAULT 0,
                    latency_ms_sum INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (day, harness, project_dir, tool_name)
                );
                CREATE TABLE telemetry_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                PRAGMA user_version = 1;",
            )
            .unwrap();
        }

        // Create a temporary repo with a real .codegraphtool/index.sqlite
        let repo_dir = dir.join("sample-repo");
        fs::create_dir_all(repo_dir.join(".git")).unwrap();
        let cg_dir = repo_dir.join(".codegraphtool");
        fs::create_dir_all(&cg_dir).unwrap();
        let idx_db = cg_dir.join("index.sqlite");
        {
            let mut conn = super::super::db::open_db(&idx_db).unwrap();
            super::super::db::ensure_schema(&mut conn, false).unwrap();
            conn.execute(
                "INSERT INTO files(path, repo, rel_path, ext, mtime_ns, size, line_count)
                 VALUES('/tmp/a.rs', 'sample-repo', 'src/a.rs', 'rs', 1, 4096, 120),
                       ('/tmp/b.qml', 'sample-repo', 'BarWidget.qml', 'qml', 1, 2048, 80)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO symbols(file_path, repo, rel_path, name, qual_name, kind, start_line, end_line)
                 VALUES('/tmp/a.rs', 'sample-repo', 'src/a.rs', 'run', 'a::run', 'func', 1, 30),
                       ('/tmp/a.rs', 'sample-repo', 'src/a.rs', 'Cfg', 'a::Cfg', 'struct', 32, 50),
                       ('/tmp/b.qml', 'sample-repo', 'BarWidget.qml', 'root', 'BarWidget', 'component', 1, 80)",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO edges(caller_file, caller_symbol, caller_line, target_name, kind)
                 VALUES('/tmp/b.qml', 'BarWidget', 10, 'run', 'call')",
                [],
            )
            .unwrap();
        }
        let repo_str = repo_dir.to_string_lossy().into_owned();

        // Record across 3 consecutive days (streak = 3) + 1 earlier isolated day
        let day_today = 1_798_372_800i64; // 2026-12-27T12:00:00Z
        let today_str = local_day_from_epoch(day_today);
        let hour_today = local_hour_from_epoch(day_today) as usize;
        let day_m1 = day_today - 86_400;
        let day_m2 = day_today - 2 * 86_400;
        let day_m9 = day_today - 9 * 86_400;

        record_query_with_meta_at(&tmp, "s1", "antigravity", &repo_str, "code_search", 2_000, 42_000, 18, 3, None, day_today).unwrap();
        record_query_with_meta_at(&tmp, "s1", "claude", &repo_str, "code_slice", 4_000, 24_000, 140, 1, None, day_today).unwrap();
        record_query_with_meta_at(&tmp, "s1", "antigravity", &repo_str, "code_explore", 1_000, 21_000, 25, 2, None, day_m1).unwrap();
        record_query_with_meta_at(&tmp, "s1", "antigravity", &repo_str, "code_outline", 1_000, 13_000, 12, 0, None, day_m2).unwrap();
        record_query_with_meta_at(&tmp, "s1", "claude", &repo_str, "code_explore", 2_000, 22_000, 30, 0, None, day_m9).unwrap();

        let mut cfg = CodeGraphSettings::default();
        cfg.set_project_auto(&repo_str, true);

        let ext = extended_analytics_at(&tmp, &cfg, Some(7), &today_str, &[]);
        assert_eq!(ext.streaks.current_days, 3);
        assert_eq!(ext.streaks.longest_days, 3);
        assert_eq!(ext.streaks.total_active_days, 4);
        assert!(ext.streaks.active_today);

        // Today: 10k + 5k = 15k saved, 2 queries, 1 fast (<50ms), max latency 140ms, 4 cache hits
        assert_eq!(ext.windows.today.queries, 2);
        assert_eq!(ext.windows.today.tokens_saved, 15_000);
        assert_eq!(ext.windows.today.fast_queries, 1);
        assert_eq!(ext.windows.today.fast_pct, 50);
        assert_eq!(ext.windows.today.max_latency_ms, 140);
        assert_eq!(ext.windows.today.cache_hits, 4);

        // 7d: 15k + 5k + 3k = 23k saved; prev 7d (day -9): 5k saved -> +360%
        assert_eq!(ext.windows.days_7.tokens_saved, 23_000);
        assert_eq!(ext.windows.all_time.tokens_saved, 28_000);
        let prev = ext.prev_period.as_ref().unwrap();
        assert_eq!(prev.prev_tokens_saved, 5_000);
        assert_eq!(prev.tokens_delta_pct, Some(360));

        // Hourly bucket recorded
        assert_eq!(ext.hourly.len(), 24);
        assert_eq!(ext.hourly[hour_today].today_queries, 2);
        assert_eq!(ext.hourly[hour_today].today_tokens_saved, 15_000);

        // Graph inventory read-only stats
        assert_eq!(ext.graph_inventory.indexed_repos, 1);
        assert_eq!(ext.graph_inventory.total_files, 2);
        assert_eq!(ext.graph_inventory.total_lines, 200);
        assert_eq!(ext.graph_inventory.total_symbols, 3);
        assert_eq!(ext.graph_inventory.total_edges, 1);
        assert!(ext.graph_inventory.total_index_bytes > 0);
        assert_eq!(ext.graph_inventory.by_extension[0].ext, "rs");
        assert_eq!(ext.graph_inventory.by_extension[0].lines, 120);

        // Symlinked index.sqlite must be rejected by read-only inspector
        let evil_repo = dir.join("evil-repo");
        fs::create_dir_all(evil_repo.join(".git")).unwrap();
        fs::create_dir_all(evil_repo.join(".codegraphtool")).unwrap();
        std::os::unix::fs::symlink(&idx_db, evil_repo.join(".codegraphtool/index.sqlite")).unwrap();
        let evil_info = inspect_repo_graph_readonly(&evil_repo.to_string_lossy(), false);
        assert!(!evil_info.indexed);

        let _ = fs::remove_dir_all(&dir);
    }
}
