//! Remote file editor API for paired mobile companions (`POST /api/v1/fs/*`).
//!
//! Operates directly on the host filesystem within SUPER DESKTOP's known
//! workspaces (or subdirectories thereof), independent of the GTK overlay
//! (works on headless PCs too). Every relative path is traversed
//! component-by-component with `openat(..., O_NOFOLLOW)` so symlinks and `..`
//! can never escape the selected root.

use crate::bridge::{
    random_hex, reply_error, reply_json, Connection, Envelope, Request,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::ffi::{CStr, CString};
use std::fs::{self, File, Metadata};
use std::io::{BufRead, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Maximum text file size returned by `/api/v1/fs/read` and accepted by `/write`.
pub const MAX_READ_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum HTTP JSON body accepted by `POST /api/v1/fs/write`.
pub const MAX_WRITE_BODY: usize = 3 * 1024 * 1024;
/// Deadline for reading/handling large `/api/v1/fs/write` bodies.
pub const WRITE_DEADLINE: Duration = Duration::from_secs(30);

const MAX_TREE_LIMIT: usize = 1000;
const DEFAULT_TREE_LIMIT: usize = 500;
const MAX_TREE_SCAN: usize = 10_000;
const MAX_TREE_CHILD_PEEKS: usize = 64;
const MAX_SEARCH_LIMIT: usize = 200;
const DEFAULT_SEARCH_LIMIT: usize = 100;
const SEARCH_DEADLINE: Duration = Duration::from_secs(4);
const MAX_SEARCH_DEPTH: usize = 16;
const MAX_SEARCH_VISITED: usize = 25_000;
const MAX_LINE_PREVIEW_CHARS: usize = 240;
const MAX_RG_STDOUT_LINE_BYTES: usize = 64 * 1024;
const MAX_DELETE_DEPTH: usize = 32;
const MAX_DELETE_ENTRIES: usize = 10_000;

const SEARCH_SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".gradle",
    "build",
    "__pycache__",
    ".venv",
    "dist",
    ".next",
];

const SYSTEM_DENY_PREFIXES: &[&str] = &[
    "/etc", "/proc", "/sys", "/dev", "/boot", "/run", "/usr", "/bin", "/sbin", "/lib", "/lib64",
    "/var", "/root",
];

const HOME_DENY_RELATIVES: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".pki",
    ".password-store",
    ".config/super-desktop",
    ".config/android-signing",
    ".config/gcloud",
    ".config/gh",
    ".local/share/Trash",
    ".local/share/keyrings",
    ".local/state/super-desktop",
];

pub fn is_write_route(path: &str) -> bool {
    path == "/api/v1/fs/write"
}

#[derive(Debug)]
struct FsError {
    status: u16,
    code: &'static str,
    extra: Option<Value>,
}

impl FsError {
    fn new(status: u16, code: &'static str) -> Self {
        Self {
            status,
            code,
            extra: None,
        }
    }

    fn with_extra(status: u16, code: &'static str, extra: Value) -> Self {
        Self {
            status,
            code,
            extra: Some(extra),
        }
    }

    fn send(self, stream: &mut Connection) {
        if let Some(mut extra) = self.extra {
            if let Some(obj) = extra.as_object_mut() {
                obj.insert("error".into(), Value::String(self.code.into()));
                return reply_json(stream, self.status, &extra);
            }
        }
        reply_error(stream, self.status, Envelope::Plain, self.code);
    }
}

fn last_errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn map_open_errno(errno: i32, dir_expected: bool) -> FsError {
    match errno {
        libc::ENOENT => FsError::new(404, "not_found"),
        libc::ELOOP => FsError::new(400, "symlink_not_allowed"),
        libc::ENOTDIR => FsError::new(400, "not_a_directory"),
        libc::EISDIR => FsError::new(409, "is_a_directory"),
        libc::EEXIST => FsError::new(409, "already_exists"),
        libc::EACCES | libc::EPERM | libc::EROFS => FsError::new(403, "permission_denied"),
        libc::ENAMETOOLONG => FsError::new(400, "invalid_path"),
        _ if dir_expected => FsError::new(500, "io_error"),
        _ => FsError::new(500, "io_error"),
    }
}

fn to_cstring(s: &str) -> Result<CString, FsError> {
    CString::new(s.as_bytes()).map_err(|_| FsError::new(400, "invalid_path"))
}

fn home_dir_string() -> String {
    std::env::var("HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/".to_string())
}

fn canonical_home() -> Option<PathBuf> {
    let raw = std::env::var("HOME").ok().filter(|v| !v.is_empty())?;
    fs::canonicalize(raw).ok()
}

#[cfg(test)]
static TEST_ALLOWED_ROOTS: std::sync::OnceLock<std::sync::Mutex<Vec<PathBuf>>> =
    std::sync::OnceLock::new();

#[cfg(test)]
pub(in crate::bridge) struct TestRootAllowGuard(PathBuf);

#[cfg(test)]
impl Drop for TestRootAllowGuard {
    fn drop(&mut self) {
        let mut guard = TEST_ALLOWED_ROOTS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = guard.iter().position(|p| p == &self.0) {
            guard.swap_remove(pos);
        }
    }
}

#[cfg(test)]
pub(in crate::bridge) fn allow_test_root(path: PathBuf) -> TestRootAllowGuard {
    let canonical = fs::canonicalize(&path).unwrap_or(path);
    let mut guard = TEST_ALLOWED_ROOTS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.push(canonical.clone());
    TestRootAllowGuard(canonical)
}

fn known_workspace_roots() -> Vec<PathBuf> {
    let state = crate::state::load_state();
    let home = canonical_home();
    let mut out = Vec::new();
    let mut push_clean = |raw: &str| {
        let Some(clean) = crate::state::clean_dir(raw) else {
            return;
        };
        let path = PathBuf::from(clean);
        if path == Path::new("/") {
            return;
        }
        if home.as_ref().is_some_and(|h| *h == path) {
            return;
        }
        if !out.contains(&path) {
            out.push(path);
        }
    };

    if let Some(dir) = state.workspace_dir.as_deref() {
        push_clean(dir);
    }
    for dir in &state.recent_dirs {
        push_clean(dir);
    }
    for dir in &state.used_dirs {
        push_clean(dir);
    }
    for term in &state.terminals {
        if let Some(dir) = term.workspace_dir.as_deref() {
            push_clean(dir);
        }
    }
    #[cfg(test)]
    {
        let extra = TEST_ALLOWED_ROOTS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for p in extra.iter() {
            if !out.contains(p) {
                out.push(p.clone());
            }
        }
    }
    out
}

fn is_denied_root(canonical: &Path, home: Option<&Path>) -> bool {
    if canonical == Path::new("/") {
        return true;
    }
    for prefix in SYSTEM_DENY_PREFIXES {
        if canonical.starts_with(prefix) {
            return true;
        }
    }
    if let Some(h) = home {
        if canonical == h {
            return true;
        }
        for rel in HOME_DENY_RELATIVES {
            if canonical.starts_with(h.join(rel)) {
                return true;
            }
        }
    }
    false
}

fn validate_root(raw: &str) -> Result<PathBuf, FsError> {
    let allowed = known_workspace_roots();
    validate_root_with_allowed(raw, &allowed)
}

fn validate_root_with_allowed(raw: &str, allowed_roots: &[PathBuf]) -> Result<PathBuf, FsError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 4096
        || trimmed.chars().any(char::is_control)
        || trimmed.contains('\0')
    {
        return Err(FsError::new(400, "invalid_root"));
    }
    let expanded = match trimmed {
        "~" => home_dir_string(),
        _ => match trimmed.strip_prefix("~/") {
            Some(rest) => format!("{}/{}", home_dir_string(), rest),
            None => trimmed.to_string(),
        },
    };
    let path = PathBuf::from(&expanded);
    if !path.is_absolute() {
        return Err(FsError::new(400, "invalid_root"));
    }
    let canonical = fs::canonicalize(&path).map_err(|e| match e.raw_os_error() {
        Some(libc::ENOENT) => FsError::new(404, "not_found"),
        Some(libc::EACCES | libc::EPERM) => FsError::new(403, "permission_denied"),
        _ => FsError::new(400, "invalid_root"),
    })?;
    if !canonical.is_dir() {
        return Err(FsError::new(400, "not_a_directory"));
    }
    let home = canonical_home();
    if is_denied_root(&canonical, home.as_deref()) {
        return Err(FsError::new(403, "root_not_allowed"));
    }
    if !allowed_roots
        .iter()
        .any(|allowed| canonical == *allowed || canonical.starts_with(allowed))
    {
        return Err(FsError::new(403, "root_not_allowed"));
    }
    Ok(canonical)
}

