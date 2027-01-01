//! Universal, strictly per-repository workspace resolver with `.gitignore`-aware walking
//! and self-contained `<repo>/.codegraphtool/index.sqlite` storage.
use regex::Regex;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Hidden, auto-gitignored directory inside each repository holding its isolated index DB.
pub const REPO_STATE_DIR: &str = ".codegraphtool";
/// SQLite index filename stored inside `<repo>/.codegraphtool/`.
pub const REPO_DB_FILE: &str = "index.sqlite";

pub const SKIP_DIRS: &[&str] = &[
    ".git",
    REPO_STATE_DIR,
    ".godot",
    ".import",
    ".vscode",
    ".idea",
    "target",
    "node_modules",
    "build",
    "dist",
    ".next",
    ".nuxt",
    ".venv",
    "venv",
    "__pycache__",
    "vendor",
    "third_party",
    "Pods",
    "DerivedData",
    "Library",
    "Temp",
    "Obj",
    "Logs",
    "UserSettings",
    "Intermediate",
    "Binaries",
    "Saved",
    "managed_components",
    "godot-cpp",
    "addons",
    ".test_logs",
    "captures",
    ".gradle",
    "__snapshots__",
];

pub const ALL_SUPPORTED_EXTS: &[&str] = &[
    ".rs",
    ".gd",
    ".gdshader",
    ".gdshaderinc",
    ".tscn",
    ".cs",
    ".shader",
    ".hlsl",
    ".cginc",
    ".compute",
    ".asmdef",
    ".unity",
    ".prefab",
    ".uxml",
    ".uss",
    ".h",
    ".hpp",
    ".hh",
    ".inl",
    ".c",
    ".cc",
    ".cpp",
    ".cxx",
    ".usf",
    ".ush",
    ".uproject",
    ".uplugin",
    ".ts",
    ".tsx",
    ".js",
    ".jsx",
    ".mjs",
    ".cjs",
    ".py",
    ".pyi",
    ".go",
    ".java",
    ".kt",
    ".kts",
    ".swift",
    ".php",
    ".rb",
    ".lua",
    ".qml",
    ".wgsl",
    ".glsl",
    ".vert",
    ".frag",
    ".comp",
    ".vue",
    ".svelte",
    ".astro",
    ".html",
    ".htm",
    ".css",
    ".scss",
    ".sass",
    ".sql",
    ".proto",
    ".graphql",
    ".gql",
    ".sh",
    ".bash",
    ".zsh",
    ".tf",
    ".tfvars",
    ".dockerfile",
    ".dart",
    ".zig",
    ".ex",
    ".exs",
    ".scala",
    ".sc",
    ".md",
];

#[derive(Clone, Debug)]
pub struct ScanRoot {
    pub path: PathBuf,
    pub repo: String,
    pub exts: HashSet<String>,
    pub rel_base: PathBuf,
    pub prefix: String,
    pub include_unity_meta: bool,
}

#[derive(Clone, Debug)]
pub struct WorkspaceConfig {
    pub profile: &'static str,
    pub name: String,
    pub git_root: PathBuf,
    pub db_path: PathBuf,
    pub roots: Vec<ScanRoot>,
    pub extra_files: Vec<(PathBuf, String, PathBuf, String)>,
    pub autoloads: BTreeMap<String, String>,
    pub godot_dir: Option<PathBuf>,
}

fn ext_set(exts: &[&str]) -> HashSet<String> {
    exts.iter().map(|s| (*s).to_string()).collect()
}

pub fn find_git_root(start: &Path) -> PathBuf {
    let resolved = fs::canonicalize(start).unwrap_or_else(|_| start.to_path_buf());
    let cur = if resolved.is_file() {
        resolved.parent().unwrap_or(&resolved)
    } else {
        &resolved
    };
    for cand in cur.ancestors() {
        if cand.join(".git").exists() {
            return cand.to_path_buf();
        }
    }
    cur.to_path_buf()
}

