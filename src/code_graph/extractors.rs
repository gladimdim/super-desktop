//! Multi-language symbol and edge extractors covering all top-10 languages
//! plus gamedev ecosystems (Godot, Unity, Unreal Engine, Rust/Bevy, shaders).
use regex::Regex;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

#[derive(Clone, Debug, Default)]
pub struct FileMeta {
    pub line_count: usize,
    pub class_name: String,
    pub extends_name: String,
    pub doc: String,
    /// Unity `.cs.meta` GUID -> corresponding `.cs` relative path.
    pub unity_guid: Option<(String, String)>,
}

/// `(name, qual_name, kind, signature, start_line, end_line, doc)`
pub type SymRec = (String, String, String, String, usize, usize, String);
/// `(caller_symbol, caller_line, target_name, target_member, kind)`
pub type EdgeRec = (String, usize, String, String, String);

pub fn extract_file(
    path: &Path,
    rel_path: &str,
    ext: &str,
    text: &str,
    autoloads: &BTreeMap<String, String>,
) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    match ext {
        ".gd" => extract_gd(path, text, autoloads),
        ".gdshader" | ".gdshaderinc" | ".wgsl" | ".glsl" | ".vert" | ".frag" | ".comp" | ".usf"
        | ".ush" | ".hlsl" | ".cginc" | ".compute" | ".shader" => extract_shader(path, text),
        ".tscn" => extract_tscn(path, text),
        ".rs" => extract_rust(path, text),
        ".cs" => extract_csharp_unity(path, rel_path, text),
        ".cs.meta" => extract_unity_meta(rel_path, text),
        ".unity" | ".prefab" => extract_unity_scene_or_prefab(path, text),
        ".asmdef" => extract_unity_asmdef(path, text),
        ".uproject" | ".uplugin" => extract_unreal_uproject(path, text),
        ".c" | ".h" | ".hh" | ".inl" | ".cc" | ".cpp" | ".cxx" => extract_cpp_unreal(path, text),
        ".qml" => extract_qml(path, text),
        ".ts" | ".tsx" | ".js" | ".jsx" | ".mjs" | ".cjs" => extract_js_ts(path, text),
        ".py" | ".pyi" => extract_python(path, text),
        ".go" => extract_go(path, text),
        ".java" => extract_java(path, text),
        ".kt" | ".kts" => extract_kotlin(path, text),
        ".swift" => extract_swift(path, text),
        ".php" => extract_php(path, text),
        ".rb" => extract_ruby(path, text),
        ".lua" => extract_lua(path, text),
        ".vue" | ".svelte" | ".astro" => extract_sfc(path, text),
        ".html" | ".htm" => extract_html(path, text),
        ".css" | ".scss" | ".sass" => extract_css(path, text),
        ".sql" => extract_sql(path, text),
        ".proto" => extract_proto(path, text),
        ".graphql" | ".gql" => extract_graphql(path, text),
        ".sh" | ".bash" | ".zsh" => extract_shell(path, text),
        ".tf" | ".tfvars" => extract_terraform(path, text),
        ".dockerfile" => extract_dockerfile(path, text),
        ".dart" => extract_dart(path, text),
        ".zig" => extract_zig(path, text),
        ".ex" | ".exs" => extract_elixir(path, text),
        ".scala" | ".sc" => extract_scala(path, text),
        ".md" => extract_md(path, text),
        _ => (
            FileMeta {
                line_count: text.lines().count(),
                ..Default::default()
            },
            Vec::new(),
            Vec::new(),
        ),
    }
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("valid extractor regex"))
}

fn http_routes(line: &str) -> Vec<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    static NORM: OnceLock<Regex> = OnceLock::new();
    if !line.contains("/api/v") {
        return Vec::new();
    }
    let rx = re(&R, r"/api/v[0-9]+/[A-Za-z0-9_./\{\}-]+");
    let norm_rx = re(&NORM, r"\{[^}]+\}|<[^>]+>");
    let mut out = Vec::new();
    for m in rx.find_iter(line) {
        let raw = m.as_str().trim_end_matches(&['.', ',', ';', ':', '/', '"', '\'', ')', '}', ']'][..]);
        if raw.is_empty() || raw.ends_with("/api/v1") {
            continue;
        }
        let norm = norm_rx.replace_all(raw, "*").into_owned();
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    out
}

fn rust_brace_delta(line: &str) -> (i32, bool) {
    let mut in_str: Option<char> = None;
    let mut raw_hashes: Option<usize> = None;
    let mut in_block_comment = false;
    let mut esc = false;
    let mut delta = 0i32;
    let mut opened = false;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if in_block_comment {
            if ch == '*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(nh) = raw_hashes {
            if ch == '"' {
                let mut h = 0usize;
                while h < nh && i + 1 + h < bytes.len() && bytes[i + 1 + h] == b'#' {
                    h += 1;
                }
                if h == nh {
                    raw_hashes = None;
                    i += 1 + nh;
                    continue;
                }
            }
            i += 1;
            continue;
        }
        if esc {
            esc = false;
            i += 1;
            continue;
        }
        if let Some(q) = in_str {
            if ch == '\\' {
                esc = true;
            } else if ch == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if ch == '/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            break;
        }
        if ch == '/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            in_block_comment = true;
            i += 2;
            continue;
        }
        // Raw string literals: r"...", r#"..."#, br"...", br#"..."#
        let raw_start = if ch == 'r' {
            Some(i + 1)
        } else if ch == 'b' && i + 1 < bytes.len() && bytes[i + 1] == b'r' {
            Some(i + 2)
        } else {
            None
        };
        if let Some(mut j) = raw_start {
            let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if !prev_is_ident {
                let mut nh = 0usize;
                while j < bytes.len() && bytes[j] == b'#' {
                    nh += 1;
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'"' {
                    raw_hashes = Some(nh);
                    i = j + 1;
                    continue;
                }
            }
        }
        if ch == '"' {
            in_str = Some('"');
        } else if ch == '\'' {
            // Only skip genuine Rust char literals ('x', '\n', '\'', '\x41', '\u{...}'),
            // NEVER lifetimes ('a, '_, 'static).
            if let Some(end_off) = rust_char_literal_end(&bytes[i..]) {
                i += end_off;
                continue;
            }
        } else if ch == '{' {
            delta += 1;
            opened = true;
        } else if ch == '}' {
            delta -= 1;
        }
        i += 1;
    }
    (delta, opened)
}

fn rust_char_literal_end(slice: &[u8]) -> Option<usize> {
    if slice.len() < 3 || slice[0] != b'\'' {
        return None;
    }
    if slice[1] == b'\\' {
        let mut j = 2;
        if j >= slice.len() {
            return None;
        }
        if slice[j] == b'u' && j + 1 < slice.len() && slice[j + 1] == b'{' {
            j += 2;
            while j < slice.len() && slice[j] != b'}' {
                j += 1;
            }
            if j + 1 < slice.len() && slice[j] == b'}' && slice[j + 1] == b'\'' {
                return Some(j + 2);
            }
            return None;
        }
        j += 1;
        while j < slice.len() && j <= 6 {
            if slice[j] == b'\'' {
                return Some(j + 1);
            }
            if !slice[j].is_ascii_hexdigit() {
                return None;
            }
            j += 1;
        }
        None
    } else if slice[1] != b'\'' && slice[2] == b'\'' {
        Some(3)
    } else if (slice[1] & 0x80) != 0 {
        // Multi-byte UTF-8 char literal
        if let Ok(s) = std::str::from_utf8(slice) {
            let mut chars = s.chars();
            let _ = chars.next()?;
            let c = chars.next()?;
            if chars.next() == Some('\'') {
                return Some(1 + c.len_utf8() + 1);
            }
        }
        None
    } else {
        None
    }
}

fn brace_delta_ex(line: &str, hash_comments: bool) -> (i32, bool) {
    let mut in_str: Option<char> = None;
    let mut esc = false;
    let mut delta = 0i32;
    let mut opened = false;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if esc {
            esc = false;
            i += 1;
            continue;
        }
        if let Some(q) = in_str {
            if ch == '\\' {
                esc = true;
            } else if ch == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if hash_comments && ch == '#' {
            break;
        }
        if ch == '/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            break;
        }
        if ch == '"' || ch == '\'' || ch == '`' {
            in_str = Some(ch);
        } else if ch == '{' {
            delta += 1;
            opened = true;
        } else if ch == '}' {
            delta -= 1;
        }
        i += 1;
    }
    (delta, opened)
}

fn brace_delta(line: &str) -> (i32, bool) {
    brace_delta_ex(line, false)
}

fn brace_delta_hash(line: &str) -> (i32, bool) {
    brace_delta_ex(line, true)
}

fn find_brace_end_hash(lines: &[&str], start_idx: usize, max_scan: usize) -> usize {
    find_brace_end_with(lines, start_idx, max_scan, brace_delta_hash)
}

fn find_brace_end_with(
    lines: &[&str],
    start_idx: usize,
    max_scan: usize,
    delta_fn: fn(&str) -> (i32, bool),
) -> usize {
    let mut depth = 0i32;
    let mut opened = false;
    let limit = start_idx.saturating_add(max_scan).min(lines.len());
    for (i, line) in lines.iter().enumerate().take(limit).skip(start_idx) {
        let (d, saw_open) = delta_fn(line);
        if saw_open {
            opened = true;
        }
        depth += d;
        if opened && depth <= 0 {
            return i + 1;
        }
        if !opened && line.trim_end().ends_with(';') {
            return i + 1;
        }
    }
    if opened {
        limit.max(start_idx + 1)
    } else {
        (start_idx + 1).min(lines.len().max(1))
    }
}