fn parse_relative(raw: &str, allow_empty: bool) -> Result<Vec<String>, FsError> {
    let trimmed = raw.trim();
    if trimmed.len() > 4096
        || trimmed.chars().any(char::is_control)
        || trimmed.contains('\0')
        || trimmed.contains("://")
    {
        return Err(FsError::new(400, "invalid_path"));
    }
    let stripped = trimmed.trim_start_matches("./").trim_end_matches('/');
    if stripped.is_empty() || stripped == "." {
        return if allow_empty {
            Ok(Vec::new())
        } else {
            Err(FsError::new(400, "invalid_path"))
        };
    }
    if stripped.starts_with('/') {
        return Err(FsError::new(400, "invalid_path"));
    }
    let mut parts = Vec::new();
    for comp in Path::new(stripped).components() {
        match comp {
            Component::Normal(os) => {
                let s = os.to_str().ok_or_else(|| FsError::new(400, "invalid_path"))?;
                if s.is_empty() {
                    return Err(FsError::new(400, "invalid_path"));
                }
                parts.push(s.to_string());
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(FsError::new(400, "invalid_path"));
            }
        }
    }
    if parts.is_empty() && !allow_empty {
        return Err(FsError::new(400, "invalid_path"));
    }
    Ok(parts)
}

fn open_root_dir(root: &Path) -> Result<File, FsError> {
    let c_root = CString::new(root.as_os_str().as_bytes())
        .map_err(|_| FsError::new(400, "invalid_root"))?;
    let fd = unsafe {
        libc::open(
            c_root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(map_open_errno(last_errno(), true));
    }
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn open_dir_in_root(root: &Path, components: &[String]) -> Result<File, FsError> {
    let mut dir = open_root_dir(root)?;
    for name in components {
        let c_name = to_cstring(name)?;
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                c_name.as_ptr(),
                libc::O_RDONLY
                    | libc::O_DIRECTORY
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(map_open_errno(last_errno(), true));
        }
        dir = unsafe { File::from_raw_fd(fd) };
    }
    Ok(dir)
}

fn open_parent_and_leaf(root: &Path, components: &[String]) -> Result<(File, String), FsError> {
    let Some((leaf, parents)) = components.split_last() else {
        return Err(FsError::new(400, "invalid_path"));
    };
    let parent = open_dir_in_root(root, parents)?;
    Ok((parent, leaf.clone()))
}

fn stat_at(parent: &File, leaf: &str) -> Result<Option<libc::stat>, FsError> {
    let c_leaf = to_cstring(leaf)?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            c_leaf.as_ptr(),
            &mut st,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if rc == 0 {
        return Ok(Some(st));
    }
    let errno = last_errno();
    if errno == libc::ENOENT {
        Ok(None)
    } else {
        Err(map_open_errno(errno, false))
    }
}

fn open_regular_file(parent: &File, leaf: &str) -> Result<(File, Metadata), FsError> {
    let c_leaf = to_cstring(leaf)?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            c_leaf.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return Err(map_open_errno(last_errno(), false));
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let meta = file
        .metadata()
        .map_err(|_| FsError::new(500, "io_error"))?;
    if meta.is_dir() {
        return Err(FsError::new(409, "is_a_directory"));
    }
    if !meta.is_file() {
        return Err(FsError::new(400, "not_a_regular_file"));
    }
    if meta.nlink() != 1 {
        return Err(FsError::new(400, "hard_link_not_allowed"));
    }
    Ok((file, meta))
}

fn is_readonly(parent: &File, leaf: &str) -> bool {
    let Ok(c_leaf) = to_cstring(leaf) else {
        return true;
    };
    unsafe {
        libc::faccessat(
            parent.as_raw_fd(),
            c_leaf.as_ptr(),
            libc::W_OK,
            libc::AT_SYMLINK_NOFOLLOW,
        ) != 0
    }
}

fn stat_revision(st: &libc::stat) -> String {
    let mut h = Sha256::new();
    h.update(
        format!(
            "{}:{}:{}:{}:{}",
            st.st_dev, st.st_ino, st.st_size, st.st_mtime, st.st_mtime_nsec
        )
        .as_bytes(),
    );
    format!("{:x}", h.finalize())
}

fn meta_revision(meta: &Metadata) -> String {
    let mut h = Sha256::new();
    h.update(
        format!(
            "{}:{}:{}:{}:{}",
            meta.dev(),
            meta.ino(),
            meta.len(),
            meta.mtime(),
            meta.mtime_nsec()
        )
        .as_bytes(),
    );
    format!("{:x}", h.finalize())
}

struct DirStream(*mut libc::DIR);

impl DirStream {
    fn open(dir: &File) -> Result<Self, FsError> {
        let dup_fd = unsafe { libc::dup(dir.as_raw_fd()) };
        if dup_fd < 0 {
            return Err(map_open_errno(last_errno(), true));
        }
        unsafe { libc::fcntl(dup_fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        let ptr = unsafe { libc::fdopendir(dup_fd) };
        if ptr.is_null() {
            let err = map_open_errno(last_errno(), true);
            unsafe { libc::close(dup_fd) };
            return Err(err);
        }
        Ok(Self(ptr))
    }

    fn next_name(&mut self) -> Option<String> {
        loop {
            let ent = unsafe { libc::readdir(self.0) };
            if ent.is_null() {
                return None;
            }
            let c_name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
            let Ok(name) = c_name.to_str() else {
                continue;
            };
            if name == "." || name == ".." {
                continue;
            }
            return Some(name.to_string());
        }
    }
}

impl Drop for DirStream {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { libc::closedir(self.0) };
        }
    }
}

fn dir_has_children(parent: &File, name: &str) -> bool {
    let Ok(c_name) = to_cstring(name) else {
        return false;
    };
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            c_name.as_ptr(),
            libc::O_RDONLY
                | libc::O_DIRECTORY
                | libc::O_NOFOLLOW
                | libc::O_CLOEXEC
                | libc::O_NONBLOCK,
        )
    };
    if fd < 0 {
        return false;
    }
    let dir = unsafe { File::from_raw_fd(fd) };
    let Ok(mut stream) = DirStream::open(&dir) else {
        return false;
    };
    stream.next_name().is_some()
}

fn is_binary(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(8192)];
    sample.contains(&0) || std::str::from_utf8(bytes).is_err()
}

pub(crate) fn detect_language(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "cargo.toml" | "pyproject.toml" => return "toml",
        "dockerfile" => return "bash",
        "makefile" => return "bash",
        "cmakelists.txt" => return "plaintext",
        _ => {}
    }
    match Path::new(&lower)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
    {
        "rs" => "rust",
        "kt" | "kts" => "kotlin",
        "java" => "java",
        "py" => "python",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "tsx" => "typescript",
        "json" | "jsonc" | "jsonl" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "md" | "markdown" => "markdown",
        "sh" | "bash" | "zsh" | "fish" => "bash",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" => "cpp",
        "go" => "go",
        "html" | "htm" => "html",
        "xml" | "svg" | "gradle" => "xml",
        "css" | "scss" | "sass" => "css",
        "sql" => "sql",
        "lua" => "lua",
        "rb" => "ruby",
        "swift" => "swift",
        "gd" => "gdscript",
        "ini" | "cfg" | "conf" | "properties" => "ini",
        _ => "plaintext",
    }
}

fn join_rel(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    }
}

fn parse_body(req: &Request) -> Result<Value, FsError> {
    serde_json::from_str::<Value>(&req.body).map_err(|_| FsError::new(400, "bad_json"))
}

fn required_str<'a>(body: &'a Value, key: &str, err: &'static str) -> Result<&'a str, FsError> {
    body.get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| FsError::new(400, err))
}

pub(in crate::bridge) fn handle(stream: &mut Connection, req: &Request) {
    if req.method != "POST" {
        return reply_error(stream, 405, Envelope::Plain, "method_not_allowed");
    }
    let body = match parse_body(req) {
        Ok(v) => v,
        Err(e) => return e.send(stream),
    };
    let result = match req.path.as_str() {
        "/api/v1/fs/tree" => handle_tree(stream, &body),
        "/api/v1/fs/read" => handle_read(stream, &body),
        "/api/v1/fs/write" => handle_write(stream, &body),
        "/api/v1/fs/mkdir" => handle_mkdir(stream, &body),
        "/api/v1/fs/rename" => handle_rename(stream, &body),
        "/api/v1/fs/delete" => handle_delete(stream, &body),
        "/api/v1/fs/stat" => handle_stat(stream, &body),
        "/api/v1/fs/search" => handle_search(stream, &body),
        _ => return reply_error(stream, 404, Envelope::Plain, "not_found"),
    };
    match result {
        Ok((status, payload)) => reply_json(stream, status, &payload),
        Err(err) => err.send(stream),
    }
}

