//! Discovery, authentication lookup, and telemetry adapters for local AI servers.

use super::{
    extract_port, normalize_endpoint_url, now_epoch, ActivityState, GpuStats, LocalAiServer,
    RequestSample, ServerKind, HISTORY_LEN,
};
use reqwest::blocking::Client;
use reqwest::StatusCode;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

const DEFAULT_ENDPOINTS: &[&str] = &[
    "http://127.0.0.1:8080",
    "http://127.0.0.1:11434",
    "http://127.0.0.1:8000",
    "http://127.0.0.1:1234",
    "http://127.0.0.1:30000",
    "http://127.0.0.1:8081",
];

const MAX_CONFIG_JSON_BYTES: usize = 512 * 1024;
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

static HTTP_CLIENT: OnceLock<Option<Client>> = OnceLock::new();

fn http_client() -> Option<&'static Client> {
    HTTP_CLIENT
        .get_or_init(|| {
            let _ = rustls::crypto::ring::default_provider().install_default();
            Client::builder()
                .connect_timeout(Duration::from_millis(200))
                .timeout(Duration::from_millis(800))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .ok()
        })
        .as_ref()
}

pub(crate) struct CollectResult {
    pub servers: Vec<LocalAiServer>,
    pub host_gpu: Option<GpuStats>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct StrataReadyEntry {
    pub url: String,
    pub port: u16,
    pub pid: Option<u32>,
}

fn strata_state_dir() -> PathBuf {
    crate::state::home_dir().join(".local/state/strata")
}

fn valid_api_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn read_json_bounded(path: &Path) -> Option<Value> {
    let bytes =
        super_desktop::platform::fs::read_private_bounded(path, MAX_CONFIG_JSON_BYTES, false)
            .ok()?;
    let val: Value = serde_json::from_slice(&bytes).ok()?;
    val.is_object().then_some(val)
}

fn pid_is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// Discover live Strata runtime ready-files in `runtime_dir` (e.g. `~/.local/state/strata/runtime`).
pub(crate) fn discover_strata_ready_in(runtime_dir: &Path) -> Vec<StrataReadyEntry> {
    let Ok(entries) = std::fs::read_dir(runtime_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name().and_then(|n| n.to_str()).is_none_or(|n| !n.ends_with(".ready.json")) {
            continue;
        }
        let Some(val) = read_json_bounded(&path) else {
            continue;
        };
        let pid = val.get("pid").and_then(Value::as_u64).and_then(|p| u32::try_from(p).ok());
        if let Some(p) = pid {
            if !pid_is_alive(p) {
                continue;
            }
        }
        let port = val
            .get("bound_port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p > 0);
        let raw_url = val
            .get("api_url")
            .and_then(Value::as_str)
            .and_then(normalize_endpoint_url)
            .or_else(|| port.map(|p| format!("http://127.0.0.1:{p}")));
        if let Some(url) = raw_url {
            let resolved_port = port.unwrap_or_else(|| extract_port(&url));
            found.push(StrataReadyEntry {
                url,
                port: resolved_port,
                pid,
            });
        }
    }
    found
}

fn config_path_from_proc_cmdline(pid: u32) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let args: Vec<String> = raw
            .split(|b| *b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        for pair in args.windows(2) {
            if pair[0] == "--config" {
                let p = PathBuf::from(&pair[1]);
                if p.is_absolute() {
                    return Some(p);
                }
            }
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

/// Find a Strata API key from launch JSON files matching `port` (newest modified first).
pub(crate) fn strata_key_from_launch_dir(launch_dir: &Path, port: u16) -> Option<String> {
    let Ok(entries) = std::fs::read_dir(launch_dir) else {
        return None;
    };
    let mut candidates: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.ends_with(".json") || name.ends_with(".choices.json") {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        candidates.push((mtime, path));
    }
    candidates.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, path) in candidates {
        let Some(val) = read_json_bounded(&path) else {
            continue;
        };
        let cfg_port = val
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok());
        if cfg_port != Some(port) {
            continue;
        }
        if let Some(key) = val.get("api_key").and_then(Value::as_str).and_then(valid_api_key) {
            return Some(key);
        }
    }
    None
}

fn find_strata_api_key(port: u16, pid: Option<u32>, state_dir: &Path) -> Option<String> {
    if let Ok(env_key) = std::env::var("STRATA_API_KEY") {
        if let Some(k) = valid_api_key(&env_key) {
            return Some(k);
        }
    }
    if let Some(pid) = pid {
        if let Some(cfg_path) = config_path_from_proc_cmdline(pid) {
            if let Some(val) = read_json_bounded(&cfg_path) {
                if let Some(k) = val.get("api_key").and_then(Value::as_str).and_then(valid_api_key)
                {
                    return Some(k);
                }
            }
        }
    }
    if let Some(k) = strata_key_from_launch_dir(&state_dir.join("launch"), port) {
        return Some(k);
    }
    std::env::var("LOCAL_AI_API_KEY")
        .ok()
        .and_then(|s| valid_api_key(&s))
}

fn generic_api_key() -> Option<String> {
    std::env::var("LOCAL_AI_API_KEY")
        .ok()
        .and_then(|s| valid_api_key(&s))
}

enum HttpOutcome {
    Ok(String),
    Unauthorized,
    Failed,
}

fn http_get(client: &Client, url: &str, api_key: Option<&str>) -> HttpOutcome {
    let mut req = client.get(url);
    if let Some(key) = api_key {
        req = req.bearer_auth(key);
    }
    let Ok(resp) = req.send() else {
        return HttpOutcome::Failed;
    };
    let status = resp.status();
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return HttpOutcome::Unauthorized;
    }
    if !status.is_success() {
        return HttpOutcome::Failed;
    }
    let Ok(bytes) = resp.bytes() else {
        return HttpOutcome::Failed;
    };
    if bytes.len() > MAX_RESPONSE_BYTES {
        return HttpOutcome::Failed;
    }
    match String::from_utf8(bytes.to_vec()) {
        Ok(text) => HttpOutcome::Ok(text),
        Err(_) => HttpOutcome::Failed,
    }
}

fn http_get_json(client: &Client, url: &str, api_key: Option<&str>) -> Result<Value, StatusCode> {
    let mut req = client.get(url);
    if let Some(key) = api_key {
        req = req.bearer_auth(key);
    }
    let resp = req.send().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let status = resp.status();
    if !status.is_success() {
        return Err(status);
    }
    let bytes = resp.bytes().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(StatusCode::PAYLOAD_TOO_LARGE);
    }
    serde_json::from_slice(&bytes).map_err(|_| StatusCode::UNPROCESSABLE_ENTITY)
}

