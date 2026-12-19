//! Wire types shared by the local controller and standalone executor.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const PROTOCOL: u32 = 1;
pub const EXPECTED_BOOT: &str = "x-autonomics-boot";
pub const EXPECTED_EXECUTOR: &str = "x-autonomics-executor";

#[derive(Clone, Deserialize, Serialize)]
pub struct Identity {
    pub executor_id: Uuid,
    pub boot_id: Uuid,
    pub protocol: u32,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub root_path: PathBuf,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
pub struct JobRequest {
    pub workspace_id: String,
    pub argv: Vec<String>,
}
