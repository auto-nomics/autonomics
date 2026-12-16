//! CLI argument definitions for `autonomics`.
//!
//! Kept separate from command implementations so subcommand behavior can be
//! changed without touching clap metadata.
//!
//! Layout mirrors `commands/`: each subcommand's clap types live in a sibling
//! module here (`cli/tui.rs`, `cli/bib.rs`, …), paired with its implementation
//! module (`commands/tui.rs`, `commands/bib.rs`, …). Adding a subcommand means
//! adding one module on each side.
//!
//! All argument types are re-exported at this module's root so importers can
//! keep using flat paths like `tui::cli::{Command, TuiArgs}`.

mod bib;
mod config;
mod mcp;
mod run;
mod serve;
mod tui;

use clap::{Parser, Subcommand};

pub use bib::{
    BibAction, BibArgs, ExportArgs, InfoArgs, ListArgs, ReextractArgs, RequestsArgs, UploadArgs,
};
pub use config::{ConfigAction, ConfigArgs, Format};
pub use mcp::{McpAction, McpArgs, McpConnectArgs, McpStdioBridgeArgs};
pub use run::RunArgs;
pub use serve::{ServeAction, ServeArgs};
pub use tui::TuiArgs;

#[derive(Debug, Parser)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Launch the interactive TUI (requires a running daemon — see
    /// `autonomics serve`).
    Tui(TuiArgs),

    /// Bibliography management — upload full-text PDFs, list pending requests.
    Bib(BibArgs),

    /// Headless mode
    Run(RunArgs),

    /// Run the resident backend gateway daemon (agents keep running
    /// after frontends disconnect). See `status` / `stop` / `restart`
    /// actions.
    Serve(ServeArgs),

    /// Read and change the unified configuration
    /// (`<state_dir>/config.db`): show, get, set, unset, export, import.
    Config(ConfigArgs),

    /// MCP stdio bridge subcommands (`connect` and `stdio-bridge`) used by
    /// external ACP harnesses.
    Mcp(McpArgs),
}

#[cfg(test)]
#[path = "cli_tests.rs"]
mod cli_tests;
