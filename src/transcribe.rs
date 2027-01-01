//! PC-side speech-to-text for recorded phone voice clips (`GET`/`POST /api/v1/transcribe`,
//! and inline voice transcription on `POST /api/v1/harnesses/<id>/attachment-prompt`).
//! Shells out cleanly without modifying user state; missing Whisper binaries fail closed.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const ROUTE: &str = "/api/v1/transcribe";
/// Maximum decoded audio upload (8 MiB — more than 4 minutes of 16 kHz mono WAV).
pub const MAX_AUDIO_BYTES: usize = 8 * 1024 * 1024;
/// Base64 JSON upload limit for `POST /api/v1/transcribe`.
pub const MAX_BODY: usize = MAX_AUDIO_BYTES / 3 * 4 + 4 + 4096;
pub const UPLOAD_DEADLINE: Duration = Duration::from_secs(60);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_OUTPUT_BYTES: u64 = 64 * 1024;

const MODEL_NAMES: &[&str] = &[
    "ggml-large-v3-turbo.bin",
    "ggml-small.bin",
    "ggml-base.bin",
    "ggml-medium.bin",
    "ggml-tiny.bin",
    "ggml-small.en.bin",
    "ggml-base.en.bin",
    "ggml-tiny.en.bin",
];

const FASTER_WHISPER_SCRIPT: &str = "\
import sys\n\
from faster_whisper import WhisperModel\n\
def run(dev):\n\
    m = WhisperModel(sys.argv[1], device=dev, compute_type='int8', local_files_only=True)\n\
    segs, _ = m.transcribe(sys.argv[2], vad_filter=True)\n\
    return ' '.join(s.text.strip() for s in segs if s.text.strip())\n\
try:\n\
    out = run('auto')\n\
except Exception:\n\
    out = run('cpu')\n\
sys.stdout.write(out + '\\n')\n";

pub fn route(path: &str) -> bool {
    path == ROUTE
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SttBackend {
    WhisperCli { bin: PathBuf, model: PathBuf },
    WhisperCtranslate2 { bin: PathBuf },
    OpenAiWhisper { bin: PathBuf },
    FasterWhisperPython { bin: PathBuf, model_dir: PathBuf },
    FasterWhisperUv { uv_bin: PathBuf, model_dir: PathBuf },
}

impl SttBackend {
    pub fn engine_name(&self) -> &'static str {
        match self {
            Self::WhisperCli { .. } => "whisper-cpp",
            Self::WhisperCtranslate2 { .. } => "whisper-ctranslate2",
            Self::OpenAiWhisper { .. } => "whisper",
            Self::FasterWhisperPython { .. } | Self::FasterWhisperUv { .. } => "faster-whisper",
        }
    }
}

pub fn looks_like_wav(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE"
}

fn find_whisper_model(env_model: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = env_model.filter(|p| p.is_file()) {
        return Some(path.to_path_buf());
    }
    let mut dirs = Vec::new();
    if let Some(xdg_data) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg_data).join("whisper"));
    }
    if let Some(xdg_cache) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg_cache).join("whisper"));
    }
    if let Some(home) = home {
        dirs.push(home.join(".local/share/whisper"));
        dirs.push(home.join(".cache/whisper"));
    }
    dirs.push(PathBuf::from("/usr/share/whisper.cpp"));
    dirs.push(PathBuf::from("/usr/share/whisper"));
    dirs.push(PathBuf::from("/usr/local/share/whisper"));
    dirs.push(PathBuf::from("/opt/homebrew/share/whisper.cpp"));
    dirs.push(PathBuf::from("/opt/homebrew/share/whisper"));
    for dir in &dirs {
        for name in MODEL_NAMES {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    for dir in &dirs {
        let Ok(entries) = fs::read_dir(dir) else { continue };
        let mut bins: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("ggml-") && n.ends_with(".bin"))
            })
            .collect();
        bins.sort();
        if let Some(first) = bins.into_iter().next() {
            return Some(first);
        }
    }
    None
}

