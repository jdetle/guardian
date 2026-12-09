use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IdentifyPayload {
    pub anonymous_id: String,
    pub distinct_id: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub traits: Option<serde_json::Value>,
}
