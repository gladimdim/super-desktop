//! Recognition and live telemetry for local AI inference servers
//! (Strata, llama.cpp, Ollama, vLLM, SGLang, LM Studio, OpenAI-compatible).

pub mod detect;
pub mod widget;

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const HISTORY_LEN: usize = 60;
const FULL_DISCOVERY_IDLE_INTERVAL: Duration = Duration::from_secs(10);
const FULL_DISCOVERY_ACTIVE_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServerKind {
    Strata,
    LlamaCpp,
    Ollama,
    Vllm,
    Sglang,
    LmStudio,
    LocalAi,
    OpenAiCompat,
}

impl ServerKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Strata => "Strata",
            Self::LlamaCpp => "llama.cpp",
            Self::Ollama => "Ollama",
            Self::Vllm => "vLLM",
            Self::Sglang => "SGLang",
            Self::LmStudio => "LM Studio",
            Self::LocalAi => "LocalAI",
            Self::OpenAiCompat => "Local AI",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Strata => "Strata",
            Self::LlamaCpp => "llama",
            Self::Ollama => "Ollama",
            Self::Vllm => "vLLM",
            Self::Sglang => "SGLang",
            Self::LmStudio => "LMStudio",
            Self::LocalAi => "LocalAI",
            Self::OpenAiCompat => "AI",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Strata => "◈",
            Self::LlamaCpp | Self::Ollama => "🦙",
            Self::Vllm | Self::Sglang => "⚡",
            Self::LmStudio => "◧",
            Self::LocalAi | Self::OpenAiCompat => "◉",
        }
    }

    pub fn has_web_ui(self) -> bool {
        matches!(self, Self::Strata | Self::LlamaCpp | Self::LocalAi)
    }

    fn sort_rank(self) -> u8 {
        match self {
            Self::Strata => 0,
            Self::LlamaCpp => 1,
            Self::Ollama => 2,
            Self::Vllm => 3,
            Self::Sglang => 4,
            Self::LmStudio => 5,
            Self::LocalAi => 6,
            Self::OpenAiCompat => 7,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityState {
    Generating,
    ReadingPrompt,
    Idle,
    Unloaded,
    AuthRequired,
    #[allow(dead_code)]
    Offline,
}

impl ActivityState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Generating => "Generating",
            Self::ReadingPrompt => "Reading prompt",
            Self::Idle => "Idle",
            Self::Unloaded => "Unloaded",
            Self::AuthRequired => "Auth required",
            Self::Offline => "Offline",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Self::Generating => "busy",
            Self::ReadingPrompt => "reading",
            Self::Idle => "ready",
            Self::Unloaded | Self::Offline => "idle",
            Self::AuthRequired => "auth",
        }
    }

    pub fn is_busy(self) -> bool {
        matches!(self, Self::Generating | Self::ReadingPrompt)
    }
}

#[derive(Debug, Clone, Default)]
pub struct GpuStats {
    pub name: Option<String>,
    pub vram_used_bytes: u64,
    pub vram_total_bytes: u64,
    pub gpu_util_pct: Option<f64>,
    pub temp_c: Option<f64>,
    pub power_w: Option<f64>,
    pub power_limit_w: Option<f64>,
    pub ram_used_bytes: Option<u64>,
    pub ram_total_bytes: Option<u64>,
    pub cpu_pct: Option<f64>,
}

impl GpuStats {
    pub fn vram_percent(&self) -> Option<f64> {
        if self.vram_total_bytes == 0 {
            return None;
        }
        Some((self.vram_used_bytes as f64 / self.vram_total_bytes as f64 * 100.0).clamp(0.0, 100.0))
    }
}

#[derive(Debug, Clone)]
pub struct RequestSample {
    pub prompt_tokens: u64,
    pub reused_tokens: u64,
    pub output_tokens: u64,
    pub decode_tok_s: Option<f64>,
    pub duration_s: Option<f64>,
    pub finish: Option<String>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct LocalAiServer {
    pub id: String,
    pub kind: ServerKind,
    pub base_url: String,
    pub port: u16,
    pub model: Option<String>,
    pub backend: Option<String>,
    pub arch: Option<String>,
    pub drafting: Option<String>,
    pub max_context: Option<u64>,
    pub vram_experts: Option<u64>,
    pub host_experts: Option<u64>,
    pub state: ActivityState,
    pub phase: Option<String>,
    pub auth_hint: Option<String>,
    pub active_requests: u32,
    pub queued_requests: u32,
    pub slots_total: Option<u32>,
    pub slots_active: u32,
    pub kv_held_tokens: u64,
    pub kv_cache_pct: Option<f64>,
    pub live_prompt_read: Option<u64>,
    pub live_prompt_total: Option<u64>,
    pub live_generated: Option<u64>,
    pub tok_s_live: Option<f64>,
    pub tok_s_mean: Option<f64>,
    pub prefill_tok_s: Option<f64>,
    pub total_requests: u64,
    pub total_prompt_tokens: u64,
    pub total_reused_tokens: u64,
    pub total_output_tokens: u64,
    pub total_prompt_ms: f64,
    pub total_decode_ms: f64,
    pub drafts_offered: u64,
    pub drafts_accepted: u64,
    pub gpu: Option<GpuStats>,
    pub history_tok_s: Vec<f64>,
    pub history_vram_pct: Vec<f64>,
    pub history_gpu_util: Vec<f64>,
    pub recent_requests: Vec<RequestSample>,
    pub updated_at_epoch: i64,
}

impl LocalAiServer {
    pub fn total_tokens(&self) -> u64 {
        self.total_prompt_tokens.saturating_add(self.total_output_tokens)
    }

