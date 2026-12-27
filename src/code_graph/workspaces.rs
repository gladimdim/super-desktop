//! Universal workspace resolver with `.gitignore`-aware walking and gamedev profiles
//! (Godot, Unity, Unreal Engine, Rust, and generic polyglot repositories).
use super::settings::home_dir;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub const SKIP_DIRS: &[&str] = &[
    ".git",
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
    "legacy_2d",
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

fn cache_db_path(name: &str, unique_key: &str) -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home_dir().join(".cache"))
        .join("super-desktop/code-graph");
    let mut hasher = Sha256::new();
    hasher.update(unique_key.as_bytes());
    let digest = hasher.finalize();
    let short_hex: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    let safe_name: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    base.join(format!("{safe_name}-{short_hex}.sqlite"))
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

fn build_super_desktop_constellation(git_root: &Path) -> WorkspaceConfig {
    let parent = git_root.parent().unwrap_or(git_root);
    let mut roots = Vec::new();
    let mut extra_files = Vec::new();

    let sd = parent.join("super-desktop");
    if sd.is_dir() {
        roots.push(ScanRoot {
            path: sd.join("src"),
            repo: "desktop".into(),
            exts: ext_set(&[".rs"]),
            rel_base: sd.clone(),
            prefix: "desktop:".into(),
            include_unity_meta: false,
        });
        roots.push(ScanRoot {
            path: sd.join("tests"),
            repo: "desktop_tests".into(),
            exts: ext_set(&[".rs"]),
            rel_base: sd.clone(),
            prefix: "desktop:".into(),
            include_unity_meta: false,
        });
        roots.push(ScanRoot {
            path: sd.join("qml-host"),
            repo: "qml_host".into(),
            exts: ext_set(&[".cpp", ".h", ".hpp", ".qml"]),
            rel_base: sd.clone(),
            prefix: "desktop:".into(),
            include_unity_meta: false,
        });
        roots.push(ScanRoot {
            path: sd.join("skills"),
            repo: "desktop_qml".into(),
            exts: ext_set(&[".qml"]),
            rel_base: sd,
            prefix: "desktop:".into(),
            include_unity_meta: false,
        });
    }
    let om = parent.join("OmarchyAILauncher");
    if om.is_dir() {
        roots.push(ScanRoot {
            path: om.join("android"),
            repo: "android".into(),
            exts: ext_set(&[".kt"]),
            rel_base: om.clone(),
            prefix: "android:".into(),
            include_unity_meta: false,
        });
        roots.push(ScanRoot {
            path: om.join("designs"),
            repo: "docs".into(),
            exts: ext_set(&[".md"]),
            rel_base: om.clone(),
            prefix: "omarchy:".into(),
            include_unity_meta: false,
        });
        roots.push(ScanRoot {
            path: om.join("desktop-docs"),
            repo: "docs".into(),
            exts: ext_set(&[".md"]),
            rel_base: om.clone(),
            prefix: "omarchy:".into(),
            include_unity_meta: false,
        });
        let proto = om.join("PROTOCOL.md");
        if proto.is_file() {
            extra_files.push((proto, "docs".into(), om, "omarchy:".into()));
        }
    }
    let ios = parent.join("super-desktop-ios");
    if ios.is_dir() {
        roots.push(ScanRoot {
            path: ios.join("SuperDesktop"),
            repo: "ios".into(),
            exts: ext_set(&[".swift"]),
            rel_base: ios.clone(),
            prefix: "ios:".into(),
            include_unity_meta: false,
        });
        roots.push(ScanRoot {
            path: ios.join("Tests"),
            repo: "ios_tests".into(),
            exts: ext_set(&[".swift"]),
            rel_base: ios,
            prefix: "ios:".into(),
            include_unity_meta: false,
        });
    }
    let esp = parent.join("super-desktop-esp32");
    if esp.is_dir() {
        roots.push(ScanRoot {
            path: esp.join("main"),
            repo: "esp32".into(),
            exts: ext_set(&[".c", ".h", ".cpp"]),
            rel_base: esp,
            prefix: "esp32:".into(),
            include_unity_meta: false,
        });
    }

    let db_path = cache_db_path("super-desktop", "super-desktop-constellation");
    WorkspaceConfig {
        profile: "super-desktop",
        name: "super-desktop".into(),
        git_root: git_root.to_path_buf(),
        db_path,
        roots,
        extra_files,
        autoloads: BTreeMap::new(),
        godot_dir: None,
    }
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
    let db_path = cache_db_path(&name, &git_root.to_string_lossy());

    // Optional constellation auto-detect for Super Desktop's 4 sibling repos
    if matches!(
        name.as_str(),
        "super-desktop" | "OmarchyAILauncher" | "super-desktop-ios" | "super-desktop-esp32"
    ) {
        return build_super_desktop_constellation(&git_root);
    }

    // Unity detection: Assets/ + (ProjectSettings/ProjectVersion.txt or *.csproj)
    let assets_dir = git_root.join("Assets");
    if assets_dir.is_dir()
        && (git_root.join("ProjectSettings/ProjectVersion.txt").is_file()
            || has_file_with_ext(&git_root, "csproj"))
    {
        let unity_exts = ext_set(&[
            ".cs", ".shader", ".hlsl", ".cginc", ".compute", ".asmdef", ".unity", ".prefab",
            ".uxml", ".uss",
        ]);
        let mut roots = vec![ScanRoot {
            path: assets_dir,
            repo: "unity".into(),
            exts: unity_exts.clone(),
            rel_base: git_root.clone(),
            prefix: String::new(),
            include_unity_meta: true,
        }];
        let pkgs = git_root.join("Packages");
        if pkgs.is_dir() {
            roots.push(ScanRoot {
                path: pkgs,
                repo: "unity_pkg".into(),
                exts: unity_exts,
                rel_base: git_root.clone(),
                prefix: String::new(),
                include_unity_meta: true,
            });
        }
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
        let ue_exts = ext_set(&[".h", ".hpp", ".hh", ".inl", ".c", ".cc", ".cpp", ".cxx", ".cs", ".usf", ".ush"]);
        let mut roots = Vec::new();
        for (sub, repo) in [("Source", "unreal"), ("Plugins", "unreal_plugin"), ("Shaders", "shader")] {
            let p = git_root.join(sub);
            if p.is_dir() {
                roots.push(ScanRoot {
                    path: p,
                    repo: repo.into(),
                    exts: ue_exts.clone(),
                    rel_base: git_root.clone(),
                    prefix: String::new(),
                    include_unity_meta: false,
                });
            }
        }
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

    // Godot detection: project.godot in root, game/, godot3d/, godot/, client/
    for sub in ["", "game", "godot3d", "godot", "client"] {
        let godot_dir = if sub.is_empty() {
            git_root.clone()
        } else {
            git_root.join(sub)
        };
        if godot_dir.join("project.godot").is_file() {
            let mut roots = vec![ScanRoot {
                path: godot_dir.clone(),
                repo: "godot".into(),
                exts: ext_set(&[".gd", ".gdshader", ".gdshaderinc", ".tscn", ".js", ".py"]),
                rel_base: godot_dir.clone(),
                prefix: String::new(),
                include_unity_meta: false,
            }];
            let native_dir = git_root.join("native");
            if native_dir.is_dir() {
                roots.push(ScanRoot {
                    path: native_dir,
                    repo: "native".into(),
                    exts: ext_set(&[".c", ".h", ".cpp", ".hpp"]),
                    rel_base: git_root.clone(),
                    prefix: String::new(),
                    include_unity_meta: false,
                });
            }
            let crates_dir = git_root.join("crates");
            if crates_dir.is_dir() {
                roots.push(ScanRoot {
                    path: crates_dir,
                    repo: "rust".into(),
                    exts: ext_set(&[".rs"]),
                    rel_base: git_root.clone(),
                    prefix: String::new(),
                    include_unity_meta: false,
                });
            }
            if name == "SichWorld" {
                let server_src = git_root.parent().map(|p| p.join("SichWorldServer/src"));
                if let Some(ss) = server_src.filter(|p| p.is_dir()) {
                    let sroot = ss.parent().unwrap().to_path_buf();
                    roots.push(ScanRoot {
                        path: ss,
                        repo: "rust".into(),
                        exts: ext_set(&[".rs"]),
                        rel_base: sroot,
                        prefix: "server:".into(),
                        include_unity_meta: false,
                    });
                }
                let war_js = git_root.join("website/war/js");
                if war_js.is_dir() {
                    roots.push(ScanRoot {
                        path: war_js,
                        repo: "web".into(),
                        exts: ext_set(&[".js", ".mjs", ".ts"]),
                        rel_base: git_root.clone(),
                        prefix: String::new(),
                        include_unity_meta: false,
                    });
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
