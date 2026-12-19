//! Independent ACP (Agent Client Protocol v1) subsystem for Autonomics ARE.
//!
//! Manages all external ACP harnesses (37 built-in presets +
//! live Official ACP Registry import), independent Turso persistence (`acp.db`),
//! full-duplex stdio JSON-RPC sessions, `authenticate` handshake, per-harness
//! wire permission-mode sync, interactive Decision Gates, live config/mode/model
//! switching, and local HTTP MCP injection.

pub mod adapter_version;
pub mod client;
mod deployment;
pub mod dialect;
pub mod error;
pub mod freehand;
pub mod handoff;
pub mod instructions;
pub mod jsonc;
pub mod manager;
pub mod mcp;
pub mod presets;
pub mod protocol;
mod question;
pub mod registry;
pub mod runners;
pub mod skills;
pub mod storage;
pub mod types;
pub mod usage;
pub mod vendor_native;
pub mod version;
pub mod workspace;

pub use error::{AcpError, Result};
pub use manager::{AcpManager, McpEndpointConfig, TrackedTurn};
pub use storage::AcpStorage;
pub use types::*;
pub use workspace::git::{
    GitChangedFile, GitCommitStats, GitDiffSide, GitDiffSummary, GitHistory, GitHistoryCommit,
    GitHistoryRef, GitInfo,
};
pub use workspace::git_ops::{
    ChangeAction, CheckoutInput, CommitAfter, CommitInput, CreateBranchInput, CreateTagInput,
    DeleteRefInput, FetchInput, GitBranch, GitCommitDetail, GitCommitFile, GitRefs, GitRemote,
    GitStashEntry, GitTag, GitTagsMode, ProgressAction, PullInput, PushInput, StashInput,
};
pub use workspace::{
    CreateWorkspaceInput, CreateWorktreeInput, DataPoolMountInfo, DataPoolMountStatus,
    DeleteWorkspaceOptions, MountAccess, MountSource, ProducedOutput, UpdateWorkspaceInput,
    Workspace, WorkspaceKind, WorkspaceMount, WorkspaceOutput,
};
