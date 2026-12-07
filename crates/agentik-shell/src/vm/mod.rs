//! QuickJS runtime, execution budgets, console output, and async host calls.

pub mod error;
mod json;
mod shell;

pub use error::{Error, Result};
pub use shell::{AsyncHostFn, Limits, Outcome, Shell};