struct TreeItem {
    is_not_dir: bool,
    lower_name: String,
    name: String,
    kind: &'static str,
    size: u64,
    modified: i64,
    nlink: libc::nlink_t,
}

fn handle_tree(stream: &Connection, body: &Value) -> Result<(u16, Value), FsError> {
    let root = validate_root(required_str(body, "root", "invalid_root")?)?;
    let rel_raw = body.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let components = parse_relative(rel_raw, true)?;
    let show_hidden = body
        .get("showHidden")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let limit = body
        .get("limit")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1, MAX_TREE_LIMIT))
        .unwrap_or(DEFAULT_TREE_LIMIT);

    let dir = open_dir_in_root(&root, &components)?;
    let rel_prefix = components.join("/");
    let mut items = Vec::new();
    let mut dir_stream = DirStream::open(&dir)?;
    let mut scanned = 0usize;
    let mut scan_truncated = false;

    while let Some(name) = dir_stream.next_name() {
        if scanned & 63 == 0 && !stream.still_authorized() {
            return Err(FsError::new(403, "device_revoked"));
        }
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        scanned += 1;
        if scanned > MAX_TREE_SCAN {
            scan_truncated = true;
            break;
        }
        let Ok(Some(st)) = stat_at(&dir, &name) else {
            continue;
        };
        let file_type = st.st_mode & libc::S_IFMT;
        let kind = match file_type {
            libc::S_IFDIR => "dir",
            libc::S_IFREG => "file",
            libc::S_IFLNK => "symlink",
            _ => "other",
        };
        let size = if kind == "file" {
            st.st_size.max(0) as u64
        } else {
            0
        };
        items.push(TreeItem {
            is_not_dir: kind != "dir",
            lower_name: name.to_lowercase(),
            name,
            kind,
            size,
            modified: st.st_mtime,
            nlink: st.st_nlink,
        });
    }

    items.sort_by(|a, b| {
        a.is_not_dir
            .cmp(&b.is_not_dir)
            .then_with(|| a.lower_name.cmp(&b.lower_name))
            .then_with(|| a.name.cmp(&b.name))
    });
    let truncated = scan_truncated || items.len() > limit;
    items.truncate(limit);

    let mut child_peeks = 0usize;
    let entries: Vec<Value> = items
        .into_iter()
        .map(|item| {
            let has_children = if item.kind == "dir" {
                if item.nlink > 2 {
                    true
                } else if child_peeks < MAX_TREE_CHILD_PEEKS {
                    child_peeks += 1;
                    dir_has_children(&dir, &item.name)
                } else {
                    true
                }
            } else {
                false
            };
            let readonly = if item.kind == "file" {
                is_readonly(&dir, &item.name)
            } else {
                false
            };
            json!({
                "name": item.name,
                "path": join_rel(&rel_prefix, &item.name),
                "kind": item.kind,
                "size": item.size,
                "modified": item.modified,
                "readonly": readonly,
                "hasChildren": has_children,
            })
        })
        .collect();

    Ok((
        200,
        json!({
            "root": root.to_string_lossy(),
            "path": rel_prefix,
            "entries": entries,
            "truncated": truncated,
        }),
    ))
}

fn handle_read(stream: &Connection, body: &Value) -> Result<(u16, Value), FsError> {
    let root = validate_root(required_str(body, "root", "invalid_root")?)?;
    let components = parse_relative(required_str(body, "path", "invalid_path")?, false)?;
    let (parent, leaf) = open_parent_and_leaf(&root, &components)?;
    let (file, meta) = open_regular_file(&parent, &leaf)?;
    if meta.len() > MAX_READ_BYTES {
        return Err(FsError::new(413, "file_too_large"));
    }
    let mut bytes = Vec::with_capacity(meta.len().min(64 * 1024) as usize);
    file.take(MAX_READ_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| FsError::new(500, "io_error"))?;
    if bytes.len() as u64 > MAX_READ_BYTES {
        return Err(FsError::new(413, "file_too_large"));
    }
    if !stream.still_authorized() {
        return Err(FsError::new(403, "device_revoked"));
    }
    if is_binary(&bytes) {
        return Err(FsError::new(415, "binary_file"));
    }
    let content = String::from_utf8(bytes).map_err(|_| FsError::new(415, "binary_file"))?;
    let line_ending = if content.contains("\r\n") { "crlf" } else { "lf" };
    let readonly = is_readonly(&parent, &leaf);
    let revision = meta_revision(&meta);

    Ok((
        200,
        json!({
            "path": components.join("/"),
            "content": content,
            "size": meta.len(),
            "modified": meta.mtime(),
            "revision": revision,
            "lineEnding": line_ending,
            "readonly": readonly,
            "language": detect_language(&leaf),
        }),
    ))
}

fn handle_write(stream: &Connection, body: &Value) -> Result<(u16, Value), FsError> {
    let root = validate_root(required_str(body, "root", "invalid_root")?)?;
    let components = parse_relative(required_str(body, "path", "invalid_path")?, false)?;
    let content = required_str(body, "content", "invalid_content")?;
    if content.len() as u64 > MAX_READ_BYTES {
        return Err(FsError::new(413, "file_too_large"));
    }
    if content.contains('\0') {
        return Err(FsError::new(400, "invalid_content"));
    }
    let expected_revision = body.get("expectedRevision").and_then(|v| v.as_str());
    let create_only = body
        .get("createOnly")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let force = body.get("force").and_then(|v| v.as_bool()).unwrap_or(false);

    let (parent, leaf) = open_parent_and_leaf(&root, &components)?;
    let existing = stat_at(&parent, &leaf)?;
    let (created, mode) = match existing {
        Some(st) => {
            let file_type = st.st_mode & libc::S_IFMT;
            if file_type == libc::S_IFLNK {
                return Err(FsError::new(400, "symlink_not_allowed"));
            }
            if file_type == libc::S_IFDIR {
                return Err(FsError::new(409, "is_a_directory"));
            }
            if file_type != libc::S_IFREG {
                return Err(FsError::new(400, "not_a_regular_file"));
            }
            if st.st_nlink != 1 {
                return Err(FsError::new(400, "hard_link_not_allowed"));
            }
            if create_only {
                return Err(FsError::new(409, "already_exists"));
            }
            let current_rev = stat_revision(&st);
            if !force {
                if let Some(expected) = expected_revision {
                    if expected != current_rev {
                        return Err(FsError::with_extra(
                            409,
                            "file_changed_on_disk",
                            json!({
                                "revision": current_rev,
                                "modified": st.st_mtime,
                                "size": st.st_size.max(0) as u64,
                            }),
                        ));
                    }
                }
            }
            // Strip SUID/SGID/sticky bits (0o7000) so mobile saves never preserve elevated bits.
            (false, (st.st_mode & 0o0777) as libc::mode_t)
        }
        None => {
            if !force && expected_revision.is_some() {
                return Err(FsError::new(409, "file_deleted_on_disk"));
            }
            (true, 0o644)
        }
    };

    if !stream.still_authorized() {
        return Err(FsError::new(403, "device_revoked"));
    }

    let tmp_name = format!(".sd-edit-{}-{}.tmp", std::process::id(), random_hex(6));
    let c_tmp = to_cstring(&tmp_name)?;
    let c_leaf = to_cstring(&leaf)?;

    let tmp_fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            c_tmp.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            mode,
        )
    };
    if tmp_fd < 0 {
        return Err(map_open_errno(last_errno(), false));
    }
    let mut tmp_file = unsafe { File::from_raw_fd(tmp_fd) };
    let write_res = (|| -> Result<(), FsError> {
        tmp_file
            .write_all(content.as_bytes())
            .map_err(|e| map_open_errno(e.raw_os_error().unwrap_or(0), false))?;
        unsafe {
            libc::fchmod(tmp_file.as_raw_fd(), mode);
        }
        tmp_file
            .sync_data()
            .map_err(|_| FsError::new(500, "io_error"))?;
        Ok(())
    })();
    if let Err(err) = write_res {
        drop(tmp_file);
        unsafe { libc::unlinkat(parent.as_raw_fd(), c_tmp.as_ptr(), 0) };
        return Err(err);
    }
    drop(tmp_file);

    let rc = unsafe {
        libc::renameat(
            parent.as_raw_fd(),
            c_tmp.as_ptr(),
            parent.as_raw_fd(),
            c_leaf.as_ptr(),
        )
    };
    if rc != 0 {
        let errno = last_errno();
        unsafe { libc::unlinkat(parent.as_raw_fd(), c_tmp.as_ptr(), 0) };
        return Err(map_open_errno(errno, false));
    }

    let st = stat_at(&parent, &leaf)?.ok_or_else(|| FsError::new(500, "io_error"))?;
    Ok((
        200,
        json!({
            "path": components.join("/"),
            "size": st.st_size.max(0) as u64,
            "modified": st.st_mtime,
            "revision": stat_revision(&st),
            "created": created,
        }),
    ))
}