/// Return the isolated SQLite index path for a repository: `<git_root>/.codegraphtool/index.sqlite`.
pub fn repo_db_path(git_root: &Path) -> PathBuf {
    git_root.join(REPO_STATE_DIR).join(REPO_DB_FILE)
}

fn ensure_repo_gitignore_entry(git_root: &Path) -> io::Result<bool> {
    if !git_root.join(".git").exists() {
        return Ok(false);
    }
    let gi_path = git_root.join(".gitignore");
    if let Ok(meta) = fs::symlink_metadata(&gi_path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Refusing to modify symlinked or non-regular .gitignore",
            ));
        }
    }
    let prev = match fs::read_to_string(&gi_path) {
        Ok(s) => s,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let already_ignored = prev.lines().any(|line| {
        matches!(
            line.trim(),
            ".codegraphtool" | ".codegraphtool/" | "/.codegraphtool" | "/.codegraphtool/"
        )
    });
    if already_ignored {
        return Ok(false);
    }
    let mut next = prev;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(".codegraphtool/\n");
    super::settings::atomic_write_preserving_parent(&gi_path, next.as_bytes(), 0o644)?;
    Ok(true)
}

/// Ensure `<git_root>/.codegraphtool/` exists with private `0700` permissions, a self-ignoring
/// `.codegraphtool/.gitignore` (`*\n`), and a `.codegraphtool/` entry in `<git_root>/.gitignore`.
/// Refuses `/`, `$HOME`, non-directories, and symlinks.
pub fn ensure_repo_infrastructure(git_root: &Path) -> io::Result<PathBuf> {
    let home = super::settings::home_dir_checked()?;
    ensure_repo_infrastructure_with_home(git_root, &home)
}

pub fn ensure_repo_infrastructure_with_home(git_root: &Path, home: &Path) -> io::Result<PathBuf> {
    if !git_root.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Repository directory does not exist: {}", git_root.display()),
        ));
    }
    let canon_root = fs::canonicalize(git_root).unwrap_or_else(|_| git_root.to_path_buf());
    let canon_home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    if canon_root == Path::new("/") || canon_root == canon_home {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Refusing to create .codegraphtool inside / or $HOME",
        ));
    }

    let state_dir = canon_root.join(REPO_STATE_DIR);
    if let Ok(meta) = fs::symlink_metadata(&state_dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("Refusing non-directory or symlinked {}", state_dir.display()),
            ));
        }
    }
    crate::platform::fs::ensure_private_dir(&state_dir)?;

    let inner_gi = state_dir.join(".gitignore");
    if let Ok(meta) = fs::symlink_metadata(&inner_gi) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("Refusing non-regular or symlinked {}", inner_gi.display()),
            ));
        }
    }
    if !inner_gi.exists() {
        super::settings::atomic_write_preserving_parent(&inner_gi, b"*\n", 0o644)?;
    }

    ensure_repo_gitignore_entry(&canon_root)?;
    Ok(repo_db_path(&canon_root))
}

pub fn parse_godot_autoloads(godot_dir: &Path) -> BTreeMap<String, String> {
    let proj = godot_dir.join("project.godot");
    let Ok(text) = fs::read_to_string(proj) else {
        return BTreeMap::new();
    };
    let res_re = Regex::new(r#"res://([^"]+)"#).unwrap();
    let mut out = BTreeMap::new();
    let mut in_section = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_section = line == "[autoload]";
            continue;
        }
        if !in_section || line.is_empty() || line.starts_with(';') {
            continue;
        }
        if let Some((name, val)) = line.split_once('=') {
            if let Some(cap) = res_re.captures(val) {
                out.insert(name.trim().to_string(), cap[1].to_string());
            }
        }
    }
    out
}

fn has_file_with_ext(dir: &Path, ext: &str) -> bool {
    fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            e.path()
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(ext))
        })
}

