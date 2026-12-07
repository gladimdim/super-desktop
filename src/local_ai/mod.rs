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

    pub fn slug(self) -> &'static str {
        match self {
            Self::Strata => "strata",
            Self::LlamaCpp => "llama_cpp",
            Self::Ollama => "ollama",
            Self::Vllm => "vllm",
            Self::Sglang => "sglang",
            Self::LmStudio => "lm_studio",
            Self::LocalAi => "local_ai",
            Self::OpenAiCompat => "openai_compat",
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

    pub fn slug(self) -> &'static str {
        match self {
            Self::Generating => "generating",
            Self::ReadingPrompt => "reading_prompt",
            Self::Idle => "idle",
            Self::Unloaded => "unloaded",
            Self::AuthRequired => "auth_required",
            Self::Offline => "offline",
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

fn round1(v: f64) -> Option<f64> {
    v.is_finite().then(|| (v * 10.0).round() / 10.0)
}

fn round0(v: f64) -> Option<f64> {
    v.is_finite().then(|| v.round())
}

fn bridge_server_id(srv: &LocalAiServer) -> String {
    let without_scheme = srv
        .base_url
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(&srv.base_url);
    let authority = without_scheme.split('/').next().unwrap_or("");
    let host = if let Some(after) = authority.strip_prefix('[') {
        after.split(']').next().unwrap_or("")
    } else {
        authority
            .rsplit_once(':')
            .map(|(h, _)| h)
            .unwrap_or(authority)
    };
    let lower = host.to_ascii_lowercase();
    if matches!(lower.as_str(), "" | "127.0.0.1" | "localhost" | "::1") {
        format!("{}-{}", srv.kind.slug(), srv.port)
    } else {
        let sanitized: String = lower
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let trimmed = sanitized.trim_matches('_');
        let clean = if trimmed.is_empty() { "remote" } else { trimmed };
        format!("{}-{clean}-{}", srv.kind.slug(), srv.port)
    }
}

fn gpu_to_bridge_json(g: &GpuStats) -> serde_json::Value {
    serde_json::json!({
        "name": g.name,
        "vramUsedBytes": g.vram_used_bytes,
        "vramTotalBytes": g.vram_total_bytes,
        "vramPct": g.vram_percent().and_then(round1),
        "gpuUtilPct": g.gpu_util_pct.and_then(round0),
        "tempC": g.temp_c.and_then(round0),
        "powerW": g.power_w.and_then(round0),
        "powerLimitW": g.power_limit_w.and_then(round0),
        "ramUsedBytes": g.ram_used_bytes,
        "ramTotalBytes": g.ram_total_bytes,
        "cpuPct": g.cpu_pct.and_then(round1),
    })
}

/// Public, allowlisted Local AI snapshot for the phone bridge. Credentials, API
/// keys, endpoint URLs, and request histories are never serialized.
pub fn snapshot_to_bridge_json(snap: &LocalAiSnapshot) -> Option<serde_json::Value> {
    if snap.servers.is_empty() && snap.host_gpu.is_none() {
        return None;
    }
    let updated_at = if snap.updated_at_epoch > 0 {
        chrono::DateTime::from_timestamp(snap.updated_at_epoch, 0)
            .unwrap_or_else(chrono::Utc::now)
    } else {
        chrono::Utc::now()
    }
    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

    let servers: Vec<serde_json::Value> = snap
        .servers
        .iter()
        .map(|srv| {
            let draft_accept_pct = if srv.drafts_offered > 0 {
                round1((srv.drafts_accepted as f64 / srv.drafts_offered as f64 * 100.0).clamp(0.0, 100.0))
            } else {
                None
            };
            serde_json::json!({
                "id": bridge_server_id(srv),
                "kind": srv.kind.slug(),
                "label": srv.kind.label(),
                "port": srv.port,
                "model": srv.model,
                "state": srv.state.slug(),
                "stateLabel": srv.state.label(),
                "tokSpeedLive": srv.tok_s_live.and_then(round1),
                "tokSpeedAvg": srv.avg_decode_tok_s().and_then(round1),
                "prefillTokSpeed": srv.avg_prefill_tok_s().and_then(round1),
                "totalTokens": srv.total_tokens(),
                "promptTokens": srv.total_prompt_tokens,
                "outputTokens": srv.total_output_tokens,
                "totalRequests": srv.total_requests,
                "activeRequests": srv.active_requests,
                "queuedRequests": srv.queued_requests,
                "cacheReusePct": srv.cache_reuse_pct().and_then(round1),
                "kvCachePct": srv.kv_cache_pct.and_then(round1),
                "kvHeldTokens": srv.kv_held_tokens,
                "maxContext": srv.max_context,
                "draftAcceptPct": draft_accept_pct,
                "gpu": srv.gpu.as_ref().map(gpu_to_bridge_json),
            })
        })
        .collect();

    Some(serde_json::json!({
        "updatedAt": updated_at,
        "servers": servers,
        "hostGpu": snap.host_gpu.as_ref().map(gpu_to_bridge_json),
    }))
}

/// Bridge-side Local AI telemetry for `GET /api/v1/harnesses` and its stream.
/// Triggers a background poll at most every 3 seconds while bridge consumers
/// are active without blocking the 1-second harness collector loop.
pub fn bridge_document() -> Option<serde_json::Value> {
    if cfg!(test) {
        return None;
    }
    let endpoints = crate::state::load_state().local_ai_endpoints;
    let should_poll = {
        let mut state = poller().lock().unwrap_or_else(|e| e.into_inner());
        if state.custom_endpoints != endpoints {
            state.custom_endpoints = endpoints;
            state.last_full_discovery = None;
        }
        !state.in_flight && state.last_poll.is_none_or(|t| t.elapsed().as_secs() >= 3)
    };
    if should_poll {
        let _ = std::thread::Builder::new()
            .name("bridge-local-ai".into())
            .spawn(|| {
                let _ = poll_if_needed(false);
            });
    }
    snapshot_to_bridge_json(&current_snapshot())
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

    fn sample_gpu() -> GpuStats {
        GpuStats {
            name: Some("RTX 4090".to_string()),
            vram_used_bytes: 15_032_385_536,
            vram_total_bytes: 17_179_869_184,
            gpu_util_pct: Some(87.6),
            temp_c: Some(68.4),
            power_w: Some(244.7),
            power_limit_w: Some(450.0),
            ram_used_bytes: Some(32_212_254_720),
            ram_total_bytes: Some(68_719_476_736),
            cpu_pct: Some(14.36),
        }
    }

    fn sample_server(kind: ServerKind, base_url: &str, port: u16) -> LocalAiServer {
        LocalAiServer {
            id: format!("{}@{base_url}", kind.slug()),
            kind,
            base_url: base_url.to_string(),
            port,
            model: Some("Qwen4-35B-A3B".to_string()),
            backend: Some("CUDA".to_string()),
            arch: None,
            drafting: None,
            max_context: Some(131_072),
            vram_experts: None,
            host_experts: None,
            state: ActivityState::Generating,
            phase: None,
            auth_hint: Some("secret-hint".to_string()),
            active_requests: 1,
            queued_requests: 2,
            slots_total: Some(4),
            slots_active: 1,
            kv_held_tokens: 16_384,
            kv_cache_pct: Some(41.24),
            live_prompt_read: None,
            live_prompt_total: None,
            live_generated: None,
            tok_s_live: Some(76.84),
            tok_s_mean: Some(72.16),
            prefill_tok_s: Some(1_120.44),
            total_requests: 42,
            total_prompt_tokens: 120_000,
            total_reused_tokens: 81_600,
            total_output_tokens: 34_500,
            total_prompt_ms: 0.0,
            total_decode_ms: 0.0,
            drafts_offered: 200,
            drafts_accepted: 151,
            gpu: Some(sample_gpu()),
            history_tok_s: vec![],
            history_vram_pct: vec![],
            history_gpu_util: vec![],
            recent_requests: vec![],
            updated_at_epoch: 1_765_122_366,
        }
    }

    #[test]
    fn bridge_json_omits_empty_snapshot() {
        assert!(snapshot_to_bridge_json(&LocalAiSnapshot::default()).is_none());
    }

    #[test]
    fn bridge_json_serializes_servers_rounded_without_urls_or_secrets() {
        let snap = LocalAiSnapshot {
            servers: vec![
                sample_server(ServerKind::Strata, "http://127.0.0.1:8080", 8080),
                sample_server(ServerKind::Ollama, "http://gpu.box:11434", 11434),
            ],
            host_gpu: Some(sample_gpu()),
            host_history_vram_pct: vec![],
            host_history_gpu_util: vec![],
            updated_at_epoch: 1_765_122_366,
        };
        let json = snapshot_to_bridge_json(&snap).expect("non-empty snapshot");
        let text = json.to_string();
        assert!(!text.contains("127.0.0.1"));
        assert!(!text.contains("gpu.box"));
        assert!(!text.contains("secret-hint"));
        assert_eq!(json["updatedAt"], "2025-12-07T15:46:06Z");

        let s0 = &json["servers"][0];
        assert_eq!(s0["id"], "strata-8080");
        assert!(!s0["id"].as_str().unwrap().contains('/'));
        assert!(!s0["id"].as_str().unwrap().contains('|'));
        assert_eq!(s0["kind"], "strata");
        assert_eq!(s0["label"], "Strata");
        assert_eq!(s0["state"], "generating");
        assert_eq!(s0["stateLabel"], "Generating");
        assert_eq!(s0["tokSpeedLive"], 76.8);
        assert_eq!(s0["tokSpeedAvg"], 72.2);
        assert_eq!(s0["prefillTokSpeed"], 1120.4);
        assert_eq!(s0["totalTokens"], 154_500);
        assert_eq!(s0["cacheReusePct"], 68.0);
        assert_eq!(s0["kvCachePct"], 41.2);
        assert_eq!(s0["draftAcceptPct"], 75.5);
        assert_eq!(s0["gpu"]["vramPct"], 87.5);
        assert_eq!(s0["gpu"]["gpuUtilPct"], 88.0);
        assert_eq!(s0["gpu"]["tempC"], 68.0);
        assert_eq!(s0["gpu"]["powerW"], 245.0);
        assert_eq!(s0["gpu"]["cpuPct"], 14.4);

        let s1 = &json["servers"][1];
        assert_eq!(s1["id"], "ollama-gpu_box-11434");
        assert!(!s1["id"].as_str().unwrap().contains('/'));
        assert!(!s1["id"].as_str().unwrap().contains('|'));
    }

    #[test]
    fn bridge_json_supports_host_gpu_only_snapshot() {
        let snap = LocalAiSnapshot {
            servers: vec![],
            host_gpu: Some(sample_gpu()),
            host_history_vram_pct: vec![],
            host_history_gpu_util: vec![],
            updated_at_epoch: 1_765_122_366,
        };
        let json = snapshot_to_bridge_json(&snap).expect("hostGpu snapshot");
        assert_eq!(json["servers"].as_array().unwrap().len(), 0);
        assert_eq!(json["hostGpu"]["name"], "RTX 4090");
        assert_eq!(json["hostGpu"]["gpuUtilPct"], 88.0);
    }
}
