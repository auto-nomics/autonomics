//! Arguments for the interactive TUI subcommand.

use clap::Args;

#[derive(Debug, Args)]
pub struct TuiArgs {
    /// Configuration lives in the unified configuration database; see
    /// `autonomics config`. There is no configuration file to pass.

    /// Disable output capture: tracing logs and panics are written to stderr
    /// in addition to the log file. Use this for debugging startup failures.
    #[arg(long)]
    pub nocapture: bool,
}