fn add_companion_subdirs_inside_root(
    git_root: &Path,
    skip_names: &[&str],
    roots: &mut Vec<ScanRoot>,
) {
    let skip_set: HashSet<&str> = SKIP_DIRS.iter().copied().collect();
    let ignore = GitIgnoreRules::from_dir(git_root);
    let Ok(rd) = fs::read_dir(git_root) else {
        return;
    };
    let mut dirs: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            if ft.is_symlink() || !ft.is_dir() {
                return None;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.')
                || skip_set.contains(name.as_str())
                || skip_names.contains(&name.as_str())
                || ignore.is_ignored(&name, true)
            {
                return None;
            }
            Some((name, e.path()))
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    let exts = ext_set(ALL_SUPPORTED_EXTS);
    for (_, path) in dirs {
        roots.push(ScanRoot {
            path,
            repo: "repo".into(),
            exts: exts.clone(),
            rel_base: git_root.to_path_buf(),
            prefix: String::new(),
            include_unity_meta: false,
        });
    }
}

fn find_godot_project_dir(git_root: &Path) -> Option<PathBuf> {
    if git_root.join("project.godot").is_file() {
        return Some(git_root.to_path_buf());
    }
    let skip_set: HashSet<&str> = SKIP_DIRS.iter().copied().collect();
    let ignore = GitIgnoreRules::from_dir(git_root);
    let rd = fs::read_dir(git_root).ok()?;
    let mut children: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            if ft.is_symlink() || !ft.is_dir() {
                return None;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.')
                || skip_set.contains(name.as_str())
                || ignore.is_ignored(&name, true)
            {
                return None;
            }
            Some((name, e.path()))
        })
        .collect();
    children.sort_by(|a, b| a.0.cmp(&b.0));
    children
        .into_iter()
        .find_map(|(_, p)| p.join("project.godot").is_file().then_some(p))
}

