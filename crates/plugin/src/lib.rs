//! Kernel for manifest-based DAG container plugins: loading, compiling,
//! syncing and registering node families. Plugin development on top of it is
//! agent-driven (`plugin-rsi`).
//!

pub mod bundles;
pub mod compile;
pub mod error;
pub mod factory;
pub mod loader;
pub mod manager;
pub mod manifest;
pub mod node_definition;
#[cfg(test)]
mod remote_parameter_smoke;
pub mod slurm_runtime;
pub mod sync;
mod worker_software;
