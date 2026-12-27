//! Shared services that do not require a display or load GTK.
pub mod cli;
pub mod cli_legacy;
pub mod code_graph;
pub mod control;
pub mod control_journal;
pub mod control_output;
pub mod harness_record;
mod mcp_operations;
mod mcp_client_tools;
pub mod mcp_settings;
pub mod platform;
pub mod plugins;
pub mod preload;
pub mod session_id;
pub mod session_task;
pub mod terminal_text;

// Command families of the structured CLI, dispatched from `cli`.
mod cli_admin;
mod cli_application;
mod cli_attach;
mod cli_connection;
mod cli_telegram;
mod cli_extended;
mod cli_files;
mod cli_launch;
mod cli_launch_flow;
mod cli_local;
mod cli_peer;
mod cli_preferences;
mod cli_viewport;
mod cli_workspace;
