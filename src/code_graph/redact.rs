//! Pure-stdlib secret/token redaction, terminal-control escaping, sensitive
//! filename filtering, and bounded no-symlink source reads for Code Graph.
use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

fn is_bearer_token_char(b: u8) -> bool {
    is_token_char(b) || matches!(b, b'+' | b'/' | b'=')
}

fn collect_line_spans(line: &str, base: usize, spans: &mut Vec<(usize, usize, &'static str)>) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // Embedded URL credentials: scheme://user:pass@host
        if line[i..].starts_with("://") && i > 0 && bytes[i - 1].is_ascii_alphabetic() {
            let auth_start = i + 3;
            let rest = &line[auth_start..];
            let authority_end = rest
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '/' | '?' | '#' | '"' | '\'' | ')' | '>')
                })
                .unwrap_or(rest.len());
            if let Some(at_rel) = rest[..authority_end].rfind('@') {
                let userinfo = &rest[..at_rel];
                if userinfo.contains(':') && !userinfo.is_empty() && userinfo != "[REDACTED]" {
                    spans.push((base + auth_start, base + auth_start + at_rel, "[REDACTED]"));
                    i = auth_start + at_rel + 1;
                    continue;
                }
            }
        }

        // Bearer <token>
        if bytes.len() - i >= 7 && bytes[i..i + 7].eq_ignore_ascii_case(b"Bearer ") {
            let boundary_ok = i == 0 || !is_token_char(bytes[i - 1]);
            if boundary_ok {
                let rest = &line[i + 7..];
                let len = rest.bytes().take_while(|&b| is_bearer_token_char(b)).count();
                if len >= 20 {
                    spans.push((base + i, base + i + 7 + len, "Bearer [REDACTED]"));
                    i += 7 + len;
                    continue;
                }
            }
        }

        // Basic <token>
        if bytes.len() - i >= 6 && bytes[i..i + 6].eq_ignore_ascii_case(b"Basic ") {
            let boundary_ok = i == 0 || !is_token_char(bytes[i - 1]);
            if boundary_ok {
                let rest = &line[i + 6..];
                let len = rest.bytes().take_while(|&b| is_bearer_token_char(b)).count();
                if len >= 12 {
                    spans.push((base + i, base + i + 6 + len, "Basic [REDACTED]"));
                    i += 6 + len;
                    continue;
                }
            }
        }

        // Unambiguous credential/token prefixes
        let prefix_match = [
            ("sk-ant-", 20usize),
            ("sk-proj-", 20),
            ("sk-", 20),
            ("ghp_", 16),
            ("gho_", 16),
            ("ghu_", 16),
            ("ghs_", 16),
            ("ghr_", 16),
            ("github_pat_", 20),
            ("xoxb-", 16),
            ("xoxp-", 16),
            ("xoxa-", 16),
            ("xoxr-", 16),
            ("AIza", 20),
            ("glpat-", 16),
            ("npm_", 16),
            ("pypi-", 16),
            ("hf_", 20),
            ("gsk_", 20),
        ]
        .iter()
        .find(|(prefix, min_len)| {
            let boundary_ok = i == 0 || !is_token_char(bytes[i - 1]);
            boundary_ok
                && line[i..].starts_with(prefix)
                && line[i + prefix.len()..]
                    .bytes()
                    .take_while(|&b| is_token_char(b))
                    .count()
                    >= *min_len
        });
        if let Some((prefix, _)) = prefix_match {
            let total_len = prefix.len()
                + line[i + prefix.len()..]
                    .bytes()
                    .take_while(|&b| is_token_char(b))
                    .count();
            spans.push((base + i, base + i + total_len, "[REDACTED]"));
            i += total_len;
            continue;
        }

        // AWS Access Key ID (AKIA/ASIA + 16 uppercase alphanumeric chars)
        if (i == 0 || !is_token_char(bytes[i - 1]))
            && (line[i..].starts_with("AKIA") || line[i..].starts_with("ASIA"))
        {
            let tail = &line[i + 4..];
            let count = tail
                .bytes()
                .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                .count();
            if count == 16 && !tail.as_bytes().get(16).is_some_and(|&b| is_token_char(b)) {
                spans.push((base + i, base + i + 20, "[REDACTED]"));
                i += 20;
                continue;
            }
        }

        // Telegram bot token (8..=12 digits : >=30 [A-Za-z0-9_-])
        if (i == 0 || !bytes[i - 1].is_ascii_digit()) && bytes[i].is_ascii_digit() {
            let digits = line[i..].bytes().take_while(u8::is_ascii_digit).count();
            if (8..=12).contains(&digits) && bytes.get(i + digits) == Some(&b':') {
                let secret_len = line[i + digits + 1..]
                    .bytes()
                    .take_while(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                    .count();
                if secret_len >= 30 {
                    spans.push((
                        base + i,
                        base + i + digits + 1 + secret_len,
                        "[REDACTED_BOT_TOKEN]",
                    ));
                    i += digits + 1 + secret_len;
                    continue;
                }
            }
        }

        let ch = line[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
}

/// Redact high-confidence credential/token literals (PEM keys, Bearer/Basic auth,
/// URL userinfo, API key prefixes, AWS keys, Telegram bot tokens) without touching
/// ordinary source code identifiers or expressions.
pub fn redact_tokens(text: &str) -> String {
    let mut spans: Vec<(usize, usize, &'static str)> = Vec::new();
    let mut offset = 0usize;
    let mut in_pem = false;
    let mut pem_start = 0usize;
    let mut pem_end = 0usize;

    for chunk in text.split_inclusive('\n') {
        let line_end_no_nl = chunk.trim_end_matches(&['\r', '\n'][..]).len();
        let line = &chunk[..line_end_no_nl];
        let trimmed = line.trim();
        if !in_pem && trimmed.starts_with("-----BEGIN ") && trimmed.contains("PRIVATE KEY") {
            in_pem = true;
            pem_start = offset;
            pem_end = offset + line_end_no_nl;
            offset += chunk.len();
            continue;
        }
        if in_pem {
            pem_end = offset + line_end_no_nl;
            if trimmed.starts_with("-----END ") && trimmed.contains("PRIVATE KEY") {
                in_pem = false;
                spans.push((pem_start, pem_end, "[REDACTED_PRIVATE_KEY]"));
            }
            offset += chunk.len();
            continue;
        }
        collect_line_spans(line, offset, &mut spans);
        offset += chunk.len();
    }
    if in_pem {
        spans.push((pem_start, pem_end.max(pem_start + 1), "[REDACTED_PRIVATE_KEY]"));
    }

    if spans.is_empty() {
        return text.to_string();
    }
    spans.sort_by_key(|(s, e, _)| (*s, *e));
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (s, e, rep) in spans {
        if s < cursor || e <= s {
            continue;
        }
        out.push_str(&text[cursor..s]);
        out.push_str(rep);
        cursor = e;
    }
    out.push_str(&text[cursor..]);
    out
}

/// Escape C0/C1 control characters (including ESC) while preserving `\n` and `\t`
/// to prevent terminal escape injection.
pub fn sanitize_output(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() && !matches!(c, '\n' | '\t') {
            out.push_str(&format!("\\u{:04x}", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// Escape C0/C1 control characters in serialized JSON output (matches `cli::render_reply`).
pub fn sanitize_json_output(text: &str) -> String {
    sanitize_output(text)
}

/// Return `true` for dotfiles and well-known credential/key filenames that must
/// never be indexed by Code Graph.
pub fn is_sensitive_filename(name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "id_rsa"
            | "id_ed25519"
            | "id_dsa"
            | "id_ecdsa"
            | "credentials.json"
            | "secrets.json"
            | "mcp.json"
            | "telegram.json"
    ) {
        return true;
    }
    if lower.starts_with("id_rsa.")
        || lower.starts_with("id_ed25519.")
        || lower.starts_with("secrets.")
        || lower.starts_with("credentials.")
    {
        return true;
    }
    [".pem", ".key", ".p12", ".pfx", ".kdbx", ".jks", ".keystore"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// Read a regular non-symlink source file bounded to `max_bytes` using
/// `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`.
pub fn read_source_bounded(path: &Path, max_bytes: usize) -> io::Result<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    if meta.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds maximum indexed size",
        ));
    }
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(max_bytes));
    file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds maximum indexed size",
        ));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn redact_tokens_masks_all_credential_shapes_without_false_positives() {
        let input = "\
let token = parse_token(x);
let sk_short = \"sk-abc\";
const ANT: &str = \"sk-ant-api03-SECRETTOKEN1234567890ABCDEF\";
const PROJ: &str = \"sk-proj-1234567890abcdef1234567890\";
const OPENAI: &str = \"sk-1234567890abcdef1234567890\";
const GH: &str = \"ghp_1234567890abcdef1234567890abcdef\";
const GHPAT: &str = \"github_pat_1234567890abcdef1234567890\";
const SLACK: &str = \"xoxb-1234567890abcdef1234567890\";
const GEM: &str = \"AIzaSyDummyKey1234567890abcdefghijk\";
const GL: &str = \"glpat-1234567890abcdef123456\";
const NPM: &str = \"npm_1234567890abcdef123456\";
const PYPI: &str = \"pypi-1234567890abcdef123456\";
const HF: &str = \"hf_1234567890abcdef1234567890\";
const GSK: &str = \"gsk_1234567890abcdef1234567890\";
const AWS: &str = \"AKIAIOSFODNN7EXAMPLE\";
const TG: &str = \"123456789:AAHfakeTelegramBotToken1234567890abcdef\";
const URL: &str = \"https://admin:SuperSecretPass99@db.internal/app\";
// Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123456
// Authorization: Basic dXNlcjpwYXNzd29yZA==
-----BEGIN RSA PRIVATE KEY-----
MIIEowIBAAKCAQEAnFakeKeyBody123456
-----END RSA PRIVATE KEY-----
";
        let out = redact_tokens(input);
        assert!(out.contains("let token = parse_token(x);"));
        assert!(out.contains("let sk_short = \"sk-abc\";"));
        for secret in [
            "sk-ant-api03-SECRETTOKEN1234567890ABCDEF",
            "sk-proj-1234567890abcdef1234567890",
            "sk-1234567890abcdef1234567890",
            "ghp_1234567890abcdef1234567890abcdef",
            "github_pat_1234567890abcdef1234567890",
            "xoxb-1234567890abcdef1234567890",
            "AIzaSyDummyKey1234567890abcdefghijk",
            "glpat-1234567890abcdef123456",
            "npm_1234567890abcdef123456",
            "pypi-1234567890abcdef123456",
            "hf_1234567890abcdef1234567890",
            "gsk_1234567890abcdef1234567890",
            "AKIAIOSFODNN7EXAMPLE",
            "123456789:AAHfakeTelegramBotToken1234567890abcdef",
            "SuperSecretPass99",
            "abcdefghijklmnopqrstuvwxyz0123456",
            "dXNlcjpwYXNzd29yZA==",
            "MIIEowIBAAKCAQEAnFakeKeyBody123456",
        ] {
            assert!(!out.contains(secret), "leaked secret: {secret}\n{out}");
        }
        assert!(out.contains("[REDACTED_PRIVATE_KEY]"));
        assert!(out.contains("[REDACTED_BOT_TOKEN]"));
        assert!(out.contains("Bearer [REDACTED]"));
        assert!(out.contains("Basic [REDACTED]"));
        assert!(out.contains("https://[REDACTED]@db.internal/app"));
    }

    #[test]
    fn sanitize_output_escapes_esc_and_controls_but_keeps_newlines_and_tabs() {
        let raw = "ok\tline1\n\x1b]52;c;secret\x07\x1b[31mred\u{009b}0m";
        let clean = sanitize_output(raw);
        assert!(clean.contains("ok\tline1\n"));
        assert!(!clean.contains('\x1b'));
        assert!(!clean.contains('\x07'));
        assert!(!clean.contains('\u{009b}'));
        assert!(clean.contains("\\u001b"));
        assert!(clean.contains("\\u009b"));
    }

    #[test]
    fn sensitive_filenames_are_filtered() {
        for bad in [
            ".env",
            ".env.local",
            ".secrets.md",
            "id_rsa",
            "id_rsa.pub",
            "id_ed25519",
            "server.pem",
            "private.key",
            "cert.p12",
            "store.pfx",
            "vault.kdbx",
            "credentials.json",
            "secrets.json",
            "secrets.py",
            "credentials.ts",
            "upload.jks",
            "release.keystore",
            "mcp.json",
            "telegram.json",
        ] {
            assert!(is_sensitive_filename(bad), "should filter {bad}");
        }
        for ok in ["main.rs", "settings.rs", "key_bindings.rs", "credentials_store.rs"] {
            assert!(!is_sensitive_filename(ok), "should allow {ok}");
        }
    }

    #[test]
    fn read_source_bounded_rejects_symlinks_and_oversized_files() {
        let tmp = std::env::temp_dir().join(format!("sd-cg-redact-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let good = tmp.join("good.rs");
        fs::write(&good, "fn ok() {}\n").unwrap();
        assert_eq!(read_source_bounded(&good, 64).unwrap(), "fn ok() {}\n");
        assert!(read_source_bounded(&good, 5).is_err());

        let link = tmp.join("link.rs");
        std::os::unix::fs::symlink(&good, &link).unwrap();
        assert!(read_source_bounded(&link, 1024).is_err());
        let _ = fs::remove_dir_all(&tmp);
    }
}
