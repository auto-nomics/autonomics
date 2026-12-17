//! Account usage (quota) tracking for the external harnesses on this
//! machine (Orca `RateLimitMonitor` and its provider fetchers).
//!
//! [`monitor::AccountUsageMonitor`] reads each provider on a timer, after
//! a turn in that harness, and on request; [`types`] is what the GUI sees;
//! [`credentials`] holds the host-environment helpers the fetchers share.

pub mod credentials;
pub mod monitor;
pub mod providers;
pub mod types;

pub use monitor::AccountUsageMonitor;
pub use types::*;
