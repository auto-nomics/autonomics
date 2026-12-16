//! Arguments for `autonomics config` — read and change the unified
//! configuration database (`<state_dir>/config.db`).

use std::path::PathBuf;

use clap::{Args, Subcommand, ValueEnum};

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub action: Option<ConfigAction>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Toml,
    Json,
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    /// Print the effective configuration (secrets redacted). The default
    /// action when none is given.
    Show {
        /// Output format.
        #[arg(long, value_enum, default_value_t = Format::Toml)]
        format: Format,
        /// Also print where each value came from (default / db / env).
        #[arg(long)]
        with_sources: bool,
    },
    /// Print one effective value, e.g. `runtime.http.proxy_url`.
    Get {
        /// Dotted key: `<namespace>.<field>`.
        key: String,
    },
    /// Store one value, e.g. `runtime.tectonic.offline true`.
    Set {
        /// Dotted key: `<namespace>.<field>`.
        key: String,
        /// The value: text, `true`/`false`, or a whole number.
        value: String,
    },
    /// Forget a stored value so the environment or the default applies.
    Unset {
        /// Dotted key: `<namespace>.<field>`.
        key: String,
    },
    /// Write the persisted configuration to a file or stdout.
    Export {
        /// Output format.
        #[arg(long, value_enum, default_value_t = Format::Toml)]
        format: Format,
        /// Write here instead of stdout.
        #[arg(long, short)]
        output: Option<PathBuf>,
        /// Include secrets in plaintext (the output is unsafe to share).
        #[arg(long)]
        include_secrets: bool,
    },
    /// Read a previously exported file into the configuration database.
    Import {
        /// The file to read (`-` for stdin).
        file: PathBuf,
        /// Input format; inferred from the file extension when omitted.
        #[arg(long, value_enum)]
        format: Option<Format>,
        /// Drop stored values the file does not mention.
        #[arg(long)]
        replace: bool,
        /// Keep values the file does not mention (the default).
        #[arg(long)]
        merge: bool,
    },
}