pub fn resolve_workspace(start: Option<&Path>) -> WorkspaceConfig {
    let raw = start
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("SD_CODE_GRAPH_WORKSPACE").map(PathBuf::from))
        .or_else(|| std::env::var_os("CODE_GRAPH_ROOT").map(PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let git_root = find_git_root(&raw);
    let name = git_root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("repo")
        .to_string();
    let db_path = repo_db_path(&git_root);

    // Unity detection: Assets/ + (ProjectSettings/ProjectVersion.txt or *.csproj)
    let assets_dir = git_root.join("Assets");
    if assets_dir.is_dir()
        && (git_root.join("ProjectSettings/ProjectVersion.txt").is_file()
            || has_file_with_ext(&git_root, "csproj"))
    {
        let all_exts = ext_set(ALL_SUPPORTED_EXTS);
        let mut roots = vec![ScanRoot {
            path: assets_dir,
            repo: "unity".into(),
            exts: all_exts.clone(),
            rel_base: git_root.clone(),
            prefix: String::new(),
            include_unity_meta: true,
        }];
        let pkgs = git_root.join("Packages");
        if pkgs.is_dir() {
            roots.push(ScanRoot {
                path: pkgs,
                repo: "unity_pkg".into(),
                exts: all_exts,
                rel_base: git_root.clone(),
                prefix: String::new(),
                include_unity_meta: true,
            });
        }
        add_companion_subdirs_inside_root(
            &git_root,
            &[
                "Assets",
                "Packages",
                "ProjectSettings",
                "Library",
                "Temp",
                "Obj",
                "Logs",
                "UserSettings",
            ],
            &mut roots,
        );
        return WorkspaceConfig {
            profile: "unity",
            name,
            git_root,
            db_path,
            roots,
            extra_files: Vec::new(),
            autoloads: BTreeMap::new(),
            godot_dir: None,
        };
    }

    // Unreal Engine detection: *.uproject in root
    if has_file_with_ext(&git_root, "uproject") {
        let all_exts = ext_set(ALL_SUPPORTED_EXTS);
        let mut roots = Vec::new();
        for (sub, repo) in [("Source", "unreal"), ("Plugins", "unreal_plugin"), ("Shaders", "shader")] {
            let p = git_root.join(sub);
            if p.is_dir() {
                roots.push(ScanRoot {
                    path: p,
                    repo: repo.into(),
                    exts: all_exts.clone(),
                    rel_base: git_root.clone(),
                    prefix: String::new(),
                    include_unity_meta: false,
                });
            }
        }
        add_companion_subdirs_inside_root(
            &git_root,
            &[
                "Source",
                "Plugins",
                "Shaders",
                "Content",
                "Intermediate",
                "Binaries",
                "Saved",
                "DerivedDataCache",
            ],
            &mut roots,
        );
        let mut extra_files = Vec::new();
        if let Ok(rd) = fs::read_dir(&git_root) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) == Some("uproject") {
                    extra_files.push((p, "unreal".into(), git_root.clone(), String::new()));
                }
            }
        }
        return WorkspaceConfig {
            profile: "unreal",
            name,
            git_root,
            db_path,
            roots,
            extra_files,
            autoloads: BTreeMap::new(),
            godot_dir: None,
        };
    }

    // Godot detection: project.godot in git root or any direct non-hidden child directory
    if let Some(godot_dir) = find_godot_project_dir(&git_root) {
        let mut roots = vec![ScanRoot {
            path: godot_dir.clone(),
            repo: "godot".into(),
            exts: ext_set(ALL_SUPPORTED_EXTS),
            rel_base: godot_dir.clone(),
            prefix: String::new(),
            include_unity_meta: false,
        }];
        if godot_dir != git_root {
            if let Some(gname) = godot_dir.file_name().and_then(|s| s.to_str()) {
                add_companion_subdirs_inside_root(&git_root, &[gname], &mut roots);
            }
        }
        let autoloads = parse_godot_autoloads(&godot_dir);
        return WorkspaceConfig {
            profile: "godot",
            name,
            git_root,
            db_path,
            roots,
            extra_files: Vec::new(),
            autoloads,
            godot_dir: Some(godot_dir),
        };
    }

    // Rust workspace detection
    if git_root.join("Cargo.toml").is_file() {
        return WorkspaceConfig {
            profile: "rust",
            name,
            git_root: git_root.clone(),
            db_path,
            roots: vec![ScanRoot {
                path: git_root.clone(),
                repo: "rust".into(),
                exts: ext_set(ALL_SUPPORTED_EXTS),
                rel_base: git_root,
                prefix: String::new(),
                include_unity_meta: false,
            }],
            extra_files: Vec::new(),
            autoloads: BTreeMap::new(),
            godot_dir: None,
        };
    }

    // Generic / polyglot fallback
    WorkspaceConfig {
        profile: "generic",
        name,
        git_root: git_root.clone(),
        db_path,
        roots: vec![ScanRoot {
            path: git_root.clone(),
            repo: "repo".into(),
            exts: ext_set(ALL_SUPPORTED_EXTS),
            rel_base: git_root,
            prefix: String::new(),
            include_unity_meta: false,
        }],
        extra_files: Vec::new(),
        autoloads: BTreeMap::new(),
        godot_dir: None,
    }
}

/// Lightweight `.gitignore` matcher (supports comments, negation ignored, dir prefixes, `*` globs).
#[derive(Clone, Debug, Default)]
pub struct GitIgnoreRules {
    patterns: Vec<(String, bool)>, // (pattern, dir_only)
}