fn handle_mkdir(stream: &Connection, body: &Value) -> Result<(u16, Value), FsError> {
    let root = validate_root(required_str(body, "root", "invalid_root")?)?;
    let components = parse_relative(required_str(body, "path", "invalid_path")?, false)?;
    let parents = body
        .get("parents")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !stream.still_authorized() {
        return Err(FsError::new(403, "device_revoked"));
    }

    let mut dir = open_root_dir(&root)?;
    let last_idx = components.len() - 1;
    for (idx, comp) in components.iter().enumerate() {
        let c_comp = to_cstring(comp)?;
        let is_last = idx == last_idx;
        if is_last || parents {
            let rc = unsafe { libc::mkdirat(dir.as_raw_fd(), c_comp.as_ptr(), 0o755) };
            if rc != 0 {
                let errno = last_errno();
                if is_last || errno != libc::EEXIST {
                    return Err(map_open_errno(errno, true));
                }
            }
        }
        if !is_last {
            let next_fd = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    c_comp.as_ptr(),
                    libc::O_RDONLY
                        | libc::O_DIRECTORY
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC
                        | libc::O_NONBLOCK,
                )
            };
            if next_fd < 0 {
                return Err(map_open_errno(last_errno(), true));
            }
            dir = unsafe { File::from_raw_fd(next_fd) };
        }
    }

    Ok((201, json!({"path": components.join("/")})))
}

fn handle_rename(stream: &Connection, body: &Value) -> Result<(u16, Value), FsError> {
    let root = validate_root(required_str(body, "root", "invalid_root")?)?;
    let from_comps = parse_relative(required_str(body, "from", "invalid_path")?, false)?;
    let to_comps = parse_relative(required_str(body, "to", "invalid_path")?, false)?;
    if from_comps == to_comps || to_comps.starts_with(&from_comps) {
        return Err(FsError::new(400, "invalid_path"));
    }
    if !stream.still_authorized() {
        return Err(FsError::new(403, "device_revoked"));
    }

    let (from_parent, from_leaf) = open_parent_and_leaf(&root, &from_comps)?;
    let (to_parent, to_leaf) = open_parent_and_leaf(&root, &to_comps)?;

    if stat_at(&from_parent, &from_leaf)?.is_none() {
        return Err(FsError::new(404, "not_found"));
    }

    let c_from = to_cstring(&from_leaf)?;
    let c_to = to_cstring(&to_leaf)?;
    // Use atomic RENAME_NOREPLACE when the filesystem/kernel supports it.
    let rc2 = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            from_parent.as_raw_fd(),
            c_from.as_ptr(),
            to_parent.as_raw_fd(),
            c_to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc2 != 0 {
        let errno = last_errno();
        if errno == libc::ENOSYS || errno == libc::EINVAL {
            if stat_at(&to_parent, &to_leaf)?.is_some() {
                return Err(FsError::new(409, "already_exists"));
            }
            let rc = unsafe {
                libc::renameat(
                    from_parent.as_raw_fd(),
                    c_from.as_ptr(),
                    to_parent.as_raw_fd(),
                    c_to.as_ptr(),
                )
            };
            if rc != 0 {
                return Err(map_open_errno(last_errno(), false));
            }
        } else {
            return Err(map_open_errno(errno, false));
        }
    }

    Ok((
        200,
        json!({
            "from": from_comps.join("/"),
            "to": to_comps.join("/"),
        }),
    ))
}

fn remove_dir_no_follow(stream: &Connection, root_parent: &File, root_leaf: &str) -> Result<(), FsError> {
    struct Frame {
        dir: File,
        depth: usize,
        children: Vec<String>,
        unlink_from: Option<(File, String)>,
    }

    fn open_subdir(parent: &File, name: &str) -> Result<File, FsError> {
        let c_name = to_cstring(name)?;
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                c_name.as_ptr(),
                libc::O_RDONLY
                    | libc::O_DIRECTORY
                    | libc::O_NOFOLLOW
                    | libc::O_CLOEXEC
                    | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(map_open_errno(last_errno(), true));
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    fn collect_names(dir: &File) -> Result<Vec<String>, FsError> {
        let mut names = Vec::new();
        let mut s = DirStream::open(dir)?;
        while let Some(name) = s.next_name() {
            names.push(name);
        }
        Ok(names)
    }

    let first_dir = open_subdir(root_parent, root_leaf)?;
    let first_children = collect_names(&first_dir)?;
    let mut stack = vec![Frame {
        dir: first_dir,
        depth: 1,
        children: first_children,
        unlink_from: None,
    }];
    let mut processed = 0usize;

    while let Some(mut frame) = stack.pop() {
        if !stream.still_authorized() {
            return Err(FsError::new(403, "device_revoked"));
        }
        if let Some(child) = frame.children.pop() {
            processed += 1;
            if processed > MAX_DELETE_ENTRIES {
                return Err(FsError::new(400, "too_many_entries"));
            }
            let Some(st) = stat_at(&frame.dir, &child)? else {
                stack.push(frame);
                continue;
            };
            if (st.st_mode & libc::S_IFMT) == libc::S_IFDIR {
                if frame.depth >= MAX_DELETE_DEPTH {
                    return Err(FsError::new(400, "path_too_deep"));
                }
                let sub_dir = open_subdir(&frame.dir, &child)?;
                let sub_children = collect_names(&sub_dir)?;
                let parent_dup = frame
                    .dir
                    .try_clone()
                    .map_err(|_| FsError::new(500, "io_error"))?;
                let next_depth = frame.depth + 1;
                stack.push(frame);
                stack.push(Frame {
                    dir: sub_dir,
                    depth: next_depth,
                    children: sub_children,
                    unlink_from: Some((parent_dup, child)),
                });
            } else {
                let c_child = to_cstring(&child)?;
                let rc = unsafe { libc::unlinkat(frame.dir.as_raw_fd(), c_child.as_ptr(), 0) };
                if rc != 0 {
                    return Err(map_open_errno(last_errno(), false));
                }
                stack.push(frame);
            }
        } else if let Some((parent, name)) = frame.unlink_from {
            drop(frame.dir);
            let c_name = to_cstring(&name)?;
            let rc = unsafe { libc::unlinkat(parent.as_raw_fd(), c_name.as_ptr(), libc::AT_REMOVEDIR) };
            if rc != 0 {
                return Err(map_open_errno(last_errno(), true));
            }
        }
    }

    let c_root_leaf = to_cstring(root_leaf)?;
    let rc = unsafe { libc::unlinkat(root_parent.as_raw_fd(), c_root_leaf.as_ptr(), libc::AT_REMOVEDIR) };
    if rc != 0 {
        return Err(map_open_errno(last_errno(), true));
    }
    Ok(())
}

fn trash_root_dir() -> PathBuf {
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(home_dir_string()).join(".local/share"));
    data_home.join("Trash")
}

