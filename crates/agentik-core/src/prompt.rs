//! System-prompt construction — the single home for prompt assembly.
//!
//! Layers:
//! - [`sections`]: the domain section constants and [`sections::system_prompt`],
//!   which assembles the unified agent prompt.
//! - [`system_prompt_builder`]: `SystemPromptBuilder`, the layered assembler
//!   (identity → extras → wiki → tool-use guidance) used by the agent
//!   loop each turn.
//! - [`compact`]: compaction prompts.

pub mod compact;
pub mod system_prompt_builder;

mod sections;

pub use sections::{default_system_prompt, system_prompt, system_prompt_with_acp};