impl GitIgnoreRules {
    pub fn from_dir(dir: &Path) -> Self {
        let mut patterns = Vec::new();
        let Ok(text) = fs::read_to_string(dir.join(".gitignore")) else {
            return Self::default();
        };
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
                continue;
            }
            let dir_only = line.ends_with('/');
            let pat = line.trim_matches('/').to_string();
            if !pat.is_empty() {
                patterns.push((pat, dir_only));
            }
        }
        Self { patterns }
    }

    pub fn is_ignored(&self, name: &str, is_dir: bool) -> bool {
        for (pat, dir_only) in &self.patterns {
            if *dir_only && !is_dir {
                continue;
            }
            if pat == name {
                return true;
            }
            if let Some(suffix) = pat.strip_prefix('*') {
                if !suffix.contains('*') && !suffix.contains('/') && name.ends_with(suffix) {
                    return true;
                }
            }
            if let Some(prefix) = pat.strip_suffix('*') {
                if !prefix.contains('*') && !prefix.contains('/') && name.starts_with(prefix) {
                    return true;
                }
            }
        }
        false
    }
}

/// Walk a `ScanRoot` skipping hidden dirs, `SKIP_DIRS`, and root `.gitignore` entries.
pub fn walk_root_files(root: &ScanRoot) -> Vec<(PathBuf, String, String)> {
    let mut out = Vec::new();
    if !root.path.is_dir() {
        return out;
    }
    let skip: HashSet<&str> = SKIP_DIRS.iter().copied().collect();
    let ignore = GitIgnoreRules::from_dir(&root.rel_base);

    let walker = WalkDir::new(&root.path).into_iter().filter_entry(|e| {
        if e.depth() == 0 {
            return true;
        }
        let Some(name) = e.file_name().to_str() else {
            return false;
        };
        if e.file_type().is_dir() {
            if name.starts_with('.') || skip.contains(name) || ignore.is_ignored(name, true) {
                return false;
            }
        } else if ignore.is_ignored(name, false) {
            return false;
        }
        true
    });

    for entry in walker.flatten() {
        if entry.file_type().is_symlink() || !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let fn_str = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if super::redact::is_sensitive_filename(fn_str) {
            continue;
        }
        let fn_lc = fn_str.to_ascii_lowercase();
        if fn_lc.ends_with(".min.js")
            || fn_lc.ends_with(".min.mjs")
            || fn_lc.ends_with(".bundle.js")
        {
            continue;
        }
        if entry.metadata().is_ok_and(|m| m.len() > 512 * 1024) {
            continue;
        }
        let ext = if root.include_unity_meta && fn_str.ends_with(".cs.meta") {
            ".cs.meta".to_string()
        } else if fn_lc == "dockerfile" || fn_lc.starts_with("dockerfile.") {
            ".dockerfile".to_string()
        } else {
            match path.extension().and_then(|s| s.to_str()) {
                Some(e) => format!(".{}", e.to_ascii_lowercase()),
                None => continue,
            }
        };
        if ext != ".cs.meta" && !root.exts.contains(&ext) {
            continue;
        }
        let Ok(rel_raw) = path.strip_prefix(&root.rel_base) else {
            continue;
        };
        let rel = format!(
            "{}{}",
            root.prefix,
            rel_raw.to_string_lossy().replace('\\', "/")
        );
        out.push((path.to_path_buf(), rel, ext));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canon_temp_dir() -> PathBuf {
        fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir())
    }

    #[test]
    fn workspaces_are_strictly_isolated_per_repo_with_no_hardcoded_siblings() {
        let tmp = canon_temp_dir().join(format!("sd-cg-iso-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let repo_a = tmp.join("alpha");
        let repo_b = tmp.join("beta");
        fs::create_dir_all(repo_a.join(".git")).unwrap();
        fs::create_dir_all(repo_a.join("src")).unwrap();
        fs::create_dir_all(repo_b.join(".git")).unwrap();
        fs::create_dir_all(repo_b.join("src")).unwrap();
        fs::write(repo_a.join("Cargo.toml"), "[package]\nname=\"alpha\"\n").unwrap();
        fs::write(repo_b.join("project.godot"), "[application]\n").unwrap();

        let ws_a = resolve_workspace(Some(&repo_a));
        let ws_b = resolve_workspace(Some(&repo_b));
        assert_eq!(ws_a.db_path, repo_a.join(".codegraphtool/index.sqlite"));
        assert_eq!(ws_b.db_path, repo_b.join(".codegraphtool/index.sqlite"));
        assert_ne!(ws_a.db_path, ws_b.db_path);
        assert!(ws_a.roots.iter().all(|r| r.path.starts_with(&repo_a)));
        assert!(ws_b.roots.iter().all(|r| r.path.starts_with(&repo_b)));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ensure_repo_infrastructure_creates_private_dir_and_gitignore_and_fails_closed() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = canon_temp_dir().join(format!("sd-cg-infra-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let fake_home = tmp.join("home");
        let repo = fake_home.join("work/my_repo");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::set_permissions(&repo, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(repo.join(".gitignore"), "target/\n").unwrap();

        // Refuses / and $HOME
        assert!(ensure_repo_infrastructure_with_home(Path::new("/"), &fake_home).is_err());
        assert!(ensure_repo_infrastructure_with_home(&fake_home, &fake_home).is_err());

        let db_path = ensure_repo_infrastructure_with_home(&repo, &fake_home).unwrap();
        assert_eq!(db_path, repo.join(".codegraphtool/index.sqlite"));
        // Must NEVER chmod 0700 the user's git repository root!
        let repo_mode = fs::metadata(&repo).unwrap().permissions().mode() & 0o777;
        assert_eq!(repo_mode, 0o755, "git_root permissions must be preserved");
        let dir_mode = fs::metadata(repo.join(".codegraphtool"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(
            fs::read_to_string(repo.join(".codegraphtool/.gitignore")).unwrap(),
            "*\n"
        );
        let gi = fs::read_to_string(repo.join(".gitignore")).unwrap();
        assert!(gi.contains("target/\n"));
        assert_eq!(gi.matches(".codegraphtool/").count(), 1);

        // Idempotent second call
        ensure_repo_infrastructure_with_home(&repo, &fake_home).unwrap();
        let gi2 = fs::read_to_string(repo.join(".gitignore")).unwrap();
        assert_eq!(gi2.matches(".codegraphtool/").count(), 1);

        // Refuses symlinked .codegraphtool
        let sym_repo = fake_home.join("work/sym_repo");
        let outside = tmp.join("outside_dir");
        fs::create_dir_all(sym_repo.join(".git")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, sym_repo.join(".codegraphtool")).unwrap();
        assert!(ensure_repo_infrastructure_with_home(&sym_repo, &fake_home).is_err());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn godot_profile_detects_arbitrary_subdir_includes_csharp_and_companion_dirs() {
        let tmp = canon_temp_dir().join(format!("sd-cg-godot-gen-{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let repo = tmp.join("my_godot_game");
        let gd_sub = repo.join("my_custom_godot_dir");
        let tools_sub = repo.join("tools");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(&gd_sub).unwrap();
        fs::create_dir_all(&tools_sub).unwrap();
        fs::write(gd_sub.join("project.godot"), "[application]\n").unwrap();
        fs::write(gd_sub.join("Player.cs"), "public class Player {}\n").unwrap();
        fs::write(tools_sub.join("helper.py"), "def run(): pass\n").unwrap();

        let ws = resolve_workspace(Some(&repo));
        assert_eq!(ws.profile, "godot");
        assert!(ws.roots.iter().any(|r| r.path == gd_sub && r.exts.contains(".cs")));
        assert!(ws.roots.iter().any(|r| r.path == tools_sub));

        let files: Vec<String> = ws
            .roots
            .iter()
            .flat_map(walk_root_files)
            .map(|(_, rel, _)| rel)
            .collect();
        assert!(files.iter().any(|f| f == "Player.cs"), "files: {files:?}");
        assert!(files.iter().any(|f| f == "tools/helper.py"), "files: {files:?}");

        let _ = fs::remove_dir_all(&tmp);
    }
}