fn find_brace_end(lines: &[&str], start_idx: usize, max_scan: usize) -> usize {
    find_brace_end_with(lines, start_idx, max_scan, brace_delta)
}

fn find_brace_end_rust(lines: &[&str], start_idx: usize) -> usize {
    find_brace_end_with(lines, start_idx, lines.len(), rust_brace_delta)
}

fn find_indent_end(lines: &[&str], start_idx: usize, max_scan: usize) -> usize {
    let base_indent = lines[start_idx].chars().take_while(|c| c.is_whitespace()).count();
    let limit = (start_idx + max_scan).min(lines.len());
    let mut last_non_empty = start_idx + 1;
    for (i, line) in lines.iter().enumerate().take(limit).skip(start_idx + 1) {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.chars().take_while(|c| c.is_whitespace()).count();
        if indent <= base_indent {
            return last_non_empty;
        }
        last_non_empty = i + 1;
    }
    last_non_empty
}

fn push_edge(seen: &mut HashSet<(String, String, String, String)>, edges: &mut Vec<EdgeRec>, csym: &str, ln: usize, tname: &str, tmem: &str, kind: &str) {
    let key = (csym.to_string(), tname.to_string(), tmem.to_string(), kind.to_string());
    if seen.insert(key) {
        edges.push((csym.to_string(), ln, tname.to_string(), tmem.to_string(), kind.to_string()));
    }
}

fn sig_clip(s: &str) -> String {
    let t = s.trim();
    t.chars().take(140).collect()
}

