//! Lifecycle of a registered plan.

use uuid::Uuid;

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub enum ProtocolEvent {
    /// A version of the plan was registered.
    Registered { version_id: Uuid },
}