fn faster_whisper_rank(repo_dir_name: &str) -> u8 {
    let lower = repo_dir_name.to_ascii_lowercase();
    let english_only = lower.ends_with(".en") || lower.contains(".en-");
    if english_only {
        return 20;
    }
    if lower.contains("turbo") {
        1
    } else if lower.contains("small") {
        2
    } else if lower.contains("medium") {
        3
    } else if lower.contains("base") {
        4
    } else if lower.contains("large") {
        5
    } else if lower.contains("tiny") {
        6
    } else {
        10
    }
}

pub fn find_faster_whisper_model_in(
    env_model: Option<&Path>,
    hub_dirs: &[PathBuf],
) -> Option<PathBuf> {
    if let Some(dir) = env_model.filter(|p| p.join("model.bin").is_file()) {
        return Some(dir.to_path_buf());
    }
    let mut candidates: Vec<(u8, String, PathBuf)> = Vec::new();
    for hub in hub_dirs {
        let Ok(entries) = fs::read_dir(hub) else { continue };
        for entry in entries.flatten() {
            let repo_path = entry.path();
            let Some(name) = repo_path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if !lower.starts_with("models--") || !lower.contains("faster-whisper") {
                continue;
            }
            let Ok(snaps) = fs::read_dir(repo_path.join("snapshots")) else {
                continue;
            };
            let mut valid_snaps: Vec<PathBuf> = snaps
                .flatten()
                .map(|s| s.path())
                .filter(|p| p.join("model.bin").is_file())
                .collect();
            valid_snaps.sort();
            if let Some(snap) = valid_snaps.pop() {
                candidates.push((faster_whisper_rank(name), name.to_string(), snap));
            }
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    candidates.into_iter().next().map(|(_, _, path)| path)
}

fn hf_hub_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(hub) = std::env::var_os("HF_HUB_CACHE").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(hub));
    }
    if let Some(hf_home) = std::env::var_os("HF_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(hf_home).join("hub"));
    }
    if let Some(xdg_cache) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg_cache).join("huggingface/hub"));
    }
    if let Some(home) = home {
        dirs.push(home.join(".cache/huggingface/hub"));
    }
    dirs
}

fn probe_faster_whisper_import(bin: &Path, via_uv: bool) -> bool {
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, bool), bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (bin.to_path_buf(), via_uv);
    if let Ok(guard) = cache.lock() {
        if let Some(&cached) = guard.get(&key) {
            return cached;
        }
    }
    let mut cmd = Command::new(bin);
    if via_uv {
        cmd.args([
            "run",
            "--offline",
            "--no-project",
            "--with",
            "faster-whisper",
            "python3",
            "-c",
            "import faster_whisper",
        ]);
    } else {
        cmd.args(["-c", "import faster_whisper"]);
    }
    cmd.env("HF_HUB_OFFLINE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let ok = match cmd.spawn() {
        Ok(mut child) => {
            let pgid = child.id() as libc::pid_t;
            let started = Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status.success(),
                    Ok(None) if started.elapsed() >= Duration::from_secs(5) => {
                        unsafe { libc::kill(-pgid, libc::SIGKILL) };
                        let _ = child.kill();
                        let _ = child.wait();
                        break false;
                    }
                    Ok(None) => std::thread::sleep(Duration::from_millis(15)),
                    Err(_) => {
                        unsafe { libc::kill(-pgid, libc::SIGKILL) };
                        let _ = child.kill();
                        let _ = child.wait();
                        break false;
                    }
                }
            }
        }
        Err(_) => false,
    };
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, ok);
    }
    ok
}

pub fn detect_backend_full(
    which: &dyn Fn(&str) -> Option<PathBuf>,
    env_model: Option<&Path>,
    home: Option<&Path>,
    faster_model: Option<&Path>,
    can_import_faster_whisper: &dyn Fn(&Path, bool) -> bool,
) -> Option<SttBackend> {
    if let Some(bin) = which("whisper-cli").or_else(|| which("whisper-cpp")) {
        if let Some(model) = find_whisper_model(env_model, home) {
            return Some(SttBackend::WhisperCli { bin, model });
        }
    }
    if let Some(bin) = which("whisper-ctranslate2") {
        return Some(SttBackend::WhisperCtranslate2 { bin });
    }
    if let Some(bin) = which("whisper") {
        return Some(SttBackend::OpenAiWhisper { bin });
    }
    if let Some(model_dir) = faster_model {
        if let Some(py) = which("python3") {
            if can_import_faster_whisper(&py, false) {
                return Some(SttBackend::FasterWhisperPython {
                    bin: py,
                    model_dir: model_dir.to_path_buf(),
                });
            }
        }
        if let Some(uv_bin) = which("uv") {
            if can_import_faster_whisper(&uv_bin, true) {
                return Some(SttBackend::FasterWhisperUv {
                    uv_bin,
                    model_dir: model_dir.to_path_buf(),
                });
            }
        }
    }
    None
}