pub(crate) fn collect_snapshot(
    custom_endpoints: &[String],
    known_urls: &[String],
    do_full_discovery: bool,
) -> CollectResult {
    let Some(client) = http_client() else {
        return CollectResult {
            servers: Vec::new(),
            host_gpu: probe_host_gpu(),
        };
    };

    let state_dir = strata_state_dir();
    let strata_entries = discover_strata_ready_in(&state_dir.join("runtime"));
    let mut strata_pids: HashMap<String, Option<u32>> = HashMap::new();
    let mut candidates: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut push_candidate = |url: &str| {
        if let Some(norm) = normalize_endpoint_url(url) {
            if seen.insert(norm.clone()) {
                candidates.push(norm);
            }
        }
    };

    for entry in strata_entries {
        strata_pids.insert(entry.url.clone(), entry.pid);
        push_candidate(&entry.url);
    }
    for url in custom_endpoints {
        push_candidate(url);
    }
    for url in known_urls {
        push_candidate(url);
    }
    if do_full_discovery {
        for &url in DEFAULT_ENDPOINTS {
            push_candidate(url);
        }
    }

    let mut servers = Vec::new();
    for url in candidates {
        let port = extract_port(&url);
        let pid = strata_pids.get(&url).copied().flatten();
        if let Some(srv) = probe_endpoint(client, &url, port, pid, &state_dir) {
            servers.push(srv);
        }
    }

    let any_has_gpu = servers
        .iter()
        .any(|s| s.gpu.as_ref().is_some_and(|g| g.vram_total_bytes > 0));
    let host_gpu = if any_has_gpu { None } else { probe_host_gpu() };

    CollectResult { servers, host_gpu }
}

#[cfg(test)]
pub(crate) fn probe_endpoint_with_state_dir(
    client: &Client,
    base_url: &str,
    port: u16,
    pid: Option<u32>,
    state_dir: &Path,
) -> Option<LocalAiServer> {
    probe_endpoint(client, base_url, port, pid, state_dir)
}

fn probe_endpoint(
    client: &Client,
    base_url: &str,
    port: u16,
    pid: Option<u32>,
    state_dir: &Path,
) -> Option<LocalAiServer> {
    // 1. Probe /health (Strata, llama.cpp, vLLM, SGLang)
    let health_resp = client.get(format!("{base_url}/health")).send().ok();
    if let Some(resp) = health_resp {
        let status = resp.status();
        if status.is_success() {
            let body = resp.bytes().ok().and_then(|b| {
                (b.len() <= MAX_RESPONSE_BYTES)
                    .then(|| serde_json::from_slice::<Value>(&b).ok())
                    .flatten()
            });
            if let Some(ref health) = body {
                if health.get("service").and_then(Value::as_str) == Some("strata") {
                    let key = find_strata_api_key(port, pid, state_dir);
                    return Some(probe_strata(client, base_url, port, health, key.as_deref()));
                }
            }
            // Non-Strata /health returned 200: check llama.cpp, vLLM, SGLang, or generic.
            if let Some(srv) = probe_health_non_strata(client, base_url, port, body.as_ref()) {
                return Some(srv);
            }
        }
    }

    // 2. Probe Ollama (/api/ps + /api/tags)
    if let Ok(ps_val) = http_get_json(client, &format!("{base_url}/api/ps"), None) {
        if ps_val.get("models").is_some_and(Value::is_array) {
            let tags_val = http_get_json(client, &format!("{base_url}/api/tags"), None).ok();
            return Some(parse_ollama_ps(base_url, port, &ps_val, tags_val.as_ref()));
        }
    }

    let gen_key = generic_api_key();

    // 3. Probe LM Studio (/api/v0/models)
    if let Ok(lms_val) = http_get_json(client, &format!("{base_url}/api/v0/models"), gen_key.as_deref()) {
        if lms_val.get("data").is_some_and(Value::is_array) {
            return Some(parse_lmstudio_models(base_url, port, &lms_val));
        }
    }

    // 4. Probe /v1/models (vLLM, SGLang, LocalAI, OpenAI-compatible)
    if let Ok(models_val) = http_get_json(client, &format!("{base_url}/v1/models"), gen_key.as_deref()) {
        if let HttpOutcome::Ok(prom_text) = http_get(client, &format!("{base_url}/metrics"), gen_key.as_deref()) {
            if let Some(srv) = parse_prometheus_server(base_url, port, &prom_text, Some(&models_val), None, None) {
                return Some(srv);
            }
        }
        return Some(parse_openai_models(base_url, port, &models_val));
    } else if matches!(
        http_get(client, &format!("{base_url}/v1/models"), gen_key.as_deref()),
        HttpOutcome::Unauthorized
    ) {
        return Some(LocalAiServer {
            id: format!("compat@{base_url}"),
            kind: ServerKind::OpenAiCompat,
            base_url: base_url.to_string(),
            port,
            model: None,
            backend: None,
            arch: None,
            drafting: None,
            max_context: None,
            vram_experts: None,
            host_experts: None,
            state: ActivityState::AuthRequired,
            phase: None,
            auth_hint: Some("API key required — set LOCAL_AI_API_KEY".to_string()),
            active_requests: 0,
            queued_requests: 0,
            slots_total: None,
            slots_active: 0,
            kv_held_tokens: 0,
            kv_cache_pct: None,
            live_prompt_read: None,
            live_prompt_total: None,
            live_generated: None,
            tok_s_live: None,
            tok_s_mean: None,
            prefill_tok_s: None,
            total_requests: 0,
            total_prompt_tokens: 0,
            total_reused_tokens: 0,
            total_output_tokens: 0,
            total_prompt_ms: 0.0,
            total_decode_ms: 0.0,
            drafts_offered: 0,
            drafts_accepted: 0,
            gpu: None,
            history_tok_s: Vec::new(),
            history_vram_pct: Vec::new(),
            history_gpu_util: Vec::new(),
            recent_requests: Vec::new(),
            updated_at_epoch: now_epoch(),
        });
    }

    None
}

fn probe_strata(
    client: &Client,
    base_url: &str,
    port: u16,
    health: &Value,
    api_key: Option<&str>,
) -> LocalAiServer {
    match http_get_json(client, &format!("{base_url}/metrics"), api_key) {
        Ok(metrics) => parse_strata_metrics(base_url, port, &metrics),
        Err(status) => {
            let model = health
                .get("model")
                .and_then(Value::as_str)
                .map(|s| s.to_string());
            let max_context = health.get("max_context").and_then(Value::as_u64);
            let loaded = health.get("loaded").and_then(Value::as_bool).unwrap_or(true);
            let auth_needed = matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN);
            LocalAiServer {
                id: format!("strata@{base_url}"),
                kind: ServerKind::Strata,
                base_url: base_url.to_string(),
                port,
                model,
                backend: None,
                arch: health.get("family").and_then(Value::as_str).map(String::from),
                drafting: None,
                max_context,
                vram_experts: None,
                host_experts: None,
                state: if auth_needed {
                    ActivityState::AuthRequired
                } else if loaded {
                    ActivityState::Idle
                } else {
                    ActivityState::Unloaded
                },
                phase: None,
                auth_hint: if auth_needed {
                    Some("Strata API key required for live metrics — set STRATA_API_KEY".to_string())
                } else {
                    None
                },
                active_requests: 0,
                queued_requests: 0,
                slots_total: None,
                slots_active: 0,
                kv_held_tokens: 0,
                kv_cache_pct: None,
                live_prompt_read: None,
                live_prompt_total: None,
                live_generated: None,
                tok_s_live: None,
                tok_s_mean: None,
                prefill_tok_s: None,
                total_requests: 0,
                total_prompt_tokens: 0,
                total_reused_tokens: 0,
                total_output_tokens: 0,
                total_prompt_ms: 0.0,
                total_decode_ms: 0.0,
                drafts_offered: 0,
                drafts_accepted: 0,
                gpu: None,
                history_tok_s: Vec::new(),
                history_vram_pct: Vec::new(),
                history_gpu_util: Vec::new(),
                recent_requests: Vec::new(),
                updated_at_epoch: now_epoch(),
            }
        }
    }
}

