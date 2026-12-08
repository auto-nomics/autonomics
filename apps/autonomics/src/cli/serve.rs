//! `autonomics serve` — start the resident backend gateway daemon.
//!
//! - `autonomics serve` — spawn the daemon detached (own session, stdio
//!   closed), wait until it is ready, print its status, and return;
//!   the daemon keeps running after the CLI exits;
//! - `autonomics serve status` / `autonomics serve stop` /
//!   `autonomics serve restart` — inspect, gracefully stop, or restart
//!   the daemon.
//!
//! Logs always live under the state dir (`logs/autonomics-gateway.log`);
//! there is no foreground mode. While starting up, the daemon mirrors
//! its INFO-level log to stderr, which the launcher captures and prints
//! back when startup fails — so a dead daemon explains itself instead
//! of just reporting an exit code.

use clap::Subcommand;

#[derive(Debug, clap::Args)]
pub struct ServeArgs {
    #[command(subcommand)]
    pub action: Option<ServeAction>,
}

#[derive(Debug, Subcommand)]
pub enum ServeAction {
    /// Print the running daemon's status (pid, uptime, agent count).
    Status,
    /// Gracefully stop the running daemon (SIGTERM) and wait for exit.
    Stop,
    /// Gracefully stop the running daemon (if any) and start a fresh one.
    Restart,
}