    pub fn avg_decode_tok_s(&self) -> Option<f64> {
        if let Some(m) = self.tok_s_mean.filter(|v| v.is_finite() && *v > 0.0) {
            return Some(m);
        }
        if self.total_decode_ms > 0.0 && self.total_output_tokens > 0 {
            return Some(self.total_output_tokens as f64 / (self.total_decode_ms / 1000.0));
        }
        None
    }

    pub fn avg_prefill_tok_s(&self) -> Option<f64> {
        if let Some(p) = self.prefill_tok_s.filter(|v| v.is_finite() && *v > 0.0) {
            return Some(p);
        }
        let uncached = self.total_prompt_tokens.saturating_sub(self.total_reused_tokens);
        if self.total_prompt_ms > 0.0 && uncached > 0 {
            return Some(uncached as f64 / (self.total_prompt_ms / 1000.0));
        }
        None
    }

    pub fn cache_reuse_pct(&self) -> Option<f64> {
        if self.total_prompt_tokens == 0 {
            return None;
        }
        Some((self.total_reused_tokens as f64 / self.total_prompt_tokens as f64 * 100.0).clamp(0.0, 100.0))
    }
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct LocalAiSnapshot {
    pub servers: Vec<LocalAiServer>,
    pub host_gpu: Option<GpuStats>,
    pub host_history_vram_pct: Vec<f64>,
    pub host_history_gpu_util: Vec<f64>,
    pub updated_at_epoch: i64,
}

#[derive(Default)]
struct ServerHistory {
    tok_s: VecDeque<f64>,
    vram_pct: VecDeque<f64>,
    gpu_util: VecDeque<f64>,
    last_output_sample: Option<(Instant, u64)>,
}

struct PollerState {
    enabled: bool,
    auto_hide: bool,
    custom_endpoints: Vec<String>,
    snapshot: LocalAiSnapshot,
    histories: HashMap<String, ServerHistory>,
    host_vram_history: VecDeque<f64>,
    host_gpu_util_history: VecDeque<f64>,
    in_flight: bool,
    last_full_discovery: Option<Instant>,
    last_poll: Option<Instant>,
}

impl Default for PollerState {
    fn default() -> Self {
        Self {
            enabled: true,
            auto_hide: true,
            custom_endpoints: Vec::new(),
            snapshot: LocalAiSnapshot::default(),
            histories: HashMap::new(),
            host_vram_history: VecDeque::with_capacity(HISTORY_LEN),
            host_gpu_util_history: VecDeque::with_capacity(HISTORY_LEN),
            in_flight: false,
            last_full_discovery: None,
            last_poll: None,
        }
    }
}

static POLLER: OnceLock<Mutex<PollerState>> = OnceLock::new();

fn poller() -> &'static Mutex<PollerState> {
    POLLER.get_or_init(|| Mutex::new(PollerState::default()))
}

pub(crate) fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn push_capped(buf: &mut VecDeque<f64>, value: f64) {
    let clean = if value.is_finite() { value.max(0.0) } else { 0.0 };
    if buf.len() >= HISTORY_LEN {
        buf.pop_front();
    }
    buf.push_back(clean);
}

/// Normalize a user-supplied local AI base URL (`http://host:port` or `https://host:port`).
/// Rejects control chars, credentials, queries, fragments, or overly long strings.
pub fn normalize_endpoint_url(raw: &str) -> Option<String> {
    if raw.chars().any(char::is_control) {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return None;
    }
    let (scheme, rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("HTTP://"))
        .map(|r| ("http://", r))
        .or_else(|| {
            trimmed
                .strip_prefix("https://")
                .or_else(|| trimmed.strip_prefix("HTTPS://"))
                .map(|r| ("https://", r))
        })?;
    let authority_and_path = rest.trim_end_matches('/');
    if authority_and_path.is_empty()
        || authority_and_path.contains('@')
        || authority_and_path.contains('?')
        || authority_and_path.contains('#')
        || authority_and_path.contains(char::is_whitespace)
    {
        return None;
    }
    // Accept optional clean base path, ensure authority is non-empty.
    let authority = authority_and_path.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return None;
    }
    Some(format!("{scheme}{authority_and_path}"))
}