fn probe_health_non_strata(
    client: &Client,
    base_url: &str,
    port: u16,
    health_body: Option<&Value>,
) -> Option<LocalAiServer> {
    let key = generic_api_key();
    let props = http_get_json(client, &format!("{base_url}/props"), key.as_deref()).ok();
    let slots = http_get_json(client, &format!("{base_url}/slots"), key.as_deref()).ok();
    let models = http_get_json(client, &format!("{base_url}/v1/models"), key.as_deref()).ok();
    let prom = match http_get(client, &format!("{base_url}/metrics"), key.as_deref()) {
        HttpOutcome::Ok(t) => Some(t),
        _ => None,
    };

    if let Some(ref prom_text) = prom {
        if let Some(srv) = parse_prometheus_server(
            base_url,
            port,
            prom_text,
            models.as_ref(),
            props.as_ref(),
            slots.as_ref(),
        ) {
            return Some(srv);
        }
    }

    if props.is_some() || slots.is_some() || health_body.is_some_and(|h| h.get("slots_idle").is_some() || h.get("status").is_some()) {
        return Some(parse_llamacpp_without_prom(
            base_url,
            port,
            health_body,
            props.as_ref(),
            slots.as_ref(),
            models.as_ref(),
        ));
    }

    models.as_ref().map(|m| parse_openai_models(base_url, port, m))
}

fn num_f64(v: &Value, key: &str) -> Option<f64> {
    v.get(key)
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
}

fn num_u64(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(Value::as_u64)
}

fn num_series(hist: &Value, key: &str) -> Vec<f64> {
    let Some(arr) = hist.get(key).and_then(Value::as_array) else {
        return Vec::new();
    };
    let start = arr.len().saturating_sub(HISTORY_LEN);
    arr[start..]
        .iter()
        .map(|item| {
            item.as_f64()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(0.0)
        })
        .collect()
}

/// Parse Strata's `GET /metrics` JSON payload.
pub(crate) fn parse_strata_metrics(base_url: &str, port: u16, root: &Value) -> LocalAiServer {
    let engine = root.get("engine").unwrap_or(&Value::Null);
    let live = root.get("live").unwrap_or(&Value::Null);
    let totals = root.get("totals").unwrap_or(&Value::Null);
    let hardware = root.get("hardware").unwrap_or(&Value::Null);
    let hardware_static = root.get("hardware_static").unwrap_or(&Value::Null);
    let history = root.get("history").unwrap_or(&Value::Null);

    let model = engine
        .get("model")
        .and_then(Value::as_str)
        .map(|s| s.trim_end_matches(".strata").to_string());
    let backend = engine.get("backend").and_then(Value::as_str).map(String::from);
    let arch = engine.get("arch").and_then(Value::as_str).map(String::from);
    let drafting = engine
        .get("drafting")
        .or_else(|| engine.get("spec"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && *s != "none")
        .map(String::from);
    let max_context = num_u64(engine, "max_context");
    let vram_experts = num_u64(engine, "vram_experts");
    let host_experts = num_u64(engine, "host_experts");

    let live_state_str = live.get("state").and_then(Value::as_str).unwrap_or("idle");
    let state = match live_state_str {
        "generating" => ActivityState::Generating,
        "reading" => ActivityState::ReadingPrompt,
        "unloaded" => ActivityState::Unloaded,
        _ => ActivityState::Idle,
    };
    let phase = live.get("phase").and_then(Value::as_str).map(String::from);
    let queued = num_u64(live, "queued").unwrap_or(0) as u32
        + num_u64(live, "waiting").unwrap_or(0) as u32;
    let running = num_u64(live, "running")
        .map(|n| n as u32)
        .unwrap_or(if state.is_busy() { 1 } else { 0 });

    let slots_arr = live.get("slots").and_then(Value::as_array);
    let slots_total = num_u64(live, "parallel")
        .or_else(|| num_u64(engine, "batch_slots"))
        .or_else(|| slots_arr.map(|a| a.len() as u64))
        .map(|n| n as u32);
    let mut slots_active = 0u32;
    let mut kv_held_tokens = 0u64;
    if let Some(arr) = slots_arr {
        for slot in arr {
            let st = slot.get("state").and_then(Value::as_str).unwrap_or("idle");
            if st != "idle" {
                slots_active += 1;
            }
            kv_held_tokens = kv_held_tokens.saturating_add(num_u64(slot, "held_tokens").unwrap_or(0));
        }
    }

    let live_prompt_read = num_u64(live, "prompt_read");
    let live_prompt_total = num_u64(live, "prompt_total").or_else(|| num_u64(live, "prompt_tokens"));
    let live_generated = num_u64(live, "generated");

    let tok_s_live = num_f64(live, "tok_s")
        .or_else(|| num_f64(hardware, "tok_s"))
        .filter(|v| *v > 0.0);
    let tok_s_mean = num_f64(live, "tok_s_mean")
        .or_else(|| num_f64(hardware, "tok_s_mean"))
        .filter(|v| *v > 0.0);
    let prefill_tok_s = num_f64(live, "prefill_tok_s_mean")
        .or_else(|| num_f64(hardware, "prefill_tok_s_mean"))
        .filter(|v| *v > 0.0);

    let total_requests = num_u64(totals, "requests").unwrap_or(0);
    let total_prompt_tokens = num_u64(totals, "prompt_tokens").unwrap_or(0);
    let total_reused_tokens = num_u64(totals, "reused").unwrap_or(0);
    let total_output_tokens = num_u64(totals, "output_tokens").unwrap_or(0);
    let total_prompt_ms = num_f64(totals, "prompt_ms").unwrap_or(0.0);
    let total_decode_ms = num_f64(totals, "decode_ms").unwrap_or(0.0);
    let drafts_offered = num_u64(totals, "drafts_offered").unwrap_or(0);
    let drafts_accepted = num_u64(totals, "drafts_accepted").unwrap_or(0);

    let vram_used = num_u64(hardware, "gpu_mem_used").unwrap_or(0);
    let vram_total = num_u64(hardware, "gpu_mem_total").unwrap_or(0);
    let gpu = if vram_total > 0 || hardware.get("gpu_util").is_some() {
        Some(GpuStats {
            name: hardware_static
                .get("gpu_name")
                .and_then(Value::as_str)
                .map(String::from),
            vram_used_bytes: vram_used,
            vram_total_bytes: vram_total,
            gpu_util_pct: num_f64(hardware, "gpu_util"),
            temp_c: num_f64(hardware, "gpu_temp"),
            power_w: num_f64(hardware, "gpu_power"),
            power_limit_w: num_f64(hardware, "gpu_power_limit"),
            ram_used_bytes: num_u64(hardware, "ram_used"),
            ram_total_bytes: num_u64(hardware, "ram_total"),
            cpu_pct: num_f64(hardware, "cpu"),
        })
    } else {
        None
    };

    let history_tok_s = num_series(history, "tok_s");
    let history_gpu_util = num_series(history, "gpu_util");
    let history_vram_pct = if vram_total > 0 {
        num_series(history, "gpu_mem_used")
            .into_iter()
            .map(|bytes| (bytes / vram_total as f64 * 100.0).clamp(0.0, 100.0))
            .collect()
    } else {
        Vec::new()
    };

    let recent_requests = root
        .get("requests")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .take(4)
                .map(|r| RequestSample {
                    prompt_tokens: num_u64(r, "prompt_tokens").unwrap_or(0),
                    reused_tokens: num_u64(r, "reused").unwrap_or(0),
                    output_tokens: num_u64(r, "output_tokens").unwrap_or(0),
                    decode_tok_s: num_f64(r, "decode_tok_s"),
                    duration_s: num_f64(r, "duration_s"),
                    finish: r.get("finish").and_then(Value::as_str).map(String::from),
                })
                .collect()
        })
        .unwrap_or_default();

    let kv_cache_pct = match (max_context, live_prompt_total, live_generated) {
        (Some(ctx), Some(pt), gen) if ctx > 0 && state.is_busy() => {
            let used = pt.saturating_add(gen.unwrap_or(0));
            Some((used as f64 / ctx as f64 * 100.0).clamp(0.0, 100.0))
        }
        _ => None,
    };

    LocalAiServer {
        id: format!("strata@{base_url}"),
        kind: ServerKind::Strata,
        base_url: base_url.to_string(),
        port,
        model,
        backend,
        arch,
        drafting,
        max_context,
        vram_experts,
        host_experts,
        state,
        phase,
        auth_hint: None,
        active_requests: running,
        queued_requests: queued,
        slots_total,
        slots_active,
        kv_held_tokens,
        kv_cache_pct,
        live_prompt_read,
        live_prompt_total,
        live_generated,
        tok_s_live,
        tok_s_mean,
        prefill_tok_s,
        total_requests,
        total_prompt_tokens,
        total_reused_tokens,
        total_output_tokens,
        total_prompt_ms,
        total_decode_ms,
        drafts_offered,
        drafts_accepted,
        gpu,
        history_tok_s,
        history_vram_pct,
        history_gpu_util,
        recent_requests,
        updated_at_epoch: now_epoch(),
    }
}

