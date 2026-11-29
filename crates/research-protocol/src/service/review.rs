//! Outcomes of reviewing a run's outputs.

#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewDecision {
    Approved,
    Returned,
    Rejected,
}