pub fn extract_port(base_url: &str) -> u16 {
    let without_scheme = base_url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(base_url);
    let authority = without_scheme.split('/').next().unwrap_or("");
    if let Some(after_bracket) = authority.strip_prefix('[') {
        if let Some((_, port_part)) = after_bracket.split_once("]:") {
            if let Ok(port) = port_part.parse::<u16>() {
                return port;
            }
        }
    } else if let Some((_, port_part)) = authority.rsplit_once(':') {
        if let Ok(port) = port_part.parse::<u16>() {
            return port;
        }
    }
    if base_url.starts_with("https://") {
        443
    } else {
        80
    }
}

pub fn set_config_only(enabled: bool, auto_hide: bool, endpoints: Vec<String>) {
    let mut state = poller().lock().unwrap_or_else(|e| e.into_inner());
    state.enabled = enabled;
    state.auto_hide = auto_hide;
    state.custom_endpoints = endpoints;
    state.last_full_discovery = None;
}

pub fn apply_config(enabled: bool, auto_hide: bool, endpoints: Vec<String>) {
    set_config_only(enabled, auto_hide, endpoints);
    widget::apply_visibility_from_config(enabled, auto_hide);
    if enabled {
        widget::request_poll(true);
    }
}

pub fn current_config() -> (bool, bool, Vec<String>) {
    let state = poller().lock().unwrap_or_else(|e| e.into_inner());
    (state.enabled, state.auto_hide, state.custom_endpoints.clone())
}

pub fn current_snapshot() -> LocalAiSnapshot {
    poller().lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone()
}

pub fn poll_age_secs() -> Option<u64> {
    let state = poller().lock().unwrap_or_else(|e| e.into_inner());
    state.last_poll.map(|t| t.elapsed().as_secs())
}

/// Run one blocking discovery + telemetry poll if no poll is currently in flight.
/// Returns `Some(snapshot)` when a poll ran, or `None` when skipped.
pub fn poll_if_needed(force_full: bool) -> Option<LocalAiSnapshot> {
    let (custom_endpoints, known_urls, do_full_discovery) = {
        let mut state = poller().lock().unwrap_or_else(|e| e.into_inner());
        if state.in_flight {
            return None;
        }
        state.in_flight = true;
        let interval = if state.snapshot.servers.is_empty() {
            FULL_DISCOVERY_IDLE_INTERVAL
        } else {
            FULL_DISCOVERY_ACTIVE_INTERVAL
        };
        let do_full = force_full
            || state
                .last_full_discovery
                .is_none_or(|t| t.elapsed() >= interval);
        let known: Vec<String> = state
            .snapshot
            .servers
            .iter()
            .map(|s| s.base_url.clone())
            .collect();
        (state.custom_endpoints.clone(), known, do_full)
    };

    let now = Instant::now();
    let result = detect::collect_snapshot(&custom_endpoints, &known_urls, do_full_discovery);

    let mut state = poller().lock().unwrap_or_else(|e| e.into_inner());
    state.in_flight = false;
    state.last_poll = Some(now);
    if do_full_discovery {
        state.last_full_discovery = Some(now);
    }

    let mut servers = result.servers;
    let host_gpu = result.host_gpu;

    if let Some(ref gpu) = host_gpu {
        if let Some(pct) = gpu.vram_percent() {
            push_capped(&mut state.host_vram_history, pct);
        }
        if let Some(util) = gpu.gpu_util_pct {
            push_capped(&mut state.host_gpu_util_history, util);
        }
    }

    for srv in &mut servers {
        let hist = state.histories.entry(srv.id.clone()).or_default();

        // Compute delta tok/s if the server didn't report a live rate but tracks cumulative output tokens.
        if srv.tok_s_live.is_none() && srv.total_output_tokens > 0 {
            if let Some((prev_t, prev_tok)) = hist.last_output_sample {
                let dt = now.duration_since(prev_t).as_secs_f64();
                if dt > 0.2 && srv.total_output_tokens > prev_tok {
                    let delta = (srv.total_output_tokens - prev_tok) as f64 / dt;
                    if delta.is_finite() && delta > 0.0 {
                        srv.tok_s_live = Some(delta);
                    }
                }
            }
        }
        if srv.total_output_tokens > 0 {
            hist.last_output_sample = Some((now, srv.total_output_tokens));
        }

        // Attach host GPU fallback when server lacks its own hardware metrics.
        if srv.gpu.is_none() {
            srv.gpu = host_gpu.clone();
        }

        // Populate rolling 60-sample history if the server didn't ship its own arrays (e.g., Strata ships 60s).
        if srv.history_tok_s.is_empty() {
            let rate = srv
                .tok_s_live
                .or_else(|| if srv.state.is_busy() { srv.tok_s_mean } else { None })
                .unwrap_or(0.0);
            push_capped(&mut hist.tok_s, rate);
            srv.history_tok_s = hist.tok_s.iter().copied().collect();
        }
        if srv.history_vram_pct.is_empty() {
            if let Some(pct) = srv.gpu.as_ref().and_then(GpuStats::vram_percent) {
                push_capped(&mut hist.vram_pct, pct);
                srv.history_vram_pct = hist.vram_pct.iter().copied().collect();
            }
        }
        if srv.history_gpu_util.is_empty() {
            if let Some(util) = srv.gpu.as_ref().and_then(|g| g.gpu_util_pct) {
                push_capped(&mut hist.gpu_util, util);
                srv.history_gpu_util = hist.gpu_util.iter().copied().collect();
            }
        }
    }

    servers.sort_by(|a, b| {
        b.state
            .is_busy()
            .cmp(&a.state.is_busy())
            .then_with(|| a.kind.sort_rank().cmp(&b.kind.sort_rank()))
            .then_with(|| a.port.cmp(&b.port))
    });

    let snap = LocalAiSnapshot {
        servers,
        host_gpu,
        host_history_vram_pct: state.host_vram_history.iter().copied().collect(),
        host_history_gpu_util: state.host_gpu_util_history.iter().copied().collect(),
        updated_at_epoch: now_epoch(),
    };
    state.snapshot = snap.clone();
    Some(snap)
}