fn percent_encode_trash_path(path: &Path) -> String {
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if safe {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn move_to_trash(
    root: &Path,
    components: &[String],
    parent: &File,
    leaf: &str,
) -> Result<(), FsError> {
    let trash = trash_root_dir();
    let files_dir = trash.join("files");
    let info_dir = trash.join("info");
    crate::platform::fs::ensure_private_dir(&trash).map_err(|_| FsError::new(500, "io_error"))?;
    crate::platform::fs::ensure_private_dir(&files_dir)
        .map_err(|_| FsError::new(500, "io_error"))?;
    crate::platform::fs::ensure_private_dir(&info_dir).map_err(|_| FsError::new(500, "io_error"))?;

    let mut target_abs = root.to_path_buf();
    for comp in components {
        target_abs.push(comp);
    }
    let deleted_at = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    let info_body = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        percent_encode_trash_path(&target_abs),
        deleted_at
    );

    let files_fd = open_root_dir(&files_dir)?;
    let info_fd = open_root_dir(&info_dir)?;
    let c_leaf = to_cstring(leaf)?;

    let mut chosen_name = None;
    for attempt in 0..1000usize {
        let candidate = if attempt == 0 {
            leaf.to_string()
        } else {
            format!("{leaf}.{attempt}")
        };
        let info_name = format!("{candidate}.trashinfo");
        let c_info = to_cstring(&info_name)?;
        let c_dest = to_cstring(&candidate)?;
        // Reserve .trashinfo atomically first, ensuring files/<candidate> does not exist.
        if stat_at(&files_fd, &candidate)?.is_some() {
            continue;
        }
        let fd = unsafe {
            libc::openat(
                info_fd.as_raw_fd(),
                c_info.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            if last_errno() == libc::EEXIST {
                continue;
            }
            return Err(map_open_errno(last_errno(), false));
        }
        let mut f = unsafe { File::from_raw_fd(fd) };
        if f.write_all(info_body.as_bytes()).is_err() {
            drop(f);
            unsafe { libc::unlinkat(info_fd.as_raw_fd(), c_info.as_ptr(), 0) };
            return Err(FsError::new(500, "io_error"));
        }
        drop(f);

        let rc = unsafe {
            libc::renameat(
                parent.as_raw_fd(),
                c_leaf.as_ptr(),
                files_fd.as_raw_fd(),
                c_dest.as_ptr(),
            )
        };
        if rc != 0 {
            let errno = last_errno();
            unsafe { libc::unlinkat(info_fd.as_raw_fd(), c_info.as_ptr(), 0) };
            if errno == libc::EXDEV {
                return Err(FsError::new(409, "trash_cross_device"));
            }
            return Err(map_open_errno(errno, false));
        }
        chosen_name = Some(candidate);
        break;
    }

    if chosen_name.is_none() {
        return Err(FsError::new(500, "io_error"));
    }
    Ok(())
}

fn handle_delete(stream: &Connection, body: &Value) -> Result<(u16, Value), FsError> {
    let root = validate_root(required_str(body, "root", "invalid_root")?)?;
    let components = parse_relative(required_str(body, "path", "invalid_path")?, false)?;
    let permanent = body
        .get("permanent")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !stream.still_authorized() {
        return Err(FsError::new(403, "device_revoked"));
    }

    let (parent, leaf) = open_parent_and_leaf(&root, &components)?;
    let Some(st) = stat_at(&parent, &leaf)? else {
        return Err(FsError::new(404, "not_found"));
    };

    if !permanent {
        move_to_trash(&root, &components, &parent, &leaf)?;
        return Ok((
            200,
            json!({
                "deleted": true,
                "trashed": true,
                "path": components.join("/"),
            }),
        ));
    }

    if (st.st_mode & libc::S_IFMT) == libc::S_IFDIR {
        remove_dir_no_follow(stream, &parent, &leaf)?;
    } else {
        let c_leaf = to_cstring(&leaf)?;
        let rc = unsafe { libc::unlinkat(parent.as_raw_fd(), c_leaf.as_ptr(), 0) };
        if rc != 0 {
            return Err(map_open_errno(last_errno(), false));
        }
    }

    Ok((
        200,
        json!({
            "deleted": true,
            "trashed": false,
            "path": components.join("/"),
        }),
    ))
}

fn handle_stat(stream: &Connection, body: &Value) -> Result<(u16, Value), FsError> {
    let root = validate_root(required_str(body, "root", "invalid_root")?)?;
    let components = parse_relative(required_str(body, "path", "invalid_path")?, false)?;
    if !stream.still_authorized() {
        return Err(FsError::new(403, "device_revoked"));
    }
    let (parent, leaf) = open_parent_and_leaf(&root, &components)?;
    let Some(st) = stat_at(&parent, &leaf)? else {
        return Ok((200, json!({"exists": false})));
    };
    let kind = match st.st_mode & libc::S_IFMT {
        libc::S_IFDIR => "dir",
        libc::S_IFREG => "file",
        libc::S_IFLNK => "symlink",
        _ => "other",
    };
    Ok((
        200,
        json!({
            "exists": true,
            "kind": kind,
            "size": if kind == "file" { st.st_size.max(0) as u64 } else { 0 },
            "modified": st.st_mtime,
            "revision": stat_revision(&st),
        }),
    ))
}

fn should_skip_search_dir(name: &str, show_hidden: bool) -> bool {
    if SEARCH_SKIP_DIRS.contains(&name) {
        return true;
    }
    !show_hidden && name.starts_with('.')
}

fn trim_preview(line: &str) -> (String, usize) {
    let total_chars = line.chars().count();
    if total_chars <= MAX_LINE_PREVIEW_CHARS {
        return (line.to_string(), 0);
    }
    let out: String = line.chars().take(MAX_LINE_PREVIEW_CHARS).collect();
    (out, 0)
}

fn char_len_of_prefix(s: &str, byte_idx: usize) -> usize {
    s.get(..byte_idx).map(|p| p.chars().count()).unwrap_or(0)
}

fn handle_search(stream: &Connection, body: &Value) -> Result<(u16, Value), FsError> {
    let root = validate_root(required_str(body, "root", "invalid_root")?)?;
    let query = required_str(body, "query", "invalid_query")?.trim();
    if query.is_empty() || query.len() > 256 || query.contains('\0') {
        return Err(FsError::new(400, "invalid_query"));
    }
    let mode = body
        .get("mode")
        .and_then(|v| v.as_str())
        .unwrap_or("files");
    if mode != "files" && mode != "content" {
        return Err(FsError::new(400, "invalid_mode"));
    }
    let case_sensitive = body
        .get("caseSensitive")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let show_hidden = body
        .get("showHidden")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let limit = body
        .get("limit")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).clamp(1, MAX_SEARCH_LIMIT))
        .unwrap_or(DEFAULT_SEARCH_LIMIT);

    let Some(_permit) = crate::assets::Transfer::acquire() else {
        return Err(FsError::new(429, "busy"));
    };
    let deadline = Instant::now() + SEARCH_DEADLINE;

    if mode == "files" {
        return search_files(stream, &root, query, case_sensitive, show_hidden, limit, deadline);
    }
    if let Some(res) = try_ripgrep_search(stream, &root, query, case_sensitive, show_hidden, limit, deadline)? {
        return Ok((200, res));
    }
    search_content_walk(stream, &root, query, case_sensitive, show_hidden, limit, deadline)
}

fn search_files(
    stream: &Connection,
    root: &Path,
    query: &str,
    case_sensitive: bool,
    show_hidden: bool,
    limit: usize,
    deadline: Instant,
) -> Result<(u16, Value), FsError> {
    let q = if case_sensitive {
        query.to_string()
    } else {
        query.to_lowercase()
    };
    let root_fd = open_root_dir(root)?;
    let mut stack: Vec<(File, String, usize)> = vec![(root_fd, String::new(), 0)];
    let mut visited = 0usize;
    let mut truncated = false;
    let mut matches: Vec<(u8, usize, String, Value)> = Vec::new();

    while let Some((dir_fd, prefix, depth)) = stack.pop() {
        if Instant::now() >= deadline || visited >= MAX_SEARCH_VISITED {
            truncated = true;
            break;
        }
        if !stream.still_authorized() {
            return Err(FsError::new(403, "device_revoked"));
        }
        let Ok(mut dir_stream) = DirStream::open(&dir_fd) else {
            continue;
        };
        while let Some(name) = dir_stream.next_name() {
            visited += 1;
            if visited >= MAX_SEARCH_VISITED || Instant::now() >= deadline {
                truncated = true;
                break;
            }
            let Ok(Some(st)) = stat_at(&dir_fd, &name) else {
                continue;
            };
            let ftype = st.st_mode & libc::S_IFMT;
            if ftype == libc::S_IFDIR {
                if should_skip_search_dir(&name, show_hidden) {
                    continue;
                }
                if depth + 1 < MAX_SEARCH_DEPTH {
                    if let Ok(c_name) = to_cstring(&name) {
                        let next_fd = unsafe {
                            libc::openat(
                                dir_fd.as_raw_fd(),
                                c_name.as_ptr(),
                                libc::O_RDONLY
                                    | libc::O_DIRECTORY
                                    | libc::O_NOFOLLOW
                                    | libc::O_CLOEXEC
                                    | libc::O_NONBLOCK,
                            )
                        };
                        if next_fd >= 0 {
                            stack.push((
                                unsafe { File::from_raw_fd(next_fd) },
                                join_rel(&prefix, &name),
                                depth + 1,
                            ));
                        }
                    }
                }
                continue;
            }
            if ftype != libc::S_IFREG {
                continue;
            }
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            let rel = join_rel(&prefix, &name);
            let cmp_name = if case_sensitive { name.clone() } else { name.to_lowercase() };
            let cmp_rel = if case_sensitive { rel.clone() } else { rel.to_lowercase() };
            let rank = if cmp_name == q {
                Some(0u8)
            } else if cmp_name.starts_with(&q) {
                Some(1)
            } else if cmp_name.contains(&q) {
                Some(2)
            } else if cmp_rel.contains(&q) {
                Some(3)
            } else {
                None
            };
            if let Some(rank) = rank {
                matches.push((
                    rank,
                    rel.len(),
                    rel.clone(),
                    json!({
                        "path": rel,
                        "name": name,
                        "kind": "file",
                        "size": st.st_size.max(0) as u64,
                    }),
                ));
            }
        }
    }

    matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2)));
    if matches.len() > limit {
        truncated = true;
    }
    let items: Vec<Value> = matches.into_iter().take(limit).map(|m| m.3).collect();
    Ok((
        200,
        json!({
            "mode": "files",
            "matches": items,
            "truncated": truncated,
        }),
    ))
}

