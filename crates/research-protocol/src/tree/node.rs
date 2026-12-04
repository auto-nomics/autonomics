/// One question or analysis in a research plan. `node_id` is its durable
/// identity; the other fields describe it to the researcher.
#[derive(serde::Serialize, serde::Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct ResearchNode {
    pub node_id: uuid::Uuid,
    pub title: String,
    pub description: String,
}