pub fn format_bytes_gib(bytes: u64) -> String {
    let gib = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    if gib >= 100.0 {
        format!("{gib:.0} GiB")
    } else if gib >= 10.0 {
        format!("{gib:.1} GiB")
    } else if bytes >= 1024 * 1024 * 1024 {
        format!("{gib:.2} GiB")
    } else {
        let mib = bytes as f64 / (1024.0 * 1024.0);
        format!("{mib:.0} MiB")
    }
}

pub fn format_bytes_compact(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= GIB * 0.95 {
        let gib = bytes as f64 / GIB;
        if gib >= 100.0 {
            format!("{gib:.0}G")
        } else {
            format!("{gib:.1}G")
        }
    } else {
        let mib = bytes as f64 / MIB;
        format!("{mib:.0}M")
    }
}

pub fn format_tok_s(v: f64) -> String {
    if !v.is_finite() || v <= 0.0 {
        return "0".to_string();
    }
    if v >= 1000.0 {
        format!("{:.1}K", v / 1000.0)
    } else if v >= 100.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

pub fn format_tokens(n: u64) -> String {
    crate::usage::format_tokens(n)
}

pub fn vram_level_class(pct: f64) -> &'static str {
    if pct >= 95.0 {
        "crit"
    } else if pct >= 80.0 {
        "warn"
    } else {
        "ok"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_normalization_and_port_extraction() {
        assert_eq!(
            normalize_endpoint_url("  http://127.0.0.1:8080/  ").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(
            normalize_endpoint_url("HTTPS://localhost:11434///").as_deref(),
            Some("https://localhost:11434")
        );
        assert_eq!(normalize_endpoint_url(""), None);
        assert_eq!(normalize_endpoint_url("ftp://127.0.0.1:8080"), None);
        assert_eq!(normalize_endpoint_url("http://user:pass@127.0.0.1:8080"), None);
        assert_eq!(normalize_endpoint_url("http://127.0.0.1:8080?x=1"), None);
        assert_eq!(normalize_endpoint_url("http://127.0.0.1:8080\n"), None);

        assert_eq!(extract_port("http://127.0.0.1:8080"), 8080);
        assert_eq!(extract_port("http://[::1]:11434"), 11434);
        assert_eq!(extract_port("https://example.local"), 443);
        assert_eq!(extract_port("http://example.local"), 80);
    }

    #[test]
    fn formatting_helpers_and_vram_thresholds() {
        assert_eq!(format_bytes_compact(16 * 1024 * 1024 * 1024), "16.0G");
        assert_eq!(format_bytes_compact(512 * 1024 * 1024), "512M");
        assert_eq!(format_bytes_gib(15_023 * 1024 * 1024), "14.7 GiB");
        assert_eq!(format_tok_s(76.78), "76.8");
        assert_eq!(format_tok_s(1544.2), "1.5K");
        assert_eq!(format_tok_s(125.4), "125");
        assert_eq!(vram_level_class(70.0), "ok");
        assert_eq!(vram_level_class(88.0), "warn");
        assert_eq!(vram_level_class(96.5), "crit");
    }
}