#[cfg(test)]
pub fn detect_backend_with(
    which: &dyn Fn(&str) -> Option<PathBuf>,
    env_model: Option<&Path>,
    home: Option<&Path>,
) -> Option<SttBackend> {
    detect_backend_full(which, env_model, home, None, &|_, _| false)
}

pub fn detect_backend() -> Option<SttBackend> {
    let env_model = std::env::var_os("SD_WHISPER_MODEL").map(PathBuf::from);
    let env_faster = std::env::var_os("SD_FASTER_WHISPER_MODEL").map(PathBuf::from);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let hub_dirs = hf_hub_dirs(home.as_deref());
    let faster_model = find_faster_whisper_model_in(env_faster.as_deref(), &hub_dirs);
    detect_backend_full(
        &|name| crate::tmux::which(name).map(PathBuf::from),
        env_model.as_deref(),
        home.as_deref(),
        faster_model.as_deref(),
        &probe_faster_whisper_import,
    )
}

pub fn status_json() -> serde_json::Value {
    match detect_backend() {
        Some(backend) => serde_json::json!({
            "available": true,
            "engine": backend.engine_name(),
            "maxAudioBytes": MAX_AUDIO_BYTES,
        }),
        None => serde_json::json!({
            "available": false,
            "maxAudioBytes": MAX_AUDIO_BYTES,
        }),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Body<'a> {
    #[serde(default, borrow)]
    data_base64: Cow<'a, str>,
    #[serde(default, borrow)]
    mime_type: Option<Cow<'a, str>>,
}

pub fn parse_request(body: &str) -> Result<Vec<u8>, &'static str> {
    let parsed: Body = serde_json::from_str(body).map_err(|_| "bad_json")?;
    if let Some(mime) = parsed.mime_type.as_deref() {
        let lower = mime.trim().to_ascii_lowercase();
        if !matches!(lower.as_str(), "audio/wav" | "audio/x-wav" | "audio/wave" | "audio/l16") {
            return Err("unsupported_mime_type");
        }
    }
    if parsed.data_base64.is_empty() {
        return Err("empty_audio");
    }
    if parsed.data_base64.len() / 4 * 3 > MAX_AUDIO_BYTES + 4 {
        return Err("audio_too_large");
    }
    let bytes = STANDARD
        .decode(parsed.data_base64.as_ref())
        .map_err(|_| "invalid_audio_encoding")?;
    if bytes.is_empty() {
        return Err("empty_audio");
    }
    if bytes.len() > MAX_AUDIO_BYTES {
        return Err("audio_too_large");
    }
    if !looks_like_wav(&bytes) {
        return Err("invalid_wav");
    }
    Ok(bytes)
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Result<Self, &'static str> {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .map(|p| p.join("super-desktop/transcribe"))
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .map(|p| p.join(".local/state/super-desktop/transcribe"))
            })
            .unwrap_or_else(|| {
                std::env::temp_dir().join(format!("sd-transcribe-u{}", unsafe { libc::geteuid() }))
            });
        crate::control::ensure_private_dir(&base).map_err(|_| "transcription_failed")?;
        for _ in 0..8 {
            let nonce = crate::control::random_hex(16).map_err(|_| "transcription_failed")?;
            let dir = base.join(format!("{prefix}-{nonce}"));
            match DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err("transcription_failed"),
            }
        }
        Err("transcription_failed")
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn clean_transcript(raw: &str) -> String {
    raw.lines()
        .map(|line| {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix('[') {
                if let Some((_, after)) = rest.split_once("-->") {
                    if let Some((_, text)) = after.split_once(']') {
                        return text.trim();
                    }
                }
            }
            trimmed
        })
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn transcribe_wav(wav: &[u8]) -> Result<(String, &'static str), &'static str> {
    let backend = detect_backend().ok_or("stt_unavailable")?;
    transcribe_wav_with(&backend, wav, COMMAND_TIMEOUT)
}

pub fn transcribe_wav_with(
    backend: &SttBackend,
    wav: &[u8],
    timeout: Duration,
) -> Result<(String, &'static str), &'static str> {
    if !looks_like_wav(wav) || wav.len() > MAX_AUDIO_BYTES {
        return Err("invalid_wav");
    }
    let temp = TempDir::new("sd-transcribe")?;
    let wav_path = temp.path().join("clip.wav");
    {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&wav_path)
            .map_err(|_| "transcription_failed")?;
        file.write_all(wav).map_err(|_| "transcription_failed")?;
    }

    let mut cmd = match backend {
        SttBackend::WhisperCli { bin, model } => {
            let mut c = Command::new(bin);
            c.args(["-m"]).arg(model).args(["-f"]).arg(&wav_path).args(["-nt", "-np"]);
            c
        }
        SttBackend::WhisperCtranslate2 { bin } | SttBackend::OpenAiWhisper { bin } => {
            let mut c = Command::new(bin);
            c.arg(&wav_path)
                .args(["--output_format", "txt", "--output_dir"])
                .arg(temp.path());
            c
        }
        SttBackend::FasterWhisperPython { bin, model_dir } => {
            let mut c = Command::new(bin);
            c.args(["-c", FASTER_WHISPER_SCRIPT])
                .arg(model_dir)
                .arg(&wav_path)
                .env("HF_HUB_OFFLINE", "1")
                .env("TOKENIZERS_PARALLELISM", "false");
            c
        }
        SttBackend::FasterWhisperUv { uv_bin, model_dir } => {
            let mut c = Command::new(uv_bin);
            c.args([
                "run",
                "--offline",
                "--no-project",
                "--with",
                "faster-whisper",
                "python3",
                "-c",
                FASTER_WHISPER_SCRIPT,
            ])
            .arg(model_dir)
            .arg(&wav_path)
            .env("HF_HUB_OFFLINE", "1")
            .env("TOKENIZERS_PARALLELISM", "false");
            c
        }
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);

    let mut child = cmd.spawn().map_err(|_| "transcription_failed")?;
    let pgid = child.id() as libc::pid_t;
    let stdout_pipe = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(out) = stdout_pipe {
            let _ = out.take(MAX_OUTPUT_BYTES).read_to_end(&mut buf);
        }
        buf
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= timeout => {
                unsafe { libc::kill(-pgid, libc::SIGKILL) };
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err("transcription_timeout");
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(_) => {
                unsafe { libc::kill(-pgid, libc::SIGKILL) };
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err("transcription_failed");
            }
        }
    };
    let stdout_bytes = reader.join().unwrap_or_default();
    if !status.success() {
        return Err("transcription_failed");
    }

    let raw = match backend {
        SttBackend::WhisperCli { .. }
        | SttBackend::FasterWhisperPython { .. }
        | SttBackend::FasterWhisperUv { .. } => {
            String::from_utf8_lossy(&stdout_bytes).into_owned()
        }
        SttBackend::WhisperCtranslate2 { .. } | SttBackend::OpenAiWhisper { .. } => {
            let txt = temp.path().join("clip.txt");
            let from_file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
                .open(&txt)
                .ok()
                .and_then(|f| {
                    let meta = f.metadata().ok()?;
                    if !meta.is_file()
                        || meta.uid() != unsafe { libc::geteuid() }
                        || meta.nlink() != 1
                    {
                        return None;
                    }
                    let mut buf = Vec::new();
                    f.take(MAX_OUTPUT_BYTES).read_to_end(&mut buf).ok()?;
                    Some(String::from_utf8_lossy(&buf).into_owned())
                });
            from_file.unwrap_or_else(|| String::from_utf8_lossy(&stdout_bytes).into_owned())
        }
    };
    Ok((clean_transcript(&raw), backend.engine_name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_wav(extra: usize) -> Vec<u8> {
        let mut bytes = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x80>\x00\x00\x00}\x00\x00\x02\x00\x10\x00data\x00\x00\x00\x00".to_vec();
        bytes.resize(bytes.len() + extra, 0);
        bytes
    }

    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        {
            let mut f = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .mode(0o755)
                .open(&path)
                .unwrap();
            f.write_all(body.as_bytes()).unwrap();
        }
        path
    }

    #[test]
    fn parse_request_validates_json_wav_mime_and_size() {
        let ok = serde_json::json!({
            "dataBase64": STANDARD.encode(fake_wav(16)),
            "mimeType": "audio/wav"
        })
        .to_string();
        assert!(looks_like_wav(&parse_request(&ok).unwrap()));

        assert_eq!(parse_request("not json").unwrap_err(), "bad_json");
        assert_eq!(parse_request("{}").unwrap_err(), "empty_audio");
        assert_eq!(
            parse_request(&serde_json::json!({"dataBase64":"a","mimeType":"audio/ogg"}).to_string())
                .unwrap_err(),
            "unsupported_mime_type"
        );
        assert_eq!(
            parse_request(&serde_json::json!({"dataBase64": STANDARD.encode(b"not-a-wav-header")}).to_string())
                .unwrap_err(),
            "invalid_wav"
        );
    }

    #[test]
    fn detect_backend_prefers_whisper_cpp_with_model_then_fallbacks() {
        let tmp = TempDir::new("sd-stt-detect").unwrap();
        let home = tmp.path().join("home");
        let model_dir = home.join(".local/share/whisper");
        fs::create_dir_all(&model_dir).unwrap();
        let model = model_dir.join("ggml-base.en.bin");
        fs::write(&model, b"ggml").unwrap();

        let cpp = tmp.path().join("whisper-cli");
        let ct2 = tmp.path().join("whisper-ctranslate2");
        let py = tmp.path().join("whisper");

        // All present -> whisper-cpp selected.
        let picked = detect_backend_with(
            &|name| match name {
                "whisper-cli" => Some(cpp.clone()),
                "whisper-ctranslate2" => Some(ct2.clone()),
                "whisper" => Some(py.clone()),
                _ => None,
            },
            None,
            Some(&home),
        );
        assert_eq!(
            picked,
            Some(SttBackend::WhisperCli {
                bin: cpp.clone(),
                model: model.clone(),
            })
        );

        // No model -> skips whisper-cli and falls back to whisper-ctranslate2.
        let picked_no_model = detect_backend_with(
            &|name| match name {
                "whisper-cli" => Some(cpp.clone()),
                "whisper-ctranslate2" => Some(ct2.clone()),
                _ => None,
            },
            None,
            None,
        );
        assert_eq!(
            picked_no_model,
            Some(SttBackend::WhisperCtranslate2 { bin: ct2 })
        );

        // Explicit env model overrides home search.
        let custom = tmp.path().join("custom.bin");
        fs::write(&custom, b"ggml").unwrap();
        let picked_env = detect_backend_with(
            &|name| (name == "whisper-cpp").then(|| cpp.clone()),
            Some(&custom),
            Some(&home),
        );
        assert_eq!(
            picked_env,
            Some(SttBackend::WhisperCli {
                bin: cpp,
                model: custom,
            })
        );
    }

    #[test]
    fn transcribe_wav_runs_backends_strips_timestamps_and_times_out() {
        let tmp = TempDir::new("sd-stt-run").unwrap();
        let model = tmp.path().join("ggml-base.bin");
        fs::write(&model, b"m").unwrap();
        let cpp = write_script(
            tmp.path(),
            "whisper-cli",
            "#!/bin/sh\necho '[00:00.000 --> 00:02.000]  Fix the toolbar bug'\necho ' right now.'\n",
        );
        let (text, engine) = transcribe_wav_with(
            &SttBackend::WhisperCli { bin: cpp, model },
            &fake_wav(32),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(text, "Fix the toolbar bug right now.");
        assert_eq!(engine, "whisper-cpp");

        let ct2 = write_script(
            tmp.path(),
            "whisper-ctranslate2",
            "#!/bin/sh\nout=''\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = '--output_dir' ]; then out=\"$2\"; shift 2; else shift; fi\ndone\nprintf 'Ship it\\n' > \"$out/clip.txt\"\n",
        );
        let (text2, engine2) = transcribe_wav_with(
            &SttBackend::WhisperCtranslate2 { bin: ct2 },
            &fake_wav(32),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(text2, "Ship it");
        assert_eq!(engine2, "whisper-ctranslate2");

        let fail = write_script(tmp.path(), "fail", "#!/bin/sh\nexit 1\n");
        assert_eq!(
            transcribe_wav_with(
                &SttBackend::OpenAiWhisper { bin: fail },
                &fake_wav(32),
                Duration::from_secs(5),
            )
            .unwrap_err(),
            "transcription_failed"
        );

        let slow = write_script(tmp.path(), "slow", "#!/bin/sh\nsleep 2\n");
        assert_eq!(
            transcribe_wav_with(
                &SttBackend::OpenAiWhisper { bin: slow },
                &fake_wav(32),
                Duration::from_millis(50),
            )
            .unwrap_err(),
            "transcription_timeout"
        );

        let fw_model = tmp.path().join("fw-snap");
        fs::create_dir_all(&fw_model).unwrap();
        fs::write(fw_model.join("model.bin"), b"ct2").unwrap();
        let fake_uv = write_script(
            tmp.path(),
            "fake-uv",
            "#!/bin/sh\necho 'Роби всі пункти одразу'\n",
        );
        let (fw_text, fw_engine) = transcribe_wav_with(
            &SttBackend::FasterWhisperUv {
                uv_bin: fake_uv,
                model_dir: fw_model,
            },
            &fake_wav(32),
            Duration::from_secs(5),
        )
        .unwrap();
        assert_eq!(fw_text, "Роби всі пункти одразу");
        assert_eq!(fw_engine, "faster-whisper");
    }

    #[test]
    fn find_faster_whisper_model_prefers_multilingual_turbo_and_detects_python_or_uv() {
        let tmp = TempDir::new("sd-fw-detect").unwrap();
        let hub = tmp.path().join("hub");
        let en_snap = hub
            .join("models--Systran--faster-whisper-base.en")
            .join("snapshots")
            .join("rev1");
        let small_snap = hub
            .join("models--Systran--faster-whisper-small")
            .join("snapshots")
            .join("rev1");
        let turbo_snap = hub
            .join("models--mobiuslabsgmbh--faster-whisper-large-v3-turbo")
            .join("snapshots")
            .join("rev2");
        for dir in [&en_snap, &small_snap, &turbo_snap] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("model.bin"), b"ct2").unwrap();
        }
        let picked_model = find_faster_whisper_model_in(None, std::slice::from_ref(&hub)).unwrap();
        assert_eq!(picked_model, turbo_snap);

        let py = tmp.path().join("python3");
        let uv = tmp.path().join("uv");
        // System python3 with faster_whisper beats uv.
        let picked_py = detect_backend_full(
            &|name| match name {
                "python3" => Some(py.clone()),
                "uv" => Some(uv.clone()),
                _ => None,
            },
            None,
            None,
            Some(&picked_model),
            &|_, via_uv| !via_uv,
        );
        assert_eq!(
            picked_py,
            Some(SttBackend::FasterWhisperPython {
                bin: py.clone(),
                model_dir: picked_model.clone(),
            })
        );

        // When system python3 lacks faster_whisper, offline uv cache is used.
        let picked_uv = detect_backend_full(
            &|name| match name {
                "python3" => Some(py.clone()),
                "uv" => Some(uv.clone()),
                _ => None,
            },
            None,
            None,
            Some(&picked_model),
            &|_, via_uv| via_uv,
        );
        assert_eq!(
            picked_uv,
            Some(SttBackend::FasterWhisperUv {
                uv_bin: uv,
                model_dir: picked_model,
            })
        );
    }
}
