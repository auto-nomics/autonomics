//! Runtime-side prompt wiring.
//!
//! The unified prompt assembler lives in `agentik_core::prompt`; this module
//! re-exports it so existing `runtime::config::` paths keep working.

pub use agentik_core::prompt::{
    default_system_prompt, system_prompt, system_prompt as build_system_prompt,
    system_prompt_with_acp,
};