fn read_bounded_line<R: BufRead>(reader: &mut R, limit: usize) -> Option<Result<String, ()>> {
    let mut buf = Vec::new();
    loop {
        let available = match reader.fill_buf() {
            Ok([]) => {
                if buf.is_empty() {
                    return None;
                }
                return Some(Ok(String::from_utf8_lossy(&buf).into_owned()));
            }
            Ok(data) => data,
            Err(_) => return None,
        };
        if let Some(nl) = available.iter().position(|&b| b == b'\n') {
            let take = nl + 1;
            let oversized = buf.len() + take > limit;
            if !oversized {
                buf.extend_from_slice(&available[..nl]);
            }
            reader.consume(take);
            if oversized {
                return Some(Err(()));
            }
            return Some(Ok(String::from_utf8_lossy(&buf).into_owned()));
        }
        let len = available.len();
        if buf.len() + len <= limit {
            buf.extend_from_slice(available);
        } else if buf.len() <= limit {
            // Mark oversized by pushing past limit once, then discard rest of line.
            buf.resize(limit + 1, 0);
        }
        reader.consume(len);
    }
}

fn try_ripgrep_search(
    stream: &Connection,
    root: &Path,
    query: &str,
    case_sensitive: bool,
    show_hidden: bool,
    limit: usize,
    deadline: Instant,
) -> Result<Option<Value>, FsError> {
    let mut cmd = Command::new("rg");
    cmd.current_dir(root)
        .env_remove("RIPGREP_CONFIG_PATH")
        .args([
            "--no-config",
            "--json",
            "--no-follow",
            "--fixed-strings",
            "--max-filesize",
            "2M",
            "--max-count",
            "20",
            "--max-columns",
            "512",
            "--max-columns-preview",
        ]);
    if case_sensitive {
        cmd.arg("--case-sensitive");
    } else {
        cmd.arg("--ignore-case");
    }
    if show_hidden {
        cmd.args(["--hidden", "--glob", "!.git"]);
    }
    cmd.arg("--").arg(query).arg(".");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let Ok(mut child) = cmd.spawn() else {
        return Ok(None);
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(None);
    };

    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(stdout);
        while let Some(res) = read_bounded_line(&mut reader, MAX_RG_STDOUT_LINE_BYTES) {
            if let Ok(line) = res {
                if tx.send(line).is_err() {
                    break;
                }
            }
        }
    });

    let mut matches = Vec::new();
    let mut truncated = false;
    loop {
        if Instant::now() >= deadline {
            truncated = true;
            break;
        }
        if !stream.still_authorized() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(FsError::new(403, "device_revoked"));
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(rem.min(Duration::from_millis(100))) {
            Ok(line) => {
                let Ok(ev) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if ev.get("type").and_then(|v| v.as_str()) != Some("match") {
                    continue;
                }
                let data = &ev["data"];
                let Some(raw_path) = data["path"]["text"].as_str() else {
                    continue;
                };
                let rel = raw_path.strip_prefix("./").unwrap_or(raw_path);
                let line_num = data["line_number"].as_u64().unwrap_or(1);
                let raw_line = data["lines"]["text"]
                    .as_str()
                    .unwrap_or("")
                    .trim_end_matches(&['\r', '\n'][..]);
                let sub = data["submatches"].as_array().and_then(|a| a.first());
                let byte_start = sub.and_then(|s| s["start"].as_u64()).unwrap_or(0) as usize;
                let byte_end = sub.and_then(|s| s["end"].as_u64()).unwrap_or(0) as usize;
                let char_start = char_len_of_prefix(raw_line, byte_start);
                let char_end = char_len_of_prefix(raw_line, byte_end);
                let (preview, _) = trim_preview(raw_line);
                let preview_chars = preview.chars().count();
                let clamped_start = char_start.min(preview_chars);
                let clamped_end = char_end.min(preview_chars);

                matches.push(json!({
                    "path": rel,
                    "line": line_num,
                    "column": char_start + 1,
                    "preview": preview,
                    "matchStart": clamped_start,
                    "matchEnd": clamped_end,
                }));
                if matches.len() >= limit {
                    truncated = true;
                    break;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    let _ = child.kill();
    let _ = child.wait();

    Ok(Some(json!({
        "mode": "content",
        "matches": matches,
        "truncated": truncated,
    })))
}

fn search_content_walk(
    stream: &Connection,
    root: &Path,
    query: &str,
    case_sensitive: bool,
    show_hidden: bool,
    limit: usize,
    deadline: Instant,
) -> Result<(u16, Value), FsError> {
    let q_cmp = if case_sensitive {
        query.to_string()
    } else {
        query.to_lowercase()
    };
    let root_fd = open_root_dir(root)?;
    let mut stack: Vec<(File, String, usize)> = vec![(root_fd, String::new(), 0)];
    let mut visited = 0usize;
    let mut truncated = false;
    let mut matches = Vec::new();

    while let Some((dir_fd, prefix, depth)) = stack.pop() {
        if Instant::now() >= deadline || visited >= MAX_SEARCH_VISITED || matches.len() >= limit {
            truncated = true;
            break;
        }
        if !stream.still_authorized() {
            return Err(FsError::new(403, "device_revoked"));
        }
        let Ok(mut dir_stream) = DirStream::open(&dir_fd) else {
            continue;
        };
        while let Some(name) = dir_stream.next_name() {
            visited += 1;
            if Instant::now() >= deadline || visited >= MAX_SEARCH_VISITED || matches.len() >= limit {
                truncated = true;
                break;
            }
            let Ok(Some(st)) = stat_at(&dir_fd, &name) else {
                continue;
            };
            let ftype = st.st_mode & libc::S_IFMT;
            if ftype == libc::S_IFDIR {
                if should_skip_search_dir(&name, show_hidden) {
                    continue;
                }
                if depth + 1 < MAX_SEARCH_DEPTH {
                    if let Ok(c_name) = to_cstring(&name) {
                        let next_fd = unsafe {
                            libc::openat(
                                dir_fd.as_raw_fd(),
                                c_name.as_ptr(),
                                libc::O_RDONLY
                                    | libc::O_DIRECTORY
                                    | libc::O_NOFOLLOW
                                    | libc::O_CLOEXEC
                                    | libc::O_NONBLOCK,
                            )
                        };
                        if next_fd >= 0 {
                            stack.push((
                                unsafe { File::from_raw_fd(next_fd) },
                                join_rel(&prefix, &name),
                                depth + 1,
                            ));
                        }
                    }
                }
                continue;
            }
            if ftype != libc::S_IFREG {
                continue;
            }
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            if (st.st_size as u64) > MAX_READ_BYTES {
                continue;
            }
            let Ok((file, _)) = open_regular_file(&dir_fd, &name) else {
                continue;
            };
            let mut bytes = Vec::new();
            if file.take(MAX_READ_BYTES + 1).read_to_end(&mut bytes).is_err() {
                continue;
            }
            if bytes.len() as u64 > MAX_READ_BYTES || is_binary(&bytes) {
                continue;
            }
            let Ok(text) = String::from_utf8(bytes) else {
                continue;
            };
            let rel = join_rel(&prefix, &name);
            let mut per_file = 0usize;
            for (idx, line) in text.lines().enumerate() {
                let found = if case_sensitive {
                    line.find(&q_cmp).map(|b| (b, b + q_cmp.len()))
                } else {
                    let lower = line.to_lowercase();
                    lower.find(&q_cmp).map(|b| {
                        let char_start = char_len_of_prefix(&lower, b);
                        let char_len = q_cmp.chars().count();
                        (char_start, char_start + char_len)
                    })
                };
                if let Some((a, b)) = found {
                    let (char_start, char_end) = if case_sensitive {
                        (char_len_of_prefix(line, a), char_len_of_prefix(line, b))
                    } else {
                        (a, b)
                    };
                    let (preview, _) = trim_preview(line);
                    let pchars = preview.chars().count();
                    matches.push(json!({
                        "path": rel,
                        "line": idx + 1,
                        "column": char_start + 1,
                        "preview": preview,
                        "matchStart": char_start.min(pchars),
                        "matchEnd": char_end.min(pchars),
                    }));
                    per_file += 1;
                    if matches.len() >= limit {
                        truncated = true;
                        break;
                    }
                    if per_file >= 20 {
                        break;
                    }
                }
            }
        }
    }

    Ok((
        200,
        json!({
            "mode": "content",
            "matches": matches,
            "truncated": truncated,
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::{loopback_server, serve_connection};
    use std::io::{Read, Write};
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempRoot {
        path: PathBuf,
        _guard: Option<TestRootAllowGuard>,
    }

    impl TempRoot {
        fn new(tag: &str) -> Self {
            Self::create(tag, true)
        }
        fn unregistered(tag: &str) -> Self {
            Self::create(tag, false)
        }
        fn create(tag: &str, register: bool) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "sd-bridge-fs-{}-{}-{}-{}",
                tag,
                std::process::id(),
                seq,
                random_hex(4)
            ));
            fs::create_dir_all(&p).unwrap();
            let canonical = p.canonicalize().unwrap();
            let guard = if register {
                Some(allow_test_root(canonical.clone()))
            } else {
                None
            };
            Self {
                path: canonical,
                _guard: guard,
            }
        }
        fn path(&self) -> &Path {
            &self.path
        }
    }
    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn call_fs(path: &str, body: Value) -> (u16, Value) {
        let path = path.to_string();
        let (mut client, server) = loopback_server(move |mut conn| {
            let req = Request {
                method: "POST".into(),
                path,
                query: String::new(),
                keep_alive: false,
                headers: Default::default(),
                body: body.to_string(),
                _upload_slot: None,
            };
            handle(&mut conn, &req);
        });
        let mut raw = Vec::new();
        client.read_to_end(&mut raw).unwrap();
        server.join().unwrap();
        let text = String::from_utf8(raw).unwrap();
        let (head, body_str) = text.split_once("\r\n\r\n").unwrap();
        let code: u16 = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        (code, serde_json::from_str(body_str).unwrap())
    }

    #[test]
    fn bridge_fs_tree_sorts_dirs_first_and_respects_hidden_and_symlinks() {
        let root = TempRoot::new("tree");
        fs::create_dir(root.path().join("src")).unwrap();
        fs::create_dir(root.path().join(".git")).unwrap();
        fs::write(root.path().join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(root.path().join("README.md"), "# Hello\n").unwrap();
        fs::write(root.path().join(".env"), "SECRET=1\n").unwrap();
        symlink("/etc/passwd", root.path().join("escape_link")).unwrap();

        let (code, res) = call_fs(
            "/api/v1/fs/tree",
            json!({"root": root.path(), "path": "", "showHidden": false}),
        );
        assert_eq!(code, 200);
        let entries = res["entries"].as_array().unwrap();
        let names: Vec<_> = entries.iter().map(|e| e["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["src", "escape_link", "README.md"]);
        assert_eq!(entries[0]["kind"], "dir");
        assert_eq!(entries[0]["hasChildren"], true);
        assert_eq!(entries[1]["kind"], "symlink");
        assert_eq!(entries[2]["kind"], "file");

        let (code, hidden_res) = call_fs(
            "/api/v1/fs/tree",
            json!({"root": root.path(), "path": "", "showHidden": true}),
        );
        assert_eq!(code, 200);
        let hidden_names: Vec<_> = hidden_res["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert!(hidden_names.contains(&".git"));
        assert!(hidden_names.contains(&".env"));
    }

    #[test]
    fn bridge_fs_tree_distinguishes_empty_directories_from_nested_ones() {
        let root = TempRoot::new("tree-children");
        fs::create_dir(root.path().join("empty")).unwrap();
        fs::create_dir_all(root.path().join("nested/child")).unwrap();

        let (code, res) = call_fs("/api/v1/fs/tree", json!({"root": root.path()}));
        assert_eq!(code, 200);
        let entries = res["entries"].as_array().unwrap();
        assert_eq!(entries[0]["name"], "empty");
        assert_eq!(entries[0]["hasChildren"], false);
        assert_eq!(entries[1]["name"], "nested");
        assert_eq!(entries[1]["hasChildren"], true);
    }

    #[test]
    fn bridge_fs_rejects_traversal_and_symlink_escape() {
        let root = TempRoot::new("escape");
        let outside = TempRoot::unregistered("outside");
        fs::write(outside.path().join("secret.txt"), "top secret").unwrap();
        symlink(outside.path(), root.path().join("out_dir")).unwrap();
        symlink(outside.path().join("secret.txt"), root.path().join("out_file")).unwrap();

        for (route, payload) in [
            ("/api/v1/fs/tree", json!({"root": root.path(), "path": "../"})),
            ("/api/v1/fs/tree", json!({"root": root.path(), "path": "out_dir"})),
            ("/api/v1/fs/read", json!({"root": root.path(), "path": "../secret.txt"})),
            ("/api/v1/fs/read", json!({"root": root.path(), "path": "out_file"})),
            ("/api/v1/fs/read", json!({"root": root.path(), "path": "out_dir/secret.txt"})),
            ("/api/v1/fs/write", json!({"root": root.path(), "path": "out_file", "content": "x"})),
            ("/api/v1/fs/write", json!({"root": root.path(), "path": "out_dir/new.txt", "content": "x"})),
            ("/api/v1/fs/mkdir", json!({"root": root.path(), "path": "out_dir/sub"})),
            ("/api/v1/fs/delete", json!({"root": root.path(), "path": ""})),
        ] {
            let (code, body) = call_fs(route, payload.clone());
            assert_eq!(code, 400, "expected 400 for {route} {payload}: {body}");
        }

        let (code, _) = call_fs("/api/v1/fs/read", json!({"root": "/", "path": "etc/passwd"}));
        assert_eq!(code, 403);
    }

    #[test]
    fn bridge_fs_rejects_unregistered_root_and_sensitive_dirs() {
        let allowed = TempRoot::new("allowed");
        let sub = allowed.path().join("nested");
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("ok.txt"), "ok").unwrap();

        let (code, _) = call_fs("/api/v1/fs/read", json!({"root": sub, "path": "ok.txt"}));
        assert_eq!(code, 200, "subdirectory of registered workspace must be allowed");

        let unregistered = TempRoot::unregistered("unreg");
        fs::write(unregistered.path().join("nope.txt"), "nope").unwrap();
        let (code, err) = call_fs("/api/v1/fs/tree", json!({"root": unregistered.path(), "path": ""}));
        assert_eq!(code, 403);
        assert_eq!(err["error"], "root_not_allowed");

        // System subpaths and HOME itself are always blocked, even if explicitly passed in allowed_roots.
        if Path::new("/etc/ssh").is_dir() {
            let err = validate_root_with_allowed("/etc/ssh", &[PathBuf::from("/etc/ssh")]).unwrap_err();
            assert_eq!(err.status, 403);
            assert_eq!(err.code, "root_not_allowed");
        }
        if let Some(home) = canonical_home() {
            let err = validate_root_with_allowed(&home.to_string_lossy(), std::slice::from_ref(&home))
                .unwrap_err();
            assert_eq!(err.status, 403);
            assert_eq!(err.code, "root_not_allowed");

            for rel in [".ssh", ".config/super-desktop"] {
                let candidate = home.join(rel);
                if candidate.is_dir() {
                    let err = validate_root_with_allowed(
                        &candidate.to_string_lossy(),
                        std::slice::from_ref(&candidate),
                    )
                    .unwrap_err();
                    assert_eq!(err.status, 403);
                    assert_eq!(err.code, "root_not_allowed");
                }
            }
        }
    }

    #[test]
    fn bridge_fs_rejects_hard_links_on_read_and_write() {
        let root = TempRoot::new("hardlink");
        let outside = TempRoot::unregistered("hl_outside");
        let outside_file = outside.path().join("secret.txt");
        let linked = root.path().join("linked.txt");
        fs::write(&outside_file, "secret").unwrap();
        fs::hard_link(&outside_file, &linked).unwrap();

        let (code, res) = call_fs("/api/v1/fs/read", json!({"root": root.path(), "path": "linked.txt"}));
        assert_eq!(code, 400);
        assert_eq!(res["error"], "hard_link_not_allowed");

        let (code, res) = call_fs(
            "/api/v1/fs/write",
            json!({"root": root.path(), "path": "linked.txt", "content": "hijack", "force": true}),
        );
        assert_eq!(code, 400);
        assert_eq!(res["error"], "hard_link_not_allowed");
    }

    #[test]
    fn bridge_fs_write_strips_suid_sgid_bits() {
        let root = TempRoot::new("suid");
        let target = root.path().join("tool.sh");
        fs::write(&target, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o4755)).unwrap();

        let (code, _) = call_fs(
            "/api/v1/fs/write",
            json!({"root": root.path(), "path": "tool.sh", "content": "#!/bin/sh\necho ok\n"}),
        );
        assert_eq!(code, 200);
        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode, 0o0755);
    }

    #[test]
    fn bridge_fs_read_write_optimistic_concurrency_and_preserves_permissions() {
        let root = TempRoot::new("rw");
        let script = root.path().join("run.sh");
        fs::write(&script, "#!/bin/sh\necho one\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

        let (code, read_doc) = call_fs(
            "/api/v1/fs/read",
            json!({"root": root.path(), "path": "run.sh"}),
        );
        assert_eq!(code, 200);
        assert_eq!(read_doc["language"], "bash");
        let rev1 = read_doc["revision"].as_str().unwrap().to_string();

        let (code, write_doc) = call_fs(
            "/api/v1/fs/write",
            json!({
                "root": root.path(),
                "path": "run.sh",
                "content": "#!/bin/sh\necho two\n",
                "expectedRevision": rev1,
            }),
        );
        assert_eq!(code, 200);
        assert_eq!(write_doc["created"], false);
        assert_eq!(fs::metadata(&script).unwrap().permissions().mode() & 0o777, 0o755);

        let (code, conflict) = call_fs(
            "/api/v1/fs/write",
            json!({
                "root": root.path(),
                "path": "run.sh",
                "content": "stale overwrite",
                "expectedRevision": rev1,
            }),
        );
        assert_eq!(code, 409);
        assert_eq!(conflict["error"], "file_changed_on_disk");
        assert!(fs::read_to_string(&script).unwrap().contains("echo two"));

        let (code, _) = call_fs(
            "/api/v1/fs/write",
            json!({
                "root": root.path(),
                "path": "run.sh",
                "content": "#!/bin/sh\necho forced\n",
                "expectedRevision": rev1,
                "force": true,
            }),
        );
        assert_eq!(code, 200);
        assert!(fs::read_to_string(&script).unwrap().contains("echo forced"));

        let (code, created) = call_fs(
            "/api/v1/fs/write",
            json!({"root": root.path(), "path": "fresh.txt", "content": "hi", "createOnly": true}),
        );
        assert_eq!(code, 200);
        assert_eq!(created["created"], true);
        let (code, exists_err) = call_fs(
            "/api/v1/fs/write",
            json!({"root": root.path(), "path": "fresh.txt", "content": "hi2", "createOnly": true}),
        );
        assert_eq!(code, 409);
        assert_eq!(exists_err["error"], "already_exists");
    }

    #[test]
    fn bridge_fs_rejects_binary_and_oversized_files() {
        let root = TempRoot::new("limits");
        fs::write(root.path().join("bin.dat"), b"abc\x00def").unwrap();
        let big = vec![b'a'; (MAX_READ_BYTES as usize) + 16];
        fs::write(root.path().join("huge.txt"), &big).unwrap();

        let (code, res) = call_fs("/api/v1/fs/read", json!({"root": root.path(), "path": "bin.dat"}));
        assert_eq!(code, 415);
        assert_eq!(res["error"], "binary_file");

        let (code, res) = call_fs("/api/v1/fs/read", json!({"root": root.path(), "path": "huge.txt"}));
        assert_eq!(code, 413);
        assert_eq!(res["error"], "file_too_large");
    }

    #[test]
    fn bridge_fs_mkdir_rename_delete_trash_and_permanent() {
        let root = TempRoot::new("ops");
        let (code, _) = call_fs(
            "/api/v1/fs/mkdir",
            json!({"root": root.path(), "path": "a/b/c", "parents": true}),
        );
        assert_eq!(code, 201);
        assert!(root.path().join("a/b/c").is_dir());

        fs::write(root.path().join("a/b/note.md"), "hello").unwrap();
        fs::write(root.path().join("a/b/existing.md"), "stay").unwrap();

        // Atomic RENAME_NOREPLACE prevents overwriting existing destination.
        let (code, err) = call_fs(
            "/api/v1/fs/rename",
            json!({"root": root.path(), "from": "a/b/note.md", "to": "a/b/existing.md"}),
        );
        assert_eq!(code, 409);
        assert_eq!(err["error"], "already_exists");

        let (code, _) = call_fs(
            "/api/v1/fs/rename",
            json!({"root": root.path(), "from": "a/b/note.md", "to": "a/b/c/note2.md"}),
        );
        assert_eq!(code, 200);
        assert!(!root.path().join("a/b/note.md").exists());
        assert!(root.path().join("a/b/c/note2.md").exists());

        let (code, _) = call_fs(
            "/api/v1/fs/rename",
            json!({"root": root.path(), "from": "a/b", "to": "a/b/sub"}),
        );
        assert_eq!(code, 400);

        // Iterative permanent delete handles nested dirs without following symlinks.
        let outside = TempRoot::unregistered("stay");
        fs::write(outside.path().join("keep.txt"), "keep").unwrap();
        symlink(outside.path(), root.path().join("a/b/link_out")).unwrap();
        let (code, del) = call_fs(
            "/api/v1/fs/delete",
            json!({"root": root.path(), "path": "a", "permanent": true}),
        );
        assert_eq!(code, 200);
        assert_eq!(del["deleted"], true);
        assert!(!root.path().join("a").exists());
        assert!(outside.path().join("keep.txt").exists());
    }

    #[test]
    fn bridge_fs_iterative_delete_handles_nested_dirs_safely() {
        let root = TempRoot::new("deep_del");
        let mut p = root.path().join("deep");
        for i in 0..10 {
            p = p.join(format!("d{i}"));
        }
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("leaf.txt"), "x").unwrap();

        let (code, del) = call_fs(
            "/api/v1/fs/delete",
            json!({"root": root.path(), "path": "deep", "permanent": true}),
        );
        assert_eq!(code, 200);
        assert_eq!(del["deleted"], true);
        assert!(!root.path().join("deep").exists());
    }

    #[test]
    fn bridge_fs_search_files_and_content() {
        let root = TempRoot::new("search");
        fs::create_dir_all(root.path().join("src")).unwrap();
        fs::create_dir_all(root.path().join("node_modules/pkg")).unwrap();
        fs::write(root.path().join("src/lib.rs"), "pub fn greet_user() {\n    println!(\"Привіт\");\n}\n").unwrap();
        fs::write(root.path().join("node_modules/pkg/index.js"), "greet_user()\n").unwrap();
        fs::write(root.path().join("src/blob.bin"), b"greet_user\x00binary").unwrap();

        let (code, files_res) = call_fs(
            "/api/v1/fs/search",
            json!({"root": root.path(), "query": "lib", "mode": "files"}),
        );
        assert_eq!(code, 200);
        let paths: Vec<_> = files_res["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, vec!["src/lib.rs"]);

        let (code, walk_res) = search_content_walk(
            &Connection::plain(crate::bridge::loopback_pair().1),
            root.path(),
            "greet_user",
            false,
            false,
            50,
            Instant::now() + SEARCH_DEADLINE,
        )
        .unwrap();
        assert_eq!(code, 200);
        let matches = walk_res["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["path"], "src/lib.rs");
        assert_eq!(matches[0]["line"], 1);
    }

    #[test]
    fn bridge_fs_http_auth_origin_and_large_write_body() {
        let (mut client, server) = crate::bridge::loopback_pair();
        let worker = std::thread::spawn(move || serve_connection(Connection::plain(server), None));
        client
            .write_all(b"POST /api/v1/fs/tree HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        worker.join().unwrap();
        assert!(resp.starts_with("HTTP/1.1 401 Unauthorized"));

        let (mut client, server) = crate::bridge::loopback_pair();
        let worker = std::thread::spawn(move || serve_connection(Connection::plain(server), None));
        client
            .write_all(b"POST /api/v1/fs/tree HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://evil.test\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        worker.join().unwrap();
        assert!(resp.starts_with("HTTP/1.1 403 Forbidden"));
    }
}