fn parse_prom_metrics(text: &str) -> (HashMap<String, f64>, Option<String>) {
    let mut map: HashMap<String, f64> = HashMap::new();
    let mut model_label: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(metric_part) = parts.next() else {
            continue;
        };
        let Some(val_str) = parts.next() else {
            continue;
        };
        let Ok(val) = val_str.parse::<f64>() else {
            continue;
        };
        if !val.is_finite() {
            continue;
        }
        let (name, labels) = match metric_part.split_once('{') {
            Some((n, l)) => (n, Some(l)),
            None => (metric_part, None),
        };
        if model_label.is_none() {
            if let Some(l) = labels {
                if let Some(idx) = l.find("model_name=\"") {
                    let rest = &l[idx + "model_name=\"".len()..];
                    if let Some(end) = rest.find('"') {
                        let m = &rest[..end];
                        if !m.is_empty() {
                            model_label = Some(m.to_string());
                        }
                    }
                }
            }
        }
        // Sum multi-label instances for counters/gauges if repeated.
        *map.entry(name.to_string()).or_insert(0.0) += val;
    }
    (map, model_label)
}

fn first_openai_model(models: Option<&Value>) -> (Option<String>, Option<u64>) {
    let Some(first) = models
        .and_then(|m| m.get("data"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
    else {
        return (None, None);
    };
    let name = first.get("id").and_then(Value::as_str).map(String::from);
    let ctx = first.get("max_model_len").and_then(Value::as_u64);
    (name, ctx)
}

fn model_basename(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
        .to_string()
}

pub(crate) fn parse_prometheus_server(
    base_url: &str,
    port: u16,
    prom_text: &str,
    models: Option<&Value>,
    props: Option<&Value>,
    slots: Option<&Value>,
) -> Option<LocalAiServer> {
    let (metrics, prom_model) = parse_prom_metrics(prom_text);
    let has_llamacpp = metrics.keys().any(|k| k.starts_with("llamacpp:"));
    let has_vllm = metrics.keys().any(|k| k.starts_with("vllm:"));
    let has_sglang = metrics.keys().any(|k| k.starts_with("sglang:"));

    let kind = if has_llamacpp {
        ServerKind::LlamaCpp
    } else if has_sglang {
        ServerKind::Sglang
    } else if has_vllm {
        ServerKind::Vllm
    } else {
        return None;
    };

    let (openai_model, openai_ctx) = first_openai_model(models);
    let props_model = props
        .and_then(|p| {
            p.get("model_alias")
                .or_else(|| p.get("model_path"))
                .and_then(Value::as_str)
        })
        .map(model_basename);
    let props_ctx = props
        .and_then(|p| p.get("default_generation_settings"))
        .and_then(|g| g.get("n_ctx"))
        .and_then(Value::as_u64);
    let props_slots = props.and_then(|p| p.get("total_slots")).and_then(Value::as_u64);

    let model = props_model.or(openai_model).or(prom_model);
    let max_context = props_ctx.or(openai_ctx);

    let (slots_total, slots_active) = if let Some(arr) = slots.and_then(Value::as_array) {
        let active = arr
            .iter()
            .filter(|s| s.get("is_processing").and_then(Value::as_bool) == Some(true))
            .count() as u32;
        (Some(arr.len() as u32), active)
    } else {
        (props_slots.map(|n| n as u32), 0)
    };

    match kind {
        ServerKind::LlamaCpp => {
            let processing = metrics
                .get("llamacpp:requests_processing")
                .copied()
                .unwrap_or(slots_active as f64)
                .round() as u32;
            let queued = metrics
                .get("llamacpp:requests_deferred")
                .copied()
                .unwrap_or(0.0)
                .round() as u32;
            let tok_s_live = metrics
                .get("llamacpp:predicted_tokens_seconds")
                .copied()
                .filter(|v| *v > 0.0);
            let prefill_tok_s = metrics
                .get("llamacpp:prompt_tokens_seconds")
                .copied()
                .filter(|v| *v > 0.0);
            let prompt_tokens = metrics
                .get("llamacpp:prompt_tokens_total")
                .copied()
                .unwrap_or(0.0) as u64;
            let reused_tokens = metrics
                .get("llamacpp:prompt_tokens_cached_total")
                .copied()
                .unwrap_or(0.0) as u64;
            let output_tokens = metrics
                .get("llamacpp:tokens_predicted_total")
                .copied()
                .unwrap_or(0.0) as u64;
            let prompt_ms = metrics
                .get("llamacpp:prompt_seconds_total")
                .copied()
                .unwrap_or(0.0)
                * 1000.0;
            let decode_ms = metrics
                .get("llamacpp:tokens_predicted_seconds_total")
                .copied()
                .unwrap_or(0.0)
                * 1000.0;
            let kv_pct = metrics
                .get("llamacpp:kv_cache_usage_ratio")
                .copied()
                .map(|r| (r * 100.0).clamp(0.0, 100.0));

            let state = if processing > 0 || slots_active > 0 {
                ActivityState::Generating
            } else {
                ActivityState::Idle
            };

            Some(LocalAiServer {
                id: format!("llamacpp@{base_url}"),
                kind,
                base_url: base_url.to_string(),
                port,
                model,
                backend: Some("llama.cpp".to_string()),
                arch: None,
                drafting: None,
                max_context,
                vram_experts: None,
                host_experts: None,
                state,
                phase: None,
                auth_hint: None,
                active_requests: processing.max(slots_active),
                queued_requests: queued,
                slots_total,
                slots_active: slots_active.max(processing),
                kv_held_tokens: 0,
                kv_cache_pct: kv_pct,
                live_prompt_read: None,
                live_prompt_total: None,
                live_generated: None,
                tok_s_live,
                tok_s_mean: None,
                prefill_tok_s,
                total_requests: 0,
                total_prompt_tokens: prompt_tokens.saturating_add(reused_tokens),
                total_reused_tokens: reused_tokens,
                total_output_tokens: output_tokens,
                total_prompt_ms: prompt_ms,
                total_decode_ms: decode_ms,
                drafts_offered: 0,
                drafts_accepted: 0,
                gpu: None,
                history_tok_s: Vec::new(),
                history_vram_pct: Vec::new(),
                history_gpu_util: Vec::new(),
                recent_requests: Vec::new(),
                updated_at_epoch: now_epoch(),
            })
        }
        ServerKind::Vllm => {
            let running = metrics
                .get("vllm:num_requests_running")
                .copied()
                .unwrap_or(0.0)
                .round() as u32;
            let waiting = metrics
                .get("vllm:num_requests_waiting")
                .copied()
                .unwrap_or(0.0)
                .round() as u32;
            let kv_pct = metrics
                .get("vllm:kv_cache_usage_perc")
                .or_else(|| metrics.get("vllm:gpu_cache_usage_perc"))
                .copied()
                .map(|r| {
                    let pct = if r <= 1.0 { r * 100.0 } else { r };
                    pct.clamp(0.0, 100.0)
                });
            let prompt_tokens = metrics
                .get("vllm:prompt_tokens_total")
                .copied()
                .unwrap_or(0.0) as u64;
            let reused_tokens = metrics
                .get("vllm:prefix_cache_hits_total")
                .copied()
                .unwrap_or(0.0) as u64;
            let output_tokens = metrics
                .get("vllm:generation_tokens_total")
                .copied()
                .unwrap_or(0.0) as u64;
            let requests = metrics
                .get("vllm:request_success_total")
                .copied()
                .unwrap_or(0.0) as u64;
            let tok_s_live = metrics
                .get("vllm:avg_generation_throughput_toks_per_s")
                .copied()
                .filter(|v| *v > 0.0);
            let prefill_tok_s = metrics
                .get("vllm:avg_prompt_throughput_toks_per_s")
                .copied()
                .filter(|v| *v > 0.0);
            let drafts_offered = metrics
                .get("vllm:spec_decode_num_draft_tokens_total")
                .copied()
                .unwrap_or(0.0) as u64;
            let drafts_accepted = metrics
                .get("vllm:spec_decode_num_accepted_tokens_total")
                .copied()
                .unwrap_or(0.0) as u64;

            Some(LocalAiServer {
                id: format!("vllm@{base_url}"),
                kind,
                base_url: base_url.to_string(),
                port,
                model,
                backend: Some("vLLM".to_string()),
                arch: None,
                drafting: None,
                max_context,
                vram_experts: None,
                host_experts: None,
                state: if running > 0 {
                    ActivityState::Generating
                } else {
                    ActivityState::Idle
                },
                phase: None,
                auth_hint: None,
                active_requests: running,
                queued_requests: waiting,
                slots_total: None,
                slots_active: running,
                kv_held_tokens: 0,
                kv_cache_pct: kv_pct,
                live_prompt_read: None,
                live_prompt_total: None,
                live_generated: None,
                tok_s_live,
                tok_s_mean: None,
                prefill_tok_s,
                total_requests: requests,
                total_prompt_tokens: prompt_tokens,
                total_reused_tokens: reused_tokens,
                total_output_tokens: output_tokens,
                total_prompt_ms: 0.0,
                total_decode_ms: 0.0,
                drafts_offered,
                drafts_accepted,
                gpu: None,
                history_tok_s: Vec::new(),
                history_vram_pct: Vec::new(),
                history_gpu_util: Vec::new(),
                recent_requests: Vec::new(),
                updated_at_epoch: now_epoch(),
            })
        }
        ServerKind::Sglang => {
            let running = metrics
                .get("sglang:num_running_reqs")
                .copied()
                .unwrap_or(0.0)
                .round() as u32;
            let waiting = metrics
                .get("sglang:num_queue_reqs")
                .copied()
                .unwrap_or(0.0)
                .round() as u32;
            let tok_s_live = metrics
                .get("sglang:gen_throughput")
                .copied()
                .filter(|v| *v > 0.0);
            let kv_pct = metrics
                .get("sglang:token_usage")
                .copied()
                .map(|r| {
                    let pct = if r <= 1.0 { r * 100.0 } else { r };
                    pct.clamp(0.0, 100.0)
                });
            let prompt_tokens = metrics
                .get("sglang:prompt_tokens_total")
                .copied()
                .unwrap_or(0.0) as u64;
            let output_tokens = metrics
                .get("sglang:generation_tokens_total")
                .copied()
                .unwrap_or(0.0) as u64;
            Some(LocalAiServer {
                id: format!("sglang@{base_url}"),
                kind,
                base_url: base_url.to_string(),
                port,
                model,
                backend: Some("SGLang".to_string()),
                arch: None,
                drafting: None,
                max_context,
                vram_experts: None,
                host_experts: None,
                state: if running > 0 {
                    ActivityState::Generating
                } else {
                    ActivityState::Idle
                },
                phase: None,
                auth_hint: None,
                active_requests: running,
                queued_requests: waiting,
                slots_total: None,
                slots_active: running,
                kv_held_tokens: 0,
                kv_cache_pct: kv_pct,
                live_prompt_read: None,
                live_prompt_total: None,
                live_generated: None,
                tok_s_live,
                tok_s_mean: None,
                prefill_tok_s: None,
                total_requests: 0,
                total_prompt_tokens: prompt_tokens,
                total_reused_tokens: 0,
                total_output_tokens: output_tokens,
                total_prompt_ms: 0.0,
                total_decode_ms: 0.0,
                drafts_offered: 0,
                drafts_accepted: 0,
                gpu: None,
                history_tok_s: Vec::new(),
                history_vram_pct: Vec::new(),
                history_gpu_util: Vec::new(),
                recent_requests: Vec::new(),
                updated_at_epoch: now_epoch(),
            })
        }
        _ => None,
    }
}

fn parse_llamacpp_without_prom(
    base_url: &str,
    port: u16,
    health: Option<&Value>,
    props: Option<&Value>,
    slots: Option<&Value>,
    models: Option<&Value>,
) -> LocalAiServer {
    let (openai_model, _) = first_openai_model(models);
    let model = props
        .and_then(|p| {
            p.get("model_alias")
                .or_else(|| p.get("model_path"))
                .and_then(Value::as_str)
        })
        .map(model_basename)
        .or(openai_model);
    let max_context = props
        .and_then(|p| p.get("default_generation_settings"))
        .and_then(|g| g.get("n_ctx"))
        .and_then(Value::as_u64);
    let slots_arr = slots.and_then(Value::as_array);
    let slots_total = slots_arr
        .map(|a| a.len() as u32)
        .or_else(|| props.and_then(|p| p.get("total_slots")).and_then(Value::as_u64).map(|n| n as u32));
    let slots_active = slots_arr
        .map(|a| {
            a.iter()
                .filter(|s| s.get("is_processing").and_then(Value::as_bool) == Some(true))
                .count() as u32
        })
        .unwrap_or_else(|| {
            health
                .and_then(|h| h.get("slots_processing"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32
        });
    LocalAiServer {
        id: format!("llamacpp@{base_url}"),
        kind: ServerKind::LlamaCpp,
        base_url: base_url.to_string(),
        port,
        model,
        backend: Some("llama.cpp".to_string()),
        arch: None,
        drafting: None,
        max_context,
        vram_experts: None,
        host_experts: None,
        state: if slots_active > 0 {
            ActivityState::Generating
        } else {
            ActivityState::Idle
        },
        phase: None,
        auth_hint: None,
        active_requests: slots_active,
        queued_requests: 0,
        slots_total,
        slots_active,
        kv_held_tokens: 0,
        kv_cache_pct: None,
        live_prompt_read: None,
        live_prompt_total: None,
        live_generated: None,
        tok_s_live: None,
        tok_s_mean: None,
        prefill_tok_s: None,
        total_requests: 0,
        total_prompt_tokens: 0,
        total_reused_tokens: 0,
        total_output_tokens: 0,
        total_prompt_ms: 0.0,
        total_decode_ms: 0.0,
        drafts_offered: 0,
        drafts_accepted: 0,
        gpu: None,
        history_tok_s: Vec::new(),
        history_vram_pct: Vec::new(),
        history_gpu_util: Vec::new(),
        recent_requests: Vec::new(),
        updated_at_epoch: now_epoch(),
    }
}

/// Parse Ollama's `GET /api/ps` (and optional `/api/tags`).
pub(crate) fn parse_ollama_ps(
    base_url: &str,
    port: u16,
    ps: &Value,
    tags: Option<&Value>,
) -> LocalAiServer {
    let running = ps.get("models").and_then(Value::as_array);
    let first = running.and_then(|a| a.first());
    let model = first
        .and_then(|m| m.get("name").or_else(|| m.get("model")).and_then(Value::as_str))
        .map(String::from)
        .or_else(|| {
            tags.and_then(|t| t.get("models"))
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|m| m.get("name").and_then(Value::as_str))
                .map(String::from)
        });
    let max_context = first.and_then(|m| m.get("context_length")).and_then(Value::as_u64);
    let quant = first
        .and_then(|m| m.get("details"))
        .and_then(|d| d.get("quantization_level"))
        .and_then(Value::as_str)
        .map(String::from);
    let size_vram: u64 = running
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("size_vram").and_then(Value::as_u64))
        .sum();
    let loaded_count = running.map(|a| a.len() as u32).unwrap_or(0);
    let state = if loaded_count > 0 {
        ActivityState::Idle
    } else {
        ActivityState::Unloaded
    };
    let backend = match (quant, size_vram > 0) {
        (Some(q), true) => Some(format!("Ollama · {q} · {} VRAM", super::format_bytes_compact(size_vram))),
        (Some(q), false) => Some(format!("Ollama · {q}")),
        (None, true) => Some(format!("Ollama · {} VRAM", super::format_bytes_compact(size_vram))),
        (None, false) => Some("Ollama".to_string()),
    };

    LocalAiServer {
        id: format!("ollama@{base_url}"),
        kind: ServerKind::Ollama,
        base_url: base_url.to_string(),
        port,
        model,
        backend,
        arch: None,
        drafting: None,
        max_context,
        vram_experts: None,
        host_experts: None,
        state,
        phase: None,
        auth_hint: None,
        active_requests: loaded_count,
        queued_requests: 0,
        slots_total: None,
        slots_active: loaded_count,
        kv_held_tokens: 0,
        kv_cache_pct: None,
        live_prompt_read: None,
        live_prompt_total: None,
        live_generated: None,
        tok_s_live: None,
        tok_s_mean: None,
        prefill_tok_s: None,
        total_requests: 0,
        total_prompt_tokens: 0,
        total_reused_tokens: 0,
        total_output_tokens: 0,
        total_prompt_ms: 0.0,
        total_decode_ms: 0.0,
        drafts_offered: 0,
        drafts_accepted: 0,
        gpu: None,
        history_tok_s: Vec::new(),
        history_vram_pct: Vec::new(),
        history_gpu_util: Vec::new(),
        recent_requests: Vec::new(),
        updated_at_epoch: now_epoch(),
    }
}

fn parse_lmstudio_models(base_url: &str, port: u16, root: &Value) -> LocalAiServer {
    let data = root.get("data").and_then(Value::as_array);
    let loaded = data
        .into_iter()
        .flatten()
        .find(|m| m.get("state").and_then(Value::as_str) == Some("loaded"));
    let first = loaded.or_else(|| data.and_then(|a| a.first()));
    let model = first
        .and_then(|m| m.get("id").and_then(Value::as_str))
        .map(String::from);
    let max_context = first
        .and_then(|m| m.get("loaded_context_length").or_else(|| m.get("max_context_length")))
        .and_then(Value::as_u64);
    let quant = first
        .and_then(|m| m.get("quantization"))
        .and_then(Value::as_str)
        .map(String::from);
    let state = if loaded.is_some() {
        ActivityState::Idle
    } else {
        ActivityState::Unloaded
    };

    LocalAiServer {
        id: format!("lmstudio@{base_url}"),
        kind: ServerKind::LmStudio,
        base_url: base_url.to_string(),
        port,
        model,
        backend: quant.map(|q| format!("LM Studio · {q}")),
        arch: first.and_then(|m| m.get("arch").and_then(Value::as_str)).map(String::from),
        drafting: None,
        max_context,
        vram_experts: None,
        host_experts: None,
        state,
        phase: None,
        auth_hint: None,
        active_requests: 0,
        queued_requests: 0,
        slots_total: None,
        slots_active: 0,
        kv_held_tokens: 0,
        kv_cache_pct: None,
        live_prompt_read: None,
        live_prompt_total: None,
        live_generated: None,
        tok_s_live: None,
        tok_s_mean: None,
        prefill_tok_s: None,
        total_requests: 0,
        total_prompt_tokens: 0,
        total_reused_tokens: 0,
        total_output_tokens: 0,
        total_prompt_ms: 0.0,
        total_decode_ms: 0.0,
        drafts_offered: 0,
        drafts_accepted: 0,
        gpu: None,
        history_tok_s: Vec::new(),
        history_vram_pct: Vec::new(),
        history_gpu_util: Vec::new(),
        recent_requests: Vec::new(),
        updated_at_epoch: now_epoch(),
    }
}

fn parse_openai_models(base_url: &str, port: u16, root: &Value) -> LocalAiServer {
    let first = root
        .get("data")
        .and_then(Value::as_array)
        .and_then(|a| a.first());
    let owned_by = first
        .and_then(|m| m.get("owned_by").and_then(Value::as_str))
        .unwrap_or("")
        .to_ascii_lowercase();
    let kind = if owned_by.contains("localai") {
        ServerKind::LocalAi
    } else if owned_by.contains("vllm") {
        ServerKind::Vllm
    } else if owned_by.contains("sglang") {
        ServerKind::Sglang
    } else if owned_by.contains("lmstudio") || port == 1234 {
        ServerKind::LmStudio
    } else if owned_by.contains("llamacpp") {
        ServerKind::LlamaCpp
    } else {
        ServerKind::OpenAiCompat
    };
    let model = first
        .and_then(|m| m.get("id").and_then(Value::as_str))
        .map(String::from);
    let max_context = first
        .and_then(|m| m.get("max_model_len"))
        .and_then(Value::as_u64);

    LocalAiServer {
        id: format!("{}@{base_url}", kind.short_label().to_ascii_lowercase()),
        kind,
        base_url: base_url.to_string(),
        port,
        model,
        backend: None,
        arch: None,
        drafting: None,
        max_context,
        vram_experts: None,
        host_experts: None,
        state: ActivityState::Idle,
        phase: None,
        auth_hint: None,
        active_requests: 0,
        queued_requests: 0,
        slots_total: None,
        slots_active: 0,
        kv_held_tokens: 0,
        kv_cache_pct: None,
        live_prompt_read: None,
        live_prompt_total: None,
        live_generated: None,
        tok_s_live: None,
        tok_s_mean: None,
        prefill_tok_s: None,
        total_requests: 0,
        total_prompt_tokens: 0,
        total_reused_tokens: 0,
        total_output_tokens: 0,
        total_prompt_ms: 0.0,
        total_decode_ms: 0.0,
        drafts_offered: 0,
        drafts_accepted: 0,
        gpu: None,
        history_tok_s: Vec::new(),
        history_vram_pct: Vec::new(),
        history_gpu_util: Vec::new(),
        recent_requests: Vec::new(),
        updated_at_epoch: now_epoch(),
    }
}

/// Parse `nvidia-smi --query-gpu=name,memory.used,memory.total,utilization.gpu,temperature.gpu,power.draw,power.limit --format=csv,noheader,nounits`.
pub(crate) fn parse_nvidia_smi_csv(csv: &str) -> Option<GpuStats> {
    let line = csv.lines().find(|l| !l.trim().is_empty())?;
    let cols: Vec<&str> = line.split(',').map(str::trim).collect();
    if cols.len() < 3 {
        return None;
    }
    let name = (!cols[0].is_empty()).then(|| cols[0].to_string());
    let used_mib = cols[1].parse::<f64>().ok()?;
    let total_mib = cols[2].parse::<f64>().ok()?;
    if !used_mib.is_finite() || !total_mib.is_finite() || total_mib <= 0.0 {
        return None;
    }
    let parse_opt = |idx: usize| -> Option<f64> {
        cols.get(idx)
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite())
    };
    Some(GpuStats {
        name,
        vram_used_bytes: (used_mib.max(0.0) * 1024.0 * 1024.0) as u64,
        vram_total_bytes: (total_mib * 1024.0 * 1024.0) as u64,
        gpu_util_pct: parse_opt(3),
        temp_c: parse_opt(4),
        power_w: parse_opt(5),
        power_limit_w: parse_opt(6),
        ram_used_bytes: None,
        ram_total_bytes: None,
        cpu_pct: None,
    })
}

pub(crate) fn probe_host_gpu() -> Option<GpuStats> {
    if let Ok(output) = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.used,memory.total,utilization.gpu,temperature.gpu,power.draw,power.limit",
            "--format=csv,noheader,nounits",
        ])
        .output()
    {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            if let Some(gpu) = parse_nvidia_smi_csv(&text) {
                return Some(gpu);
            }
        }
    }

    #[cfg(target_os = "linux")]
    if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
        for entry in entries.flatten() {
            let dev = entry.path().join("device");
            let used = std::fs::read_to_string(dev.join("mem_info_vram_used"))
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok());
            let total = std::fs::read_to_string(dev.join("mem_info_vram_total"))
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok());
            if let (Some(vram_used_bytes), Some(vram_total_bytes)) = (used, total) {
                if vram_total_bytes > 0 {
                    let gpu_util_pct = std::fs::read_to_string(dev.join("gpu_busy_percent"))
                        .ok()
                        .and_then(|s| s.trim().parse::<f64>().ok());
                    return Some(GpuStats {
                        name: Some("GPU".to_string()),
                        vram_used_bytes,
                        vram_total_bytes,
                        gpu_util_pct,
                        ..GpuStats::default()
                    });
                }
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn parses_full_strata_metrics_fixture() {
        let json = serde_json::json!({
            "engine": {
                "model": "Qwen4-35B-A3B-Compact.strata",
                "max_context": 131072,
                "backend": "cuda",
                "arch": "qwen4exp_q4_lite",
                "drafting": "mtp",
                "batch_slots": 3,
                "vram_experts": 8466,
                "host_experts": 1774
            },
            "live": {
                "state": "generating",
                "queued": 1,
                "waiting": 0,
                "running": 1,
                "prompt_tokens": 84979,
                "generated": 250,
                "max_tokens": 16384,
                "tok_s": 88.4,
                "tok_s_mean": 90.2,
                "prefill_tok_s_mean": 1544.2,
                "parallel": 3,
                "slots": [
                    {"slot": 0, "state": "generating", "held_tokens": 64260},
                    {"slot": 1, "state": "idle", "held_tokens": 103893}
                ]
            },
            "totals": {
                "requests": 39,
                "prompt_tokens": 1999827,
                "reused": 1607551,
                "output_tokens": 31777,
                "prompt_ms": 287547.8,
                "decode_ms": 516289.7,
                "drafts_offered": 1000,
                "drafts_accepted": 720
            },
            "hardware": {
                "gpu_util": 95,
                "gpu_mem_used": 16212885504u64,
                "gpu_mem_total": 17171480576u64,
                "gpu_temp": 57,
                "gpu_power": 179.18,
                "gpu_power_limit": 320.0,
                "ram_used": 18403123200u64,
                "ram_total": 67163602944u64,
                "cpu": 3.7
            },
            "hardware_static": {
                "gpu_name": "NVIDIA GeForce RTX 4080"
            },
            "history": {
                "tok_s": [null, 101.0, 88.4],
                "gpu_mem_used": [8585740288u64, 16212885504u64],
                "gpu_util": [40, 95]
            },
            "requests": [
                {
                    "prompt_tokens": 80363,
                    "reused": 77159,
                    "output_tokens": 933,
                    "decode_tok_s": 84.6,
                    "duration_s": 13.6,
                    "finish": "stop"
                }
            ]
        });

        let s = parse_strata_metrics("http://127.0.0.1:8080", 8080, &json);
        assert_eq!(s.kind, ServerKind::Strata);
        assert_eq!(s.model.as_deref(), Some("Qwen4-35B-A3B-Compact"));
        assert_eq!(s.state, ActivityState::Generating);
        assert_eq!(s.tok_s_live, Some(88.4));
        assert_eq!(s.total_tokens(), 1999827 + 31777);
        assert_eq!(s.slots_active, 1);
        assert_eq!(s.slots_total, Some(3));
        assert_eq!(s.kv_held_tokens, 64260 + 103893);
        assert_eq!(s.history_tok_s, vec![0.0, 101.0, 88.4]);
        assert!((s.history_vram_pct[0] - 50.0).abs() < 0.2);
        assert_eq!(s.recent_requests.len(), 1);
        assert_eq!(s.recent_requests[0].output_tokens, 933);
        let gpu = s.gpu.unwrap();
        assert_eq!(gpu.name.as_deref(), Some("NVIDIA GeForce RTX 4080"));
        assert!((gpu.vram_percent().unwrap() - 94.4).abs() < 0.2);
    }

    #[test]
    fn discovers_strata_ready_and_launch_key_in_temp_dir() {
        let root = std::env::temp_dir().join(format!("sd-strata-discover-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let runtime = root.join("runtime");
        let launch = root.join("launch");
        std::fs::create_dir_all(&runtime).unwrap();
        std::fs::create_dir_all(&launch).unwrap();

        let my_pid = std::process::id();
        std::fs::write(
            runtime.join("test.ready.json"),
            format!(
                r#"{{"api_url":"http://127.0.0.1:18080","bound_port":18080,"pid":{my_pid}}}"#
            ),
        )
        .unwrap();
        std::fs::write(
            runtime.join("dead.ready.json"),
            r#"{"api_url":"http://127.0.0.1:18081","bound_port":18081,"pid":99999999}"#,
        )
        .unwrap();
        std::fs::write(
            launch.join("compact.json"),
            r#"{"port":18080,"api_key":"sk-test-fixture-only"}"#,
        )
        .unwrap();

        let entries = discover_strata_ready_in(&runtime);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].url, "http://127.0.0.1:18080");
        assert_eq!(entries[0].port, 18080);

        let key = strata_key_from_launch_dir(&launch, 18080);
        assert_eq!(key.as_deref(), Some("sk-test-fixture-only"));
        assert_eq!(strata_key_from_launch_dir(&launch, 9999), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_llamacpp_vllm_ollama_and_nvidia_smi_fixtures() {
        let prom_llama = "\
# TYPE llamacpp:requests_processing gauge
llamacpp:requests_processing 1
llamacpp:requests_deferred 2
llamacpp:predicted_tokens_seconds 45.2
llamacpp:prompt_tokens_seconds 310.0
llamacpp:prompt_tokens_total 5000
llamacpp:prompt_tokens_cached_total 2000
llamacpp:tokens_predicted_total 650
llamacpp:kv_cache_usage_ratio 0.42
";
        let props = serde_json::json!({
            "model_path": "/models/qwen2.5-coder.gguf",
            "total_slots": 4,
            "default_generation_settings": {"n_ctx": 32768}
        });
        let srv = parse_prometheus_server(
            "http://127.0.0.1:8080",
            8080,
            prom_llama,
            None,
            Some(&props),
            None,
        )
        .unwrap();
        assert_eq!(srv.kind, ServerKind::LlamaCpp);
        assert_eq!(srv.model.as_deref(), Some("qwen2.5-coder.gguf"));
        assert_eq!(srv.state, ActivityState::Generating);
        assert_eq!(srv.tok_s_live, Some(45.2));
        assert_eq!(srv.total_tokens(), 7650);
        assert_eq!(srv.kv_cache_pct, Some(42.0));

        let prom_vllm = "\
vllm:num_requests_running{model_name=\"meta-llama/Llama-3\"} 2
vllm:num_requests_waiting{model_name=\"meta-llama/Llama-3\"} 1
vllm:kv_cache_usage_perc{model_name=\"meta-llama/Llama-3\"} 0.65
vllm:prompt_tokens_total{model_name=\"meta-llama/Llama-3\"} 10000
vllm:generation_tokens_total{model_name=\"meta-llama/Llama-3\"} 1200
";
        let vllm = parse_prometheus_server(
            "http://127.0.0.1:8000",
            8000,
            prom_vllm,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(vllm.kind, ServerKind::Vllm);
        assert_eq!(vllm.model.as_deref(), Some("meta-llama/Llama-3"));
        assert_eq!(vllm.active_requests, 2);
        assert_eq!(vllm.kv_cache_pct, Some(65.0));

        let ollama_ps = serde_json::json!({
            "models": [{
                "name": "qwen3:32b",
                "size_vram": 18_000_000_000u64,
                "context_length": 32768,
                "details": {"quantization_level": "Q4_K_M"}
            }]
        });
        let ollama = parse_ollama_ps("http://127.0.0.1:11434", 11434, &ollama_ps, None);
        assert_eq!(ollama.kind, ServerKind::Ollama);
        assert_eq!(ollama.model.as_deref(), Some("qwen3:32b"));
        assert_eq!(ollama.state, ActivityState::Idle);

        let gpu = parse_nvidia_smi_csv("NVIDIA GeForce RTX 4080, 15023, 16376, 99, 55.5, 166.6, 320.0\n")
            .unwrap();
        assert_eq!(gpu.name.as_deref(), Some("NVIDIA GeForce RTX 4080"));
        assert!((gpu.vram_percent().unwrap() - 91.7).abs() < 0.2);
        assert_eq!(gpu.gpu_util_pct, Some(99.0));
        assert_eq!(gpu.temp_c, Some(55.5));
    }

    #[test]
    fn probes_mock_strata_http_server_with_auth() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let root = std::env::temp_dir().join(format!("sd-mock-strata-{port}"));
        let _ = std::fs::remove_dir_all(&root);
        let launch = root.join("launch");
        std::fs::create_dir_all(&launch).unwrap();
        std::fs::write(
            launch.join("mock.json"),
            format!(r#"{{"port":{port},"api_key":"mock-secret-key"}}"#),
        )
        .unwrap();

        let handle = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.starts_with("GET /health ") {
                    let body = r#"{"status":"ok","service":"strata","model":"mock-model","max_context":65536,"loaded":true}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                } else if req.starts_with("GET /metrics ") && req.contains("Bearer mock-secret-key") {
                    let body = r#"{"engine":{"model":"mock-model.strata","max_context":65536},"live":{"state":"idle","queued":0,"running":0},"totals":{"requests":5,"prompt_tokens":1000,"reused":500,"output_tokens":200},"hardware":{"gpu_util":12,"gpu_mem_used":4000000000,"gpu_mem_total":16000000000},"hardware_static":{"gpu_name":"Mock GPU"},"history":{"tok_s":[0,12.5],"gpu_mem_used":[4000000000],"gpu_util":[12]},"requests":[]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                } else {
                    let body = r#"{"error":"unauthorized"}"#;
                    let resp = format!(
                        "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                }
            }
        });

        let client = http_client().unwrap();
        let url = format!("http://127.0.0.1:{port}");
        let srv = probe_endpoint_with_state_dir(client, &url, port, None, &root).unwrap();
        assert_eq!(srv.kind, ServerKind::Strata);
        assert_eq!(srv.model.as_deref(), Some("mock-model"));
        assert_eq!(srv.total_tokens(), 1200);
        assert_eq!(srv.state, ActivityState::Idle);

        handle.join().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    #[ignore = "probes live local AI servers on this machine (e.g., Strata on :8080)"]
    fn live_probe_local_strata() {
        let res = collect_snapshot(&[], &[], true);
        let strata = res
            .servers
            .iter()
            .find(|s| s.kind == ServerKind::Strata)
            .expect("expected live Strata server");
        println!(
            "Detected {} at {} | model={:?} | state={:?} | vram={}/{} | tok_s={:?} | mean_tok_s={:?} | total_tokens={} | hist_tok_s={}",
            strata.kind.label(),
            strata.base_url,
            strata.model,
            strata.state,
            strata.gpu.as_ref().map(|g| g.vram_used_bytes).unwrap_or(0),
            strata.gpu.as_ref().map(|g| g.vram_total_bytes).unwrap_or(0),
            strata.tok_s_live,
            strata.avg_decode_tok_s(),
            strata.total_tokens(),
            strata.history_tok_s.len(),
        );
        assert_ne!(strata.state, ActivityState::AuthRequired, "API key auto-discovery should authorize /metrics");
        assert!(strata.model.is_some());
        assert!(strata.gpu.as_ref().is_some_and(|g| g.vram_total_bytes > 0));
    }
}
