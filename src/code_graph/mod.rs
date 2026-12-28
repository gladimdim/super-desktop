//! Native Rust multi-language Code Graph engine, SQLite FTS5 store, MCP stdio server,
//! harness wiring, and per-session / per-project token-savings telemetry.

pub mod cli;
pub mod db;
pub mod extractors;
pub mod mcp;
pub mod queries;
pub mod redact;
pub mod settings;
pub mod telemetry;
pub mod workspaces;

pub use settings::CodeGraphSettings;
pub use telemetry::{
    AnalyticsSnapshot, BadgeColor, DailyPoint, HarnessRate, HarnessStats, PeriodProjectStats,
    ProjectStats, SessionBadgeState, ToolStats,
};

/// Human-readable list of supported languages shown in Settings and status output.
pub const SUPPORTED_LANGUAGES: &str =
    "Rust · GDScript/Godot (.gd, .tscn, .gdshader, .cs) · Unity C#/HLSL/ShaderLab/Prefab/Scene/Asmdef · \
     Unreal C++/UCLASS/UFUNCTION/USF/Build.cs · TypeScript/JavaScript · Vue/Svelte/Astro · HTML/CSS/SCSS · \
     Python · Go · Java · Kotlin · Scala · Swift · Dart · Zig · Elixir · PHP · Ruby · Lua · SQL · \
     Protobuf · GraphQL · Shell · Terraform · Dockerfile · QML · WGSL/GLSL · Markdown";