fn extract_rust(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    static TYPE_RE: OnceLock<Regex> = OnceLock::new();
    static IMPL_RE: OnceLock<Regex> = OnceLock::new();
    static QUAL_CALL: OnceLock<Regex> = OnceLock::new();
    static MOD_CALL: OnceLock<Regex> = OnceLock::new();
    static DOT_CALL: OnceLock<Regex> = OnceLock::new();
    static PATH_MOD: OnceLock<Regex> = OnceLock::new();
    static MCP_TOOL: OnceLock<Regex> = OnceLock::new();

    let fn_re = re(&FN_RE, r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?fn\s+([a-zA-Z_]\w*)");
    let type_re = re(&TYPE_RE, r"^\s*(?:pub(?:\([^)]*\))?\s+)?(struct|enum|trait)\s+([A-Z]\w*)");
    let impl_re = re(&IMPL_RE, r"^\s*impl(?:<[^>]*>)?\s+(?:[A-Z]\w*\s+for\s+)?([A-Z]\w*)");
    let qual_re = re(&QUAL_CALL, r"\b([A-Z]\w+)::([a-z_]\w*)\s*\(");
    let mod_re = re(&MOD_CALL, r"\b([a-z_]\w*)::([a-z_]\w*)\s*\(");
    let dot_re = re(&DOT_CALL, r"\.([a-z_][a-z0-9_]{2,})\s*\(");
    let path_re = re(&PATH_MOD, r#"#\[path\s*=\s*"([^"]+)"\]"#);
    let mcp_re = re(&MCP_TOOL, r#"^\s*\("([a-z][a-z0-9_]+)",\s*""#);

    let skip_types = ["Vec", "String", "Option", "Result", "Box", "Arc", "Mutex", "RwLock", "HashMap", "HashSet", "BTreeMap", "BTreeSet", "Value", "Path", "PathBuf", "Self", "Err", "Ok", "Some", "None", "Json"];
    let skip_mods = ["std", "core", "alloc", "serde", "serde_json", "tokio", "fmt", "str", "fs", "io", "env", "time", "thread", "sync", "cmp", "iter"];
    let skip_methods = [
        "len", "is_empty", "push", "pop", "get", "get_mut", "insert", "remove", "iter", "iter_mut",
        "into_iter", "collect", "map", "filter", "filter_map", "flat_map", "flatten", "for_each",
        "any", "all", "find", "position", "count", "sum", "fold", "take", "skip", "rev", "zip",
        "enumerate", "cloned", "copied", "unwrap", "unwrap_or", "unwrap_or_else", "unwrap_or_default",
        "expect", "clone", "to_string", "to_owned", "to_vec", "as_str", "as_ref", "as_mut",
        "as_slice", "as_bytes", "as_deref", "trim", "trim_start", "trim_end", "contains",
        "starts_with", "ends_with", "strip_prefix", "strip_suffix", "split", "rsplit", "split_once",
        "join", "lines", "chars", "bytes", "parse", "min", "max", "clamp", "ok", "err", "is_some",
        "is_none", "is_ok", "is_err", "and_then", "or_else", "map_err", "ok_or", "ok_or_else",
        "borrow", "borrow_mut", "lock", "push_str", "extend", "sort", "sort_by", "retain", "clear",
        "drain", "replace", "exists", "is_file", "is_dir", "display", "to_lowercase",
        "to_ascii_lowercase", "to_uppercase", "to_ascii_uppercase", "saturating_sub",
        "saturating_add", "saturating_mul", "entry", "or_insert", "or_insert_with", "or_default",
        "first", "last", "file_type", "is_symlink", "parent", "as_os_str", "file_stem", "to_str",
        "to_string_lossy", "into_owned", "captures", "captures_iter", "find_iter", "replace_all",
        "get_or_init", "into", "from", "default", "query_row", "query_map", "prepare", "execute",
        "execute_batch", "is_some_and", "is_ok_and", "to_path_buf", "ancestors",
        "eq_ignore_ascii_case", "is_ascii_alphanumeric",
        "next", "skip_while", "windows", "map_or", "transpose", "components",
    ];

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("mod");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let mut owner_stack: Vec<(i32, String)> = Vec::new();
    let mut pending_impl: Option<(i32, String)> = None;
    let mut depth = 0i32;

    for (idx, line) in lines.iter().enumerate() {
        let cur_owner = owner_stack.last().map(|(_, n)| n.as_str()).unwrap_or(stem);
        let (line_delta, saw_open) = rust_brace_delta(line);
        for route in http_routes(line) {
            push_edge(&mut seen, &mut edges, cur_owner, idx + 1, &route, "", "http_route");
        }
        if let Some(cap) = path_re.captures(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &cap[1], "", "mod_path");
        }
        if let Some(cap) = mcp_re.captures(line) {
            syms.push((cap[1].into(), format!("mcp_tool.{}", &cap[1]), "mcp_tool".into(), sig_clip(line), idx + 1, idx + 1, String::new()));
        }
        if let Some(cap) = type_re.captures(line) {
            let kind = cap[1].to_string();
            let tname = cap[2].to_string();
            let end = find_brace_end_rust(&lines, idx);
            syms.push((tname.clone(), format!("{stem}.{tname}"), kind, sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(cap) = impl_re.captures(line) {
            if saw_open {
                owner_stack.push((depth, cap[1].to_string()));
                pending_impl = None;
            } else {
                pending_impl = Some((depth, cap[1].to_string()));
            }
        } else if saw_open {
            if let Some((imp_depth, imp_name)) = pending_impl.take() {
                if depth == imp_depth {
                    owner_stack.push((imp_depth, imp_name));
                }
            }
        } else if line.trim_end().ends_with(';') {
            pending_impl = None;
        }
        if let Some(cap) = fn_re.captures(line) {
            let fname = cap[1].to_string();
            let qname = if owner_stack.is_empty() {
                format!("{stem}::{fname}")
            } else {
                let owner = owner_stack.last().map(|(_, n)| n.as_str()).unwrap_or(stem);
                format!("{owner}::{fname}")
            };
            let end = find_brace_end_rust(&lines, idx);
            syms.push((fname, qname.clone(), "func".into(), sig_clip(line), idx + 1, end, String::new()));
            for (lidx, bl) in lines.iter().enumerate().take(end).skip(idx) {
                for route in http_routes(bl) {
                    push_edge(&mut seen, &mut edges, &qname, lidx + 1, &route, "", "http_route");
                }
                for c in qual_re.captures_iter(bl) {
                    if !skip_types.contains(&&c[1]) {
                        push_edge(&mut seen, &mut edges, &qname, lidx + 1, &c[1], &c[2], "call");
                    }
                }
                for c in mod_re.captures_iter(bl) {
                    if !skip_mods.contains(&&c[1]) {
                        push_edge(&mut seen, &mut edges, &qname, lidx + 1, &c[1], &c[2], "call");
                    }
                }
                for c in dot_re.captures_iter(bl) {
                    if !skip_methods.contains(&&c[1]) {
                        push_edge(&mut seen, &mut edges, &qname, lidx + 1, &c[1], "", "call");
                    }
                }
            }
        }
        depth += line_delta;
        while owner_stack.last().is_some_and(|(d, _)| depth <= *d) {
            owner_stack.pop();
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_gd(path: &Path, text: &str, autoloads: &BTreeMap<String, String>) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static CLS_NAME: OnceLock<Regex> = OnceLock::new();
    static EXTENDS: OnceLock<Regex> = OnceLock::new();
    static FUNC: OnceLock<Regex> = OnceLock::new();
    static SIGNAL: OnceLock<Regex> = OnceLock::new();
    static CONST_RE: OnceLock<Regex> = OnceLock::new();
    static PRELOAD: OnceLock<Regex> = OnceLock::new();
    static CALL_DOT: OnceLock<Regex> = OnceLock::new();

    let cls_re = re(&CLS_NAME, r"^\s*class_name\s+([A-Za-z_]\w*)");
    let ext_re = re(&EXTENDS, r"^\s*extends\s+([A-Za-z_]\w*)");
    let fn_re = re(&FUNC, r"^\s*(?:static\s+)?func\s+([A-Za-z_]\w*)\s*\(");
    let sig_re = re(&SIGNAL, r"^\s*signal\s+([A-Za-z_]\w*)");
    let const_re = re(&CONST_RE, r"^\s*const\s+([A-Z][A-Z0-9_]*)");
    let preload_re = re(&PRELOAD, r#"(?:preload|load)\s*\(\s*["']res://([^"']+)["']"#);
    let call_re = re(&CALL_DOT, r"\b([A-Za-z_]\w*)\.([A-Za-z_]\w*)\s*\(");

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("script");
    let mut meta = FileMeta { line_count: lines.len(), ..Default::default() };
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();

    for line in &lines {
        if meta.class_name.is_empty() {
            if let Some(c) = cls_re.captures(line) {
                meta.class_name = c[1].to_string();
            }
        }
        if meta.extends_name.is_empty() {
            if let Some(c) = ext_re.captures(line) {
                meta.extends_name = c[1].to_string();
            }
        }
    }
    let owner = if meta.class_name.is_empty() { stem } else { meta.class_name.as_str() };
    if !meta.class_name.is_empty() {
        syms.push((meta.class_name.clone(), meta.class_name.clone(), "class".into(), format!("class_name {}", meta.class_name), 1, lines.len().max(1), String::new()));
    }

    for (idx, line) in lines.iter().enumerate() {
        for c in preload_re.captures_iter(line) {
            push_edge(&mut seen, &mut edges, owner, idx + 1, &c[1], "", "preload");
        }
        if let Some(c) = sig_re.captures(line) {
            syms.push((c[1].into(), format!("{owner}.{}", &c[1]), "signal".into(), sig_clip(line), idx + 1, idx + 1, String::new()));
        } else if let Some(c) = const_re.captures(line) {
            syms.push((c[1].into(), format!("{owner}.{}", &c[1]), "const".into(), sig_clip(line), idx + 1, idx + 1, String::new()));
        } else if let Some(c) = fn_re.captures(line) {
            let fname = c[1].to_string();
            let qname = format!("{owner}.{fname}");
            let end = find_indent_end(&lines, idx, 260);
            syms.push((fname, qname.clone(), "func".into(), sig_clip(line), idx + 1, end, String::new()));
            for (lidx, bl) in lines.iter().enumerate().take(end).skip(idx) {
                for cc in call_re.captures_iter(bl) {
                    let target = &cc[1];
                    let member = &cc[2];
                    if autoloads.contains_key(target) || target.starts_with(|ch: char| ch.is_ascii_uppercase()) {
                        push_edge(&mut seen, &mut edges, &qname, lidx + 1, target, member, "call");
                    }
                }
            }
        }
    }
    (meta, syms, edges)
}

fn extract_tscn(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static EXT_RES: OnceLock<Regex> = OnceLock::new();
    let ext_re = re(&EXT_RES, r#"\[ext_resource\b[^\]]*path="res://([^"]+)""#);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("scene");
    let lines: Vec<&str> = text.lines().collect();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let syms = vec![(format!("scene:{stem}"), format!("scene:{stem}"), "scene".into(), format!("scene {stem}"), 1, lines.len().clamp(1, 40), String::new())];
    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = ext_re.captures(line) {
            let kind = if c[1].ends_with(".gd") { "scene_script" } else { "preload" };
            push_edge(&mut seen, &mut edges, &format!("scene:{stem}"), idx + 1, &c[1], "", kind);
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_shader(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static UNI_RE: OnceLock<Regex> = OnceLock::new();
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    let uni_re = re(&UNI_RE, r"^\s*uniform\s+\w+\s+([A-Za-z_]\w*)");
    let fn_re = re(&FN_RE, r"^\s*(?:fn|void|float|vec\d|half\d?|fixed\d?|int|bool|float\d)\s+([A-Za-z_]\w*)\s*\(");
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("shader");
    let mut syms = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = uni_re.captures(line) {
            syms.push((c[1].into(), format!("{stem}.{}", &c[1]), "uniform".into(), sig_clip(line), idx + 1, idx + 1, String::new()));
        } else if let Some(c) = fn_re.captures(line) {
            let end = find_brace_end(&lines, idx, 180);
            syms.push((c[1].into(), format!("{stem}.{}", &c[1]), "shader_fn".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, Vec::new())
}

fn extract_csharp_unity(path: &Path, _rel_path: &str, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static TYPE_RE: OnceLock<Regex> = OnceLock::new();
    static METHOD_RE: OnceLock<Regex> = OnceLock::new();
    static USING_RE: OnceLock<Regex> = OnceLock::new();
    static CALL_RE: OnceLock<Regex> = OnceLock::new();

    let type_re = re(&TYPE_RE, r"^\s*(?:(?:public|private|internal|protected|static|abstract|sealed|partial)\s+)*(class|struct|interface|record|enum)\s+([A-Z]\w*)(?:\s*:\s*([A-Za-z0-9_., <>]+))?");
    let meth_re = re(&METHOD_RE, r"^\s*(?:(?:public|private|internal|protected|static|virtual|override|async|abstract|new)\s+)+[\w<>\[\], ?]+\s+([A-Za-z_]\w*)\s*\(");
    let using_re = re(&USING_RE, r"^\s*using\s+([A-Za-z0-9_.]+)\s*;");
    let call_re = re(&CALL_RE, r"\b([A-Z]\w+)\.([A-Za-z_]\w*)\s*\(");

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("cs");
    let mut meta = FileMeta { line_count: lines.len(), ..Default::default() };
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let mut owner_stack: Vec<(i32, String)> = Vec::new();
    let mut depth = 0i32;

    for (idx, line) in lines.iter().enumerate() {
        let cur_owner = owner_stack.last().map(|(_, n)| n.as_str()).unwrap_or(stem);
        if let Some(c) = using_re.captures(line) {
            push_edge(&mut seen, &mut edges, cur_owner, idx + 1, &c[1], "", "import");
        }
        if let Some(c) = type_re.captures(line) {
            let kind = c[1].to_string();
            let tname = c[2].to_string();
            if meta.class_name.is_empty() {
                meta.class_name = tname.clone();
                if let Some(ext) = c.get(3) {
                    meta.extends_name = ext.as_str().split(',').next().unwrap_or("").trim().to_string();
                }
            }
            let end = find_brace_end(&lines, idx, 600);
            syms.push((tname.clone(), format!("{stem}.{tname}"), kind, sig_clip(line), idx + 1, end, String::new()));
            if line.contains('{') {
                owner_stack.push((depth, tname));
            }
        } else if let Some(c) = meth_re.captures(line) {
            let fname = c[1].to_string();
            if !matches!(fname.as_str(), "if" | "for" | "foreach" | "while" | "switch" | "catch" | "using" | "lock" | "return" | "new") {
                let qname = format!("{cur_owner}.{fname}");
                let end = find_brace_end(&lines, idx, 260);
                syms.push((fname, qname.clone(), "cs_method".into(), sig_clip(line), idx + 1, end, String::new()));
                for (lidx, bl) in lines.iter().enumerate().take(end).skip(idx) {
                    for cc in call_re.captures_iter(bl) {
                        if !matches!(&cc[1], "Debug" | "Mathf" | "Math" | "String" | "Convert" | "Vector2" | "Vector3" | "Quaternion" | "Color" | "Object") {
                            push_edge(&mut seen, &mut edges, &qname, lidx + 1, &cc[1], &cc[2], "call");
                        }
                    }
                }
            }
        }
        depth += brace_delta(line).0;
        while owner_stack.last().is_some_and(|(d, _)| depth <= *d) {
            owner_stack.pop();
        }
    }
    (meta, syms, edges)
}

fn extract_unity_meta(rel_path: &str, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static GUID_RE: OnceLock<Regex> = OnceLock::new();
    let guid_re = re(&GUID_RE, r"(?m)^guid:\s*([0-9a-fA-F]{32})");
    let mut meta = FileMeta { line_count: text.lines().count(), ..Default::default() };
    if let Some(c) = guid_re.captures(text) {
        let cs_rel = rel_path.strip_suffix(".meta").unwrap_or(rel_path).to_string();
        meta.unity_guid = Some((c[1].to_ascii_lowercase(), cs_rel));
    }
    (meta, Vec::new(), Vec::new())
}

fn extract_unity_scene_or_prefab(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static SCRIPT_GUID: OnceLock<Regex> = OnceLock::new();
    let guid_re = re(&SCRIPT_GUID, r"m_Script:\s*\{[^}]*guid:\s*([0-9a-fA-F]{32})");
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("prefab");
    let lines: Vec<&str> = text.lines().collect();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let syms = vec![(format!("unity:{stem}"), format!("unity:{stem}"), "scene".into(), format!("unity asset {stem}"), 1, lines.len().clamp(1, 30), String::new())];
    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = guid_re.captures(line) {
            push_edge(&mut seen, &mut edges, &format!("unity:{stem}"), idx + 1, &c[1].to_ascii_lowercase(), "", "unity_script_guid");
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_unity_asmdef(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("asmdef");
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let mut syms = Vec::new();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
        let name = v.get("name").and_then(|x| x.as_str()).unwrap_or(stem);
        syms.push((name.into(), format!("asmdef:{name}"), "asmdef".into(), format!("asmdef {name}"), 1, text.lines().count().max(1), String::new()));
        if let Some(arr) = v.get("references").and_then(|x| x.as_array()) {
            for r in arr {
                if let Some(rs) = r.as_str() {
                    push_edge(&mut seen, &mut edges, name, 1, rs, "", "import");
                }
            }
        }
    }
    (FileMeta { line_count: text.lines().count(), ..Default::default() }, syms, edges)
}

fn extract_unreal_uproject(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("uproject");
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let syms = vec![(stem.into(), format!("uproject:{stem}"), "uproject".into(), format!("uproject {stem}"), 1, text.lines().count().max(1), String::new())];
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
        if let Some(mods) = v.get("Modules").and_then(|x| x.as_array()) {
            for m in mods {
                if let Some(name) = m.get("Name").and_then(|x| x.as_str()) {
                    push_edge(&mut seen, &mut edges, stem, 1, name, "", "ue_module");
                }
            }
        }
        if let Some(plugs) = v.get("Plugins").and_then(|x| x.as_array()) {
            for p in plugs {
                if let Some(name) = p.get("Name").and_then(|x| x.as_str()) {
                    push_edge(&mut seen, &mut edges, stem, 1, name, "", "ue_plugin");
                }
            }
        }
    }
    (FileMeta { line_count: text.lines().count(), ..Default::default() }, syms, edges)
}

fn extract_cpp_unreal(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static TYPE_RE: OnceLock<Regex> = OnceLock::new();
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    static INC_RE: OnceLock<Regex> = OnceLock::new();
    static UE_MACRO: OnceLock<Regex> = OnceLock::new();

    let type_re = re(&TYPE_RE, r"^\s*(?:class|struct|enum\s+class)\s+(?:[A-Z0-9_]+_API\s+)?([A-Z]\w*)\b");
    let fn_re = re(&FN_RE, r"^(?:static\s+|inline\s+|virtual\s+|FORCEINLINE\s+)?(?:[\w:*&<>]+\s+)+([A-Za-z_]\w*(?:::\w+)?)\s*\([^;]*$");
    let inc_re = re(&INC_RE, r#"^\s*#include\s+["<]([^">]+)[">]"#);
    let ue_re = re(&UE_MACRO, r"^\s*(UCLASS|USTRUCT|UENUM|UINTERFACE|UFUNCTION|UPROPERTY)\s*\(");

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("cpp");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let mut last_ue_macro = String::new();

    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = inc_re.captures(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "include");
        }
        if let Some(c) = ue_re.captures(line) {
            last_ue_macro = c[1].to_string();
            continue;
        }
        if let Some(c) = type_re.captures(line) {
            let tname = c[1].to_string();
            let end = find_brace_end(&lines, idx, 400);
            let kind = if !last_ue_macro.is_empty() { last_ue_macro.to_ascii_lowercase() } else { "class".into() };
            syms.push((tname.clone(), format!("{stem}.{tname}"), kind, sig_clip(line), idx + 1, end, std::mem::take(&mut last_ue_macro)));
        } else if let Some(c) = fn_re.captures(line) {
            let fname = c[1].to_string();
            let short = fname.rsplit("::").next().unwrap_or(&fname).to_string();
            if !matches!(short.as_str(), "if" | "for" | "while" | "switch" | "return") {
                let end = find_brace_end(&lines, idx, 260);
                let kind = if !last_ue_macro.is_empty() { last_ue_macro.to_ascii_lowercase() } else { "c_func".into() };
                syms.push((short, fname, kind, sig_clip(line), idx + 1, end, std::mem::take(&mut last_ue_macro)));
            }
        } else if !line.trim().is_empty() && !line.trim_start().starts_with("//") {
            last_ue_macro.clear();
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_qml(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    static SIG_RE: OnceLock<Regex> = OnceLock::new();
    static SD_CALL: OnceLock<Regex> = OnceLock::new();
    let fn_re = re(&FN_RE, r"^\s*function\s+([A-Za-z_]\w*)\s*\(");
    let sig_re = re(&SIG_RE, r"^\s*signal\s+([A-Za-z_]\w*)");
    let sd_re = re(&SD_CALL, r#"\bsd\.call\s*\(\s*["']([A-Za-z0-9_.-]+)["']"#);
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("qml");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    for (idx, line) in lines.iter().enumerate() {
        for c in sd_re.captures_iter(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "plugin_call");
        }
        if let Some(c) = sig_re.captures(line) {
            syms.push((c[1].into(), format!("{stem}.{}", &c[1]), "signal".into(), sig_clip(line), idx + 1, idx + 1, String::new()));
        } else if let Some(c) = fn_re.captures(line) {
            let end = find_brace_end(&lines, idx, 180);
            syms.push((c[1].into(), format!("{stem}.{}", &c[1]), "qml_func".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_js_ts(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    static ARROW_RE: OnceLock<Regex> = OnceLock::new();
    static CLS_RE: OnceLock<Regex> = OnceLock::new();
    static IMP_RE: OnceLock<Regex> = OnceLock::new();
    let fn_re = re(&FN_RE, r"^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s+([A-Za-z_$]\w*)\s*[<(]");
    let arrow_re = re(&ARROW_RE, r"^\s*(?:export\s+)?(?:const|let)\s+([A-Za-z_$]\w*)\s*=\s*(?:async\s*)?\([^)]*\)\s*(?::[^=]+)?=>");
    let cls_re = re(&CLS_RE, r"^\s*(?:export\s+)?(?:abstract\s+)?(class|interface|type|enum)\s+([A-Z]\w*)");
    let imp_re = re(&IMP_RE, r#"^\s*import\s+.*?\s+from\s+["']([^"']+)["']"#);
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("js");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    for (idx, line) in lines.iter().enumerate() {
        for route in http_routes(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &route, "", "http_route");
        }
        if let Some(c) = imp_re.captures(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "import");
        }
        if let Some(c) = cls_re.captures(line) {
            let end = find_brace_end(&lines, idx, 400);
            syms.push((c[2].into(), format!("{stem}.{}", &c[2]), c[1].into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = fn_re.captures(line) {
            let end = find_brace_end(&lines, idx, 220);
            syms.push((c[1].into(), format!("{stem}.{}", &c[1]), "js_func".into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = arrow_re.captures(line) {
            let end = find_brace_end(&lines, idx, 180);
            syms.push((c[1].into(), format!("{stem}.{}", &c[1]), "js_func".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_python(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static CLS_RE: OnceLock<Regex> = OnceLock::new();
    static DEF_RE: OnceLock<Regex> = OnceLock::new();
    static IMP_RE: OnceLock<Regex> = OnceLock::new();
    let cls_re = re(&CLS_RE, r"^\s*class\s+([A-Za-z_]\w*)");
    let def_re = re(&DEF_RE, r"^\s*(?:async\s+)?def\s+([A-Za-z_]\w*)\s*\(");
    let imp_re = re(&IMP_RE, r"^\s*(?:from\s+([A-Za-z0-9_.]+)\s+import|import\s+([A-Za-z0-9_.]+))");
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("py");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let mut owner_stack: Vec<(usize, String)> = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.chars().take_while(|c| c.is_whitespace()).count();
        while owner_stack.last().is_some_and(|(d, _)| indent <= *d) {
            owner_stack.pop();
        }
        let cur_owner = owner_stack.last().map(|(_, n)| n.as_str()).unwrap_or(stem);
        for route in http_routes(line) {
            push_edge(&mut seen, &mut edges, cur_owner, idx + 1, &route, "", "http_route");
        }
        if let Some(c) = imp_re.captures(line) {
            let modname = c.get(1).or_else(|| c.get(2)).unwrap().as_str();
            push_edge(&mut seen, &mut edges, cur_owner, idx + 1, modname, "", "import");
        } else if let Some(c) = cls_re.captures(line) {
            let cname = c[1].to_string();
            let end = find_indent_end(&lines, idx, 400);
            syms.push((cname.clone(), format!("{stem}.{cname}"), "class".into(), sig_clip(line), idx + 1, end, String::new()));
            owner_stack.push((indent, cname));
        } else if let Some(c) = def_re.captures(line) {
            let fname = c[1].to_string();
            let end = find_indent_end(&lines, idx, 260);
            syms.push((fname.clone(), format!("{cur_owner}.{fname}"), "py_func".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_go(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static TYPE_RE: OnceLock<Regex> = OnceLock::new();
    static FUNC_RE: OnceLock<Regex> = OnceLock::new();
    let type_re = re(&TYPE_RE, r"^\s*type\s+([A-Z]\w*)\s+(struct|interface)\b");
    let fn_re = re(&FUNC_RE, r"^\s*func\s+(?:\([^)]*\s+\*?([A-Za-z_]\w*)\)\s+)?([A-Za-z_]\w*)\s*\(");
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("go");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    for (idx, line) in lines.iter().enumerate() {
        for route in http_routes(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &route, "", "http_route");
        }
        if let Some(c) = type_re.captures(line) {
            let end = find_brace_end(&lines, idx, 300);
            syms.push((c[1].into(), format!("{stem}.{}", &c[1]), c[2].into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = fn_re.captures(line) {
            let recv = c.get(1).map(|m| m.as_str()).unwrap_or(stem);
            let end = find_brace_end(&lines, idx, 260);
            syms.push((c[2].into(), format!("{recv}.{}", &c[2]), "go_func".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_java(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static TYPE_RE: OnceLock<Regex> = OnceLock::new();
    static METH_RE: OnceLock<Regex> = OnceLock::new();
    let type_re = re(&TYPE_RE, r"^\s*(?:(?:public|private|protected|abstract|final|static)\s+)*(class|interface|enum|record)\s+([A-Z]\w*)");
    let meth_re = re(&METH_RE, r"^\s*(?:(?:public|private|protected|static|final|synchronized|abstract)\s+)+[\w<>\[\], ?]+\s+([a-zA-Z_]\w*)\s*\(");
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("java");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let mut owner = stem.to_string();
    for (idx, line) in lines.iter().enumerate() {
        for route in http_routes(line) {
            push_edge(&mut seen, &mut edges, &owner, idx + 1, &route, "", "http_route");
        }
        if let Some(c) = type_re.captures(line) {
            owner = c[2].to_string();
            let end = find_brace_end(&lines, idx, 500);
            syms.push((owner.clone(), format!("{stem}.{owner}"), c[1].into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = meth_re.captures(line) {
            let fname = c[1].to_string();
            if !matches!(fname.as_str(), "if" | "for" | "while" | "switch" | "catch" | "return") {
                let end = find_brace_end(&lines, idx, 240);
                syms.push((fname.clone(), format!("{owner}.{fname}"), "java_method".into(), sig_clip(line), idx + 1, end, String::new()));
            }
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_kotlin(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static TYPE_RE: OnceLock<Regex> = OnceLock::new();
    static FUN_RE: OnceLock<Regex> = OnceLock::new();
    let type_re = re(&TYPE_RE, r"^\s*(?:(?:public|private|internal|protected|open|abstract|sealed|data|enum)\s+)*(class|object|interface)\s+([A-Z]\w*)");
    let fun_re = re(&FUN_RE, r"^\s*(?:(?:public|private|internal|protected|override|suspend|inline|operator|open)\s+)*fun\s+(?:<[^>]+>\s+)?(?:([A-Z]\w*)\.)?([a-zA-Z_]\w*)\s*\(");
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("kt");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let mut owner = stem.to_string();
    for (idx, line) in lines.iter().enumerate() {
        for route in http_routes(line) {
            push_edge(&mut seen, &mut edges, &owner, idx + 1, &route, "", "http_route");
        }
        if let Some(c) = type_re.captures(line) {
            owner = c[2].to_string();
            let end = find_brace_end(&lines, idx, 500);
            syms.push((owner.clone(), format!("{stem}.{owner}"), c[1].into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = fun_re.captures(line) {
            let recv = c.get(1).map(|m| m.as_str()).unwrap_or(&owner);
            let end = find_brace_end(&lines, idx, 240);
            syms.push((c[2].into(), format!("{recv}.{}", &c[2]), "kt_fun".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_swift(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static TYPE_RE: OnceLock<Regex> = OnceLock::new();
    static FUN_RE: OnceLock<Regex> = OnceLock::new();
    let type_re = re(&TYPE_RE, r"^\s*(?:(?:public|private|internal|fileprivate|open|final)\s+)*(struct|class|actor|enum|protocol|extension)\s+([A-Z]\w*)");
    let fun_re = re(&FUN_RE, r"^\s*(?:@[A-Za-z0-9_()]+\s+)*(?:(?:public|private|internal|fileprivate|static|class|override|mutating|nonisolated)\s+)*func\s+([a-zA-Z_]\w*)\s*[(<]");
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("swift");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let mut owner = stem.to_string();
    for (idx, line) in lines.iter().enumerate() {
        for route in http_routes(line) {
            push_edge(&mut seen, &mut edges, &owner, idx + 1, &route, "", "http_route");
        }
        if let Some(c) = type_re.captures(line) {
            owner = c[2].to_string();
            let end = find_brace_end(&lines, idx, 500);
            syms.push((owner.clone(), format!("{stem}.{owner}"), c[1].into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = fun_re.captures(line) {
            let end = find_brace_end(&lines, idx, 240);
            syms.push((c[1].into(), format!("{owner}.{}", &c[1]), "swift_func".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_php(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static TYPE_RE: OnceLock<Regex> = OnceLock::new();
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    let type_re = re(&TYPE_RE, r"^\s*(?:(?:abstract|final|readonly)\s+)*(class|interface|trait|enum)\s+([A-Z]\w*)");
    let fn_re = re(&FN_RE, r"^\s*(?:(?:public|private|protected|static|abstract|final)\s+)*function\s+([a-zA-Z_]\w*)\s*\(");
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("php");
    let mut syms = Vec::new();
    let mut owner = stem.to_string();
    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = type_re.captures(line) {
            owner = c[2].to_string();
            let end = find_brace_end(&lines, idx, 400);
            syms.push((owner.clone(), format!("{stem}.{owner}"), c[1].into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = fn_re.captures(line) {
            let end = find_brace_end(&lines, idx, 220);
            syms.push((c[1].into(), format!("{owner}.{}", &c[1]), "php_func".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, Vec::new())
}

fn extract_ruby(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static TYPE_RE: OnceLock<Regex> = OnceLock::new();
    static DEF_RE: OnceLock<Regex> = OnceLock::new();
    static REQ_RE: OnceLock<Regex> = OnceLock::new();
    let type_re = re(&TYPE_RE, r"^\s*(module|class)\s+([A-Z][A-Za-z0-9_:]*)");
    let def_re = re(&DEF_RE, r"^\s*def\s+(?:self\.)?([a-zA-Z_]\w*[!?=]?)");
    let req_re = re(&REQ_RE, r#"^\s*require(?:_relative)?\s+["']([^"']+)["']"#);
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("rb");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let mut owner = stem.to_string();
    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = req_re.captures(line) {
            push_edge(&mut seen, &mut edges, &owner, idx + 1, &c[1], "", "import");
        } else if let Some(c) = type_re.captures(line) {
            owner = c[2].to_string();
            let end = find_indent_end(&lines, idx, 400);
            syms.push((owner.clone(), format!("{stem}.{owner}"), c[1].into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = def_re.captures(line) {
            let end = find_indent_end(&lines, idx, 200);
            syms.push((c[1].into(), format!("{owner}.{}", &c[1]), "rb_def".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_lua(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    let fn_re = re(&FN_RE, r"^\s*(?:local\s+)?function\s+([A-Za-z_][\w.:]*)\s*\(");
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("lua");
    let mut syms = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = fn_re.captures(line) {
            let end = find_indent_end(&lines, idx, 200);
            syms.push((c[1].into(), format!("{stem}.{}", &c[1]), "lua_func".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, Vec::new())
}

/// Vue / Svelte / Astro Single-File Components: delegates `<script>` / frontmatter `---` blocks
/// to `extract_js_ts` with exact line-number offsets, plus style/template references.
fn extract_sfc(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static SCRIPT_OPEN: OnceLock<Regex> = OnceLock::new();
    static SCRIPT_CLOSE: OnceLock<Regex> = OnceLock::new();
    static STYLE_IMP: OnceLock<Regex> = OnceLock::new();
    static COMP_TAG: OnceLock<Regex> = OnceLock::new();
    let open_re = re(&SCRIPT_OPEN, r"(?i)<script(?:\s[^>]*)?>");
    let close_re = re(&SCRIPT_CLOSE, r"(?i)</script>");
    let style_re = re(&STYLE_IMP, r#"@import\s+["']([^"']+)["']"#);
    let comp_re = re(&COMP_TAG, r"<([A-Z][A-Za-z0-9_]*)(?:\s|/?>)");

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("component");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();

    // Astro frontmatter `--- ... ---`
    let mut idx = 0usize;
    if path.extension().and_then(|s| s.to_str()) == Some("astro")
        && lines.first().is_some_and(|l| l.trim() == "---")
    {
        if let Some(end_rel) = lines.iter().skip(1).position(|l| l.trim() == "---") {
            let block = lines[1..1 + end_rel].join("\n");
            let (_, s, e) = extract_js_ts(path, &block);
            for (name, qn, kind, sig, st, en, doc) in s {
                syms.push((name, qn, kind, sig, st + 1, en + 1, doc));
            }
            for (cs, ln, tn, tm, kind) in e {
                push_edge(&mut seen, &mut edges, &cs, ln + 1, &tn, &tm, &kind);
            }
            idx = end_rel + 2;
        }
    }

    while idx < lines.len() {
        let line = lines[idx];
        if open_re.is_match(line) && !close_re.is_match(line) {
            let start = idx + 1;
            let mut end = start;
            while end < lines.len() && !close_re.is_match(lines[end]) {
                end += 1;
            }
            let block = lines[start..end].join("\n");
            let (_, s, e) = extract_js_ts(path, &block);
            for (name, qn, kind, sig, st, en, doc) in s {
                syms.push((name, qn, kind, sig, st + start, en + start, doc));
            }
            for (cs, ln, tn, tm, kind) in e {
                push_edge(&mut seen, &mut edges, &cs, ln + start, &tn, &tm, &kind);
            }
            idx = end.saturating_add(1);
            continue;
        }
        if let Some(c) = style_re.captures(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "import");
        }
        for c in comp_re.captures_iter(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "component_ref");
        }
        idx += 1;
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_html(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static SCRIPT_SRC: OnceLock<Regex> = OnceLock::new();
    static LINK_HREF: OnceLock<Regex> = OnceLock::new();
    static TMPL_ID: OnceLock<Regex> = OnceLock::new();
    static ELEM_ID: OnceLock<Regex> = OnceLock::new();
    let script_re = re(&SCRIPT_SRC, r#"(?i)<script[^>]*\bsrc=["']([^"']+)["']"#);
    let link_re = re(&LINK_HREF, r#"(?i)<link[^>]*\bhref=["']([^"']+)["']"#);
    let tmpl_re = re(&TMPL_ID, r#"(?i)<template[^>]*\bid=["']([^"']+)["']"#);
    let id_re = re(&ELEM_ID, r#"(?i)<(?:section|main|header|footer|nav|form|dialog)\b[^>]*\bid=["']([^"']+)["']"#);

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("page");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();

    for (idx, line) in lines.iter().enumerate() {
        for c in script_re.captures_iter(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "script_src");
        }
        for c in link_re.captures_iter(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "link_href");
        }
        if let Some(c) = tmpl_re.captures(line) {
            syms.push((c[1].into(), format!("{stem}#{}", &c[1]), "template".into(), sig_clip(line), idx + 1, idx + 1, String::new()));
        } else if let Some(c) = id_re.captures(line) {
            syms.push((c[1].into(), format!("{stem}#{}", &c[1]), "html_section".into(), sig_clip(line), idx + 1, idx + 1, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_css(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static IMP_RE: OnceLock<Regex> = OnceLock::new();
    static AT_RE: OnceLock<Regex> = OnceLock::new();
    static SEL_RE: OnceLock<Regex> = OnceLock::new();
    static VAR_RE: OnceLock<Regex> = OnceLock::new();
    let imp_re = re(&IMP_RE, r#"^\s*@(?:import|use|forward)\s+["']([^"']+)["']"#);
    let at_re = re(&AT_RE, r"^\s*@(mixin|function|keyframes)\s+([A-Za-z_][\w-]*)");
    let sel_re = re(&SEL_RE, r"^\s*([.#][A-Za-z_][\w-]*)\s*(?:,|\{)");
    let var_re = re(&VAR_RE, r"^\s*(--[A-Za-z_][\w-]*)\s*:");

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("style");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();

    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = imp_re.captures(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "import");
        } else if let Some(c) = at_re.captures(line) {
            let end = find_brace_end(&lines, idx, 160);
            syms.push((c[2].into(), format!("{stem}.{}", &c[2]), format!("css_{}", &c[1]), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = sel_re.captures(line) {
            let end = find_brace_end(&lines, idx, 100);
            syms.push((c[1].into(), format!("{stem}{}", &c[1]), "css_rule".into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = var_re.captures(line) {
            syms.push((c[1].into(), format!("{stem}:{}", &c[1]), "css_var".into(), sig_clip(line), idx + 1, idx + 1, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_sql(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static CREATE_RE: OnceLock<Regex> = OnceLock::new();
    static REF_RE: OnceLock<Regex> = OnceLock::new();
    let create_re = re(
        &CREATE_RE,
        r"(?i)^\s*CREATE\s+(?:OR\s+REPLACE\s+)?(?:TEMP(?:ORARY)?\s+|UNIQUE\s+|MATERIALIZED\s+)?(TABLE|VIEW|FUNCTION|PROCEDURE|TRIGGER|INDEX|TYPE)\s+(?:IF\s+NOT\s+EXISTS\s+)?(?:[A-Za-z_]\w*\.)?([A-Za-z_]\w*)",
    );
    let ref_re = re(&REF_RE, r"(?i)\b(?:FROM|JOIN|REFERENCES)\s+(?:[A-Za-z_]\w*\.)?([A-Za-z_]\w*)");

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("schema");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("--") {
            continue;
        }
        if let Some(c) = create_re.captures(line) {
            let kind = format!("sql_{}", c[1].to_ascii_lowercase());
            let name = c[2].to_string();
            let mut end = idx + 1;
            while end < lines.len() && end < idx + 120 && !lines[end - 1].contains(';') {
                end += 1;
            }
            syms.push((name.clone(), format!("{stem}.{name}"), kind, sig_clip(line), idx + 1, end, String::new()));
        }
        for c in ref_re.captures_iter(line) {
            let tgt = c[1].to_string();
            if !matches!(tgt.to_ascii_lowercase().as_str(), "select" | "lateral" | "unnest" | "values" | "generate_series") {
                push_edge(&mut seen, &mut edges, stem, idx + 1, &tgt, "", "sql_ref");
            }
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_proto(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static IMP_RE: OnceLock<Regex> = OnceLock::new();
    static DEF_RE: OnceLock<Regex> = OnceLock::new();
    static RPC_RE: OnceLock<Regex> = OnceLock::new();
    let imp_re = re(&IMP_RE, r#"^\s*import\s+(?:public\s+|weak\s+)?"([^"]+)""#);
    let def_re = re(&DEF_RE, r"^\s*(message|service|enum)\s+([A-Za-z_]\w*)");
    let rpc_re = re(&RPC_RE, r"^\s*rpc\s+([A-Za-z_]\w*)\s*\(");

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("proto");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();

    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = imp_re.captures(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "import");
        } else if let Some(c) = def_re.captures(line) {
            let end = find_brace_end(&lines, idx, 220);
            syms.push((c[2].into(), format!("{stem}.{}", &c[2]), format!("proto_{}", &c[1]), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = rpc_re.captures(line) {
            syms.push((c[1].into(), format!("{stem}.{}", &c[1]), "rpc".into(), sig_clip(line), idx + 1, idx + 1, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_graphql(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static DEF_RE: OnceLock<Regex> = OnceLock::new();
    let def_re = re(
        &DEF_RE,
        r"^\s*(?:extend\s+)?(type|interface|input|enum|union|scalar|query|mutation|subscription|fragment)\s+([A-Za-z_]\w*)",
    );
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("schema");
    let mut syms = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = def_re.captures(line) {
            let end = if line.contains('{') { find_brace_end(&lines, idx, 180) } else { idx + 1 };
            syms.push((c[2].into(), format!("{stem}.{}", &c[2]), format!("gql_{}", &c[1]), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, Vec::new())
}

fn extract_shell(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    static SRC_RE: OnceLock<Regex> = OnceLock::new();
    let fn_re = re(&FN_RE, r"^\s*(?:function\s+([A-Za-z_][\w-]*)(?:\s*\(\))?|([A-Za-z_][\w-]*)\s*\(\s*\))\s*\{?");
    let src_re = re(&SRC_RE, r#"^\s*(?:source|\.)\s+["']?([^\s"';]+)"#);

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("script");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();

    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        if let Some(c) = src_re.captures(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "source");
        } else if let Some(c) = fn_re.captures(line) {
            let name = c.get(1).or_else(|| c.get(2)).unwrap().as_str().to_string();
            let end = if line.contains('{') { find_brace_end_hash(&lines, idx, 200) } else { idx + 1 };
            syms.push((name.clone(), format!("{stem}.{name}"), "sh_func".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_terraform(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static BLK2_RE: OnceLock<Regex> = OnceLock::new();
    static BLK1_RE: OnceLock<Regex> = OnceLock::new();
    static SRC_RE: OnceLock<Regex> = OnceLock::new();
    let blk2_re = re(&BLK2_RE, r#"^\s*(resource|data)\s+"([^"]+)"\s+"([^"]+)""#);
    let blk1_re = re(&BLK1_RE, r#"^\s*(module|variable|output|provider)\s+"([^"]+)""#);
    let src_re = re(&SRC_RE, r#"^\s*source\s*=\s*"([^"]+)""#);

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("main");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();

    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = blk2_re.captures(line) {
            let end = find_brace_end_hash(&lines, idx, 160);
            let name = format!("{}.{}", &c[2], &c[3]);
            syms.push((name.clone(), format!("{stem}.{name}"), format!("tf_{}", &c[1]), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = blk1_re.captures(line) {
            let end = find_brace_end_hash(&lines, idx, 160);
            let name = c[2].to_string();
            syms.push((name.clone(), format!("{stem}.{name}"), format!("tf_{}", &c[1]), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = src_re.captures(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "tf_source");
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_dockerfile(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static FROM_RE: OnceLock<Regex> = OnceLock::new();
    static ARG_ENV_RE: OnceLock<Regex> = OnceLock::new();
    let from_re = re(&FROM_RE, r"(?i)^\s*FROM\s+(?:--[^\s]+\s+)*([^\s]+)(?:\s+AS\s+([A-Za-z0-9_.-]+))?");
    let ae_re = re(&ARG_ENV_RE, r"(?i)^\s*(ARG|ENV)\s+([A-Za-z_][A-Za-z0-9_]*)");

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_name().and_then(|s| s.to_str()).unwrap_or("Dockerfile");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();

    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = from_re.captures(line) {
            let image = c[1].to_string();
            let label = c.get(2).map(|m| m.as_str().to_string()).unwrap_or_else(|| image.clone());
            push_edge(&mut seen, &mut edges, stem, idx + 1, &image, "", "docker_from");
            syms.push((label.clone(), format!("{stem}:{label}"), "docker_stage".into(), sig_clip(line), idx + 1, idx + 1, String::new()));
        } else if let Some(c) = ae_re.captures(line) {
            syms.push((c[2].into(), format!("{stem}.{}", &c[2]), format!("docker_{}", c[1].to_ascii_lowercase()), sig_clip(line), idx + 1, idx + 1, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_dart(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static IMP_RE: OnceLock<Regex> = OnceLock::new();
    static CLS_RE: OnceLock<Regex> = OnceLock::new();
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    let imp_re = re(&IMP_RE, r#"^\s*(?:import|part|export)\s+["']([^"']+)["']"#);
    let cls_re = re(&CLS_RE, r"^\s*(?:abstract\s+|sealed\s+|base\s+|final\s+|interface\s+)*(class|mixin|enum|extension)\s+([A-Za-z_]\w*)");
    let fn_re = re(&FN_RE, r"^\s*(?:static\s+|Future<[^>]+>|Stream<[^>]+>|void|int|double|bool|String|dynamic|Widget|[A-Z]\w*\??)\s+([a-z_]\w*)\s*\(");

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("app");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let mut cur_class = String::new();

    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = imp_re.captures(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "import");
        } else if let Some(c) = cls_re.captures(line) {
            cur_class = c[2].to_string();
            let end = find_brace_end(&lines, idx, 320);
            syms.push((cur_class.clone(), format!("{stem}.{cur_class}"), c[1].into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = fn_re.captures(line) {
            let m = c[1].to_string();
            if !matches!(m.as_str(), "if" | "for" | "while" | "switch" | "catch" | "return") {
                let qn = if cur_class.is_empty() { format!("{stem}.{m}") } else { format!("{cur_class}.{m}") };
                let end = if line.contains('{') { find_brace_end(&lines, idx, 180) } else { idx + 1 };
                syms.push((m, qn, "dart_func".into(), sig_clip(line), idx + 1, end, String::new()));
            }
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_zig(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static IMP_RE: OnceLock<Regex> = OnceLock::new();
    static FN_RE: OnceLock<Regex> = OnceLock::new();
    static TYPE_RE: OnceLock<Regex> = OnceLock::new();
    static TEST_RE: OnceLock<Regex> = OnceLock::new();
    let imp_re = re(&IMP_RE, r#"@import\("([^"]+)"\)"#);
    let fn_re = re(&FN_RE, r"^\s*(?:pub\s+)?(?:export\s+|inline\s+)?fn\s+([A-Za-z_]\w*)\s*\(");
    let type_re = re(&TYPE_RE, r"^\s*(?:pub\s+)?const\s+([A-Z]\w*)\s*=\s*(?:packed\s+|extern\s+)?(struct|enum|union)\b");
    let test_re = re(&TEST_RE, r#"^\s*test\s+"([^"]+)""#);

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("main");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();

    for (idx, line) in lines.iter().enumerate() {
        for c in imp_re.captures_iter(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &c[1], "", "import");
        }
        if let Some(c) = type_re.captures(line) {
            let end = find_brace_end(&lines, idx, 260);
            syms.push((c[1].into(), format!("{stem}.{}", &c[1]), c[2].into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = fn_re.captures(line) {
            let end = find_brace_end(&lines, idx, 220);
            syms.push((c[1].into(), format!("{stem}.{}", &c[1]), "zig_func".into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = test_re.captures(line) {
            let end = find_brace_end(&lines, idx, 160);
            syms.push((c[1].into(), format!("{stem}.test.{}", &c[1]), "zig_test".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_elixir(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static MOD_RE: OnceLock<Regex> = OnceLock::new();
    static DEF_RE: OnceLock<Regex> = OnceLock::new();
    static USE_RE: OnceLock<Regex> = OnceLock::new();
    let mod_re = re(&MOD_RE, r"^\s*(defmodule|defprotocol|defimpl)\s+([A-Z][\w.]*)");
    let def_re = re(&DEF_RE, r"^\s*(def|defp|defmacro|defmacrop)\s+([a-z_]\w*[!?]?)");
    let use_re = re(&USE_RE, r"^\s*(?:alias|import|use|require)\s+([A-Z][\w.]*)");

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("app");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let mut cur_mod = String::new();

    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = mod_re.captures(line) {
            cur_mod = c[2].to_string();
            syms.push((cur_mod.clone(), cur_mod.clone(), "ex_module".into(), sig_clip(line), idx + 1, lines.len().min(idx + 120), String::new()));
        } else if let Some(c) = use_re.captures(line) {
            push_edge(&mut seen, &mut edges, if cur_mod.is_empty() { stem } else { &cur_mod }, idx + 1, &c[1], "", "import");
        } else if let Some(c) = def_re.captures(line) {
            let name = c[2].to_string();
            let qn = if cur_mod.is_empty() { format!("{stem}.{name}") } else { format!("{cur_mod}.{name}") };
            syms.push((name, qn, "ex_func".into(), sig_clip(line), idx + 1, idx + 1, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_scala(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static IMP_RE: OnceLock<Regex> = OnceLock::new();
    static CLS_RE: OnceLock<Regex> = OnceLock::new();
    static DEF_RE: OnceLock<Regex> = OnceLock::new();
    let imp_re = re(&IMP_RE, r"^\s*import\s+([A-Za-z0-9_.*{}, ]+)");
    let cls_re = re(&CLS_RE, r"^\s*(?:sealed\s+|abstract\s+|final\s+|case\s+|implicit\s+)*(class|object|trait|enum)\s+([A-Za-z_]\w*)");
    let def_re = re(&DEF_RE, r"^\s*(?:private(?:\[[^\]]+\])?\s+|protected\s+|override\s+|inline\s+)*def\s+([A-Za-z_]\w*)");

    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("app");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    let mut cur_cls = String::new();

    for (idx, line) in lines.iter().enumerate() {
        if let Some(c) = imp_re.captures(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, c[1].trim(), "", "import");
        } else if let Some(c) = cls_re.captures(line) {
            cur_cls = c[2].to_string();
            let end = if line.contains('{') { find_brace_end(&lines, idx, 320) } else { idx + 1 };
            syms.push((cur_cls.clone(), format!("{stem}.{cur_cls}"), c[1].into(), sig_clip(line), idx + 1, end, String::new()));
        } else if let Some(c) = def_re.captures(line) {
            let m = c[1].to_string();
            let qn = if cur_cls.is_empty() { format!("{stem}.{m}") } else { format!("{cur_cls}.{m}") };
            let end = if line.contains('{') { find_brace_end(&lines, idx, 180) } else { idx + 1 };
            syms.push((m, qn, "scala_def".into(), sig_clip(line), idx + 1, end, String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

fn extract_md(path: &Path, text: &str) -> (FileMeta, Vec<SymRec>, Vec<EdgeRec>) {
    static HDR_RE: OnceLock<Regex> = OnceLock::new();
    let hdr_re = re(&HDR_RE, r"^(#{1,3})\s+(.+?)\s*$");
    let lines: Vec<&str> = text.lines().collect();
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("doc");
    let mut syms = Vec::new();
    let mut edges = Vec::new();
    let mut seen = HashSet::new();
    for (idx, line) in lines.iter().enumerate() {
        for route in http_routes(line) {
            push_edge(&mut seen, &mut edges, stem, idx + 1, &route, "", "http_route");
        }
        if let Some(c) = hdr_re.captures(line) {
            let title = c[2].to_string();
            syms.push((title.clone(), format!("{stem}:{title}"), "doc_section".into(), sig_clip(line), idx + 1, (idx + 25).min(lines.len().max(1)), String::new()));
        }
    }
    (FileMeta { line_count: lines.len(), ..Default::default() }, syms, edges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_unity_csharp_meta_and_prefab_guid() {
        let cs = "using UnityEngine;\npublic class PlayerController : MonoBehaviour {\n    public void Jump() {\n        AudioManager.Play(\"jump\");\n    }\n}\n";
        let (m, syms, edges) = extract_file(Path::new("PlayerController.cs"), "Assets/PlayerController.cs", ".cs", cs, &BTreeMap::new());
        assert_eq!(m.class_name, "PlayerController");
        assert!(syms.iter().any(|s| s.0 == "Jump" && s.2 == "cs_method"));
        assert!(edges.iter().any(|e| e.2 == "AudioManager" && e.3 == "Play"));

        let meta = "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\n";
        let (mm, _, _) = extract_file(Path::new("PlayerController.cs.meta"), "Assets/PlayerController.cs.meta", ".cs.meta", meta, &BTreeMap::new());
        assert_eq!(mm.unity_guid, Some(("0123456789abcdef0123456789abcdef".into(), "Assets/PlayerController.cs".into())));

        let prefab = "  m_Script: {fileID: 11500000, guid: 0123456789abcdef0123456789abcdef, type: 3}\n";
        let (_, _, pe) = extract_file(Path::new("Hero.prefab"), "Assets/Hero.prefab", ".prefab", prefab, &BTreeMap::new());
        assert!(pe.iter().any(|e| e.4 == "unity_script_guid" && e.2 == "0123456789abcdef0123456789abcdef"));
    }

    #[test]
    fn extracts_unreal_uclass_and_ufunction() {
        let h = "#include \"CoreMinimal.h\"\nUCLASS()\nclass MYGAME_API AHeroCharacter : public ACharacter {\nUFUNCTION(BlueprintCallable)\nvoid Dash();\n};\n";
        let (_, syms, edges) = extract_file(Path::new("Hero.h"), "Source/Hero.h", ".h", h, &BTreeMap::new());
        assert!(edges.iter().any(|e| e.4 == "include" && e.2 == "CoreMinimal.h"));
        assert!(syms.iter().any(|s| s.0 == "AHeroCharacter" && s.2 == "uclass"));
    }

    #[test]
    fn extracts_python_go_java_ts_ruby_php_lua() {
        let (_, py, _) = extract_file(Path::new("app.py"), "app.py", ".py", "class Svc:\n    def run(self):\n        return 1\n", &BTreeMap::new());
        assert!(py.iter().any(|s| s.0 == "Svc" && s.2 == "class"));
        assert!(py.iter().any(|s| s.0 == "run" && s.2 == "py_func"));

        let (_, go, _) = extract_file(Path::new("s.go"), "s.go", ".go", "type Server struct{}\nfunc (s *Server) Start() {\n}\n", &BTreeMap::new());
        assert!(go.iter().any(|s| s.0 == "Server"));
        assert!(go.iter().any(|s| s.0 == "Start" && s.1 == "Server.Start"));

        let (_, ts, _) = extract_file(Path::new("api.ts"), "api.ts", ".ts", "import { x } from './x';\nexport async function loadUser() {\n}\n", &BTreeMap::new());
        assert!(ts.iter().any(|s| s.0 == "loadUser"));

        let (_, rb, _) = extract_file(Path::new("a.rb"), "a.rb", ".rb", "class Bot\n  def run\n  end\nend\n", &BTreeMap::new());
        assert!(rb.iter().any(|s| s.0 == "Bot"));
        assert!(rb.iter().any(|s| s.0 == "run"));
    }

    #[test]
    fn extracts_rust_dot_method_calls_and_skips_std_methods() {
        let rs = "fn tick(w: &mut Wagon, items: &[i32]) {\n    w.prune_occupants();\n    let _ = items.iter().count();\n    let _ = Some(1).unwrap();\n}\n";
        let (_, _, edges) = extract_file(Path::new("tick.rs"), "src/tick.rs", ".rs", rs, &BTreeMap::new());
        assert!(edges.iter().any(|e| e.2 == "prune_occupants" && e.3.is_empty() && e.4 == "call"));
        assert!(!edges.iter().any(|e| e.2 == "iter" || e.2 == "unwrap" || e.2 == "count"));
    }

    #[test]
    fn rust_extractor_handles_lifetimes_raw_strings_chars_and_long_functions() {
        let mut rs = String::from(
            "impl<'a> MyBox<'a> {\n    pub fn get_ref(&self, s: &'a str) -> &'a str {\n        let _ = r#\"{\"k\": \"}\"}\"#;\n        let _c = '{';\n        let _q = '\\'';\n        self.helper_one();\n        s\n    }\n}\n\nfn long_runner() {\n",
        );
        for i in 0..320 {
            rs.push_str(&format!("    let _v{i} = {i};\n"));
        }
        rs.push_str("    deep::called_at_end();\n}\n");

        let (_, syms, edges) = extract_file(Path::new("box.rs"), "src/box.rs", ".rs", &rs, &BTreeMap::new());
        let get_ref = syms.iter().find(|s| s.0 == "get_ref").expect("get_ref missing");
        assert_eq!(get_ref.1, "MyBox::get_ref");
        assert_eq!(get_ref.4, 2);
        assert_eq!(get_ref.5, 8);
        assert!(edges.iter().any(|e| e.0 == "MyBox::get_ref" && e.2 == "helper_one"));

        let long_fn = syms.iter().find(|s| s.0 == "long_runner").expect("long_runner missing");
        assert!(long_fn.5 - long_fn.4 > 300, "long_runner span truncated: {}-{}", long_fn.4, long_fn.5);
        assert!(
            edges.iter().any(|e| e.0 == "box::long_runner" && e.2 == "deep" && e.3 == "called_at_end"),
            "missing edge at end of >300L function"
        );
    }

    #[test]
    fn extracts_web_backend_devops_and_additional_languages() {
        let none = BTreeMap::new();

        // Vue SFC with line offset preserved
        let vue = "<template><MyButton /></template>\n<script lang=\"ts\">\nimport { useAuth } from './auth';\nexport function submitForm() {}\n</script>\n";
        let (_, vs, ve) = extract_file(Path::new("Login.vue"), "src/Login.vue", ".vue", vue, &none);
        assert!(vs.iter().any(|s| s.0 == "submitForm" && s.4 == 4), "vue syms: {vs:?}");
        assert!(ve.iter().any(|e| e.2 == "MyButton" && e.4 == "component_ref"));

        // HTML & CSS
        let html = "<html><head><link href=\"app.css\"><script src=\"main.js\"></script></head><body><section id=\"hero\"></section></body></html>\n";
        let (_, hs, he) = extract_file(Path::new("index.html"), "index.html", ".html", html, &none);
        assert!(hs.iter().any(|s| s.0 == "hero"));
        assert!(he.iter().any(|e| e.2 == "main.js"));

        let css = "@import './tokens.css';\n.card { color: red; }\n@mixin flexCenter { display: flex; }\n--accent: #fff;\n";
        let (_, cs, ce) = extract_file(Path::new("app.css"), "app.css", ".css", css, &none);
        assert!(cs.iter().any(|s| s.0 == ".card") && cs.iter().any(|s| s.0 == "flexCenter") && cs.iter().any(|s| s.0 == "--accent"));
        assert!(ce.iter().any(|e| e.2 == "./tokens.css"));

        // SQL
        let sql = "CREATE TABLE IF NOT EXISTS users (id INT);\nSELECT * FROM users JOIN orders ON orders.user_id = users.id;\n";
        let (_, ss, se) = extract_file(Path::new("schema.sql"), "schema.sql", ".sql", sql, &none);
        assert!(ss.iter().any(|s| s.0 == "users" && s.2 == "sql_table"));
        assert!(se.iter().any(|e| e.2 == "orders" && e.4 == "sql_ref"));

        // Protobuf & GraphQL
        let proto = "import \"common.proto\";\nservice Auth {\n  rpc Login(Req) returns (Resp);\n}\nmessage Req {}\n";
        let (_, ps, pe) = extract_file(Path::new("auth.proto"), "auth.proto", ".proto", proto, &none);
        assert!(ps.iter().any(|s| s.0 == "Auth") && ps.iter().any(|s| s.0 == "Login") && ps.iter().any(|s| s.0 == "Req"));
        assert!(pe.iter().any(|e| e.2 == "common.proto"));

        let gql = "type User { id: ID! }\ninput CreateUser { name: String! }\n";
        let (_, gs, _) = extract_file(Path::new("schema.graphql"), "schema.graphql", ".graphql", gql, &none);
        assert!(gs.iter().any(|s| s.0 == "User") && gs.iter().any(|s| s.0 == "CreateUser"));

        // Shell, Terraform, Dockerfile
        let sh = "source ./common.sh\nbuild_all() {\n  echo hi\n}\n";
        let (_, shs, she) = extract_file(Path::new("build.sh"), "build.sh", ".sh", sh, &none);
        assert!(shs.iter().any(|s| s.0 == "build_all"));
        assert!(she.iter().any(|e| e.2 == "./common.sh"));

        let tf = "module \"vpc\" {\n  source = \"./modules/vpc\"\n}\nresource \"aws_s3_bucket\" \"data\" {}\n";
        let (_, tfs, tfe) = extract_file(Path::new("main.tf"), "main.tf", ".tf", tf, &none);
        assert!(tfs.iter().any(|s| s.0 == "vpc") && tfs.iter().any(|s| s.0 == "aws_s3_bucket.data"));
        assert!(tfe.iter().any(|e| e.2 == "./modules/vpc"));

        let df = "FROM rust:1.85 AS builder\nARG PROFILE=release\n";
        let (_, dfs, dfe) = extract_file(Path::new("Dockerfile"), "Dockerfile", ".dockerfile", df, &none);
        assert!(dfs.iter().any(|s| s.0 == "builder") && dfs.iter().any(|s| s.0 == "PROFILE"));
        assert!(dfe.iter().any(|e| e.2 == "rust:1.85"));

        // Dart, Zig, Elixir, Scala
        let dart = "import 'package:flutter/material.dart';\nclass HomePage {\n  Widget build() { return Container(); }\n}\n";
        let (_, ds, de) = extract_file(Path::new("home.dart"), "lib/home.dart", ".dart", dart, &none);
        assert!(ds.iter().any(|s| s.0 == "HomePage") && ds.iter().any(|s| s.0 == "build"));
        assert!(de.iter().any(|e| e.2 == "package:flutter/material.dart"));

        let zig = "const std = @import(\"std\");\npub const Vec2 = struct {};\npub fn add(a: i32, b: i32) i32 { return a + b; }\ntest \"adds\" {}\n";
        let (_, zs, ze) = extract_file(Path::new("math.zig"), "src/math.zig", ".zig", zig, &none);
        assert!(zs.iter().any(|s| s.0 == "Vec2") && zs.iter().any(|s| s.0 == "add") && zs.iter().any(|s| s.0 == "adds"));
        assert!(ze.iter().any(|e| e.2 == "std"));

        let ex = "defmodule MyApp.Worker do\n  alias MyApp.Repo\n  def run(x), do: x\nend\n";
        let (_, exs, exe) = extract_file(Path::new("worker.ex"), "lib/worker.ex", ".ex", ex, &none);
        assert!(exs.iter().any(|s| s.0 == "MyApp.Worker") && exs.iter().any(|s| s.0 == "run"));
        assert!(exe.iter().any(|e| e.2 == "MyApp.Repo"));

        let scala = "import scala.concurrent.Future\ncase class User(id: Long)\nobject Service {\n  def fetch(id: Long): Unit = {}\n}\n";
        let (_, scs, sce) = extract_file(Path::new("Service.scala"), "Service.scala", ".scala", scala, &none);
        assert!(scs.iter().any(|s| s.0 == "User") && scs.iter().any(|s| s.0 == "Service") && scs.iter().any(|s| s.0 == "fetch"));
        assert!(sce.iter().any(|e| e.2 == "scala.concurrent.Future"));
    }
}
