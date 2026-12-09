use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const MAX_EVENT_NAME_LEN: usize = 128;
const MAX_PROPERTY_KEY_LEN: usize = 64;
const MAX_PROPERTY_VALUE_LEN: usize = 8192;
const MAX_PROPERTIES_COUNT: usize = 64;
const MAX_URL_LEN: usize = 2048;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    #[serde(default = "Uuid::new_v4")]
    pub event_id: Uuid,
    #[serde(default = "Utc::now")]
    pub timestamp: DateTime<Utc>,
    pub event_name: String,

    #[serde(default)]
    pub distinct_id: Option<String>,
    #[serde(default)]
    pub anonymous_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,

    /// Logical project/sub-tenant within a tenant (optional).
    #[serde(default)]
    pub project_id: Option<String>,

    #[serde(default = "default_env")]
    pub environment: String,

    #[serde(default)]
    pub device_type: Option<String>,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub browser: Option<String>,
    #[serde(default)]
    pub screen_width: Option<u16>,
    #[serde(default)]
    pub screen_height: Option<u16>,

    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub city: Option<String>,

    #[serde(default)]
    pub current_url: Option<String>,
    #[serde(default)]
    pub pathname: Option<String>,
    #[serde(default)]
    pub referrer: Option<String>,
    #[serde(default)]
    pub utm_source: Option<String>,
    #[serde(default)]
    pub utm_medium: Option<String>,
    #[serde(default)]
    pub utm_campaign: Option<String>,

    #[serde(default)]
    pub properties: Option<serde_json::Value>,

    #[serde(default)]
    pub page_load_ms: Option<u32>,
    #[serde(default)]
    pub ttfb_ms: Option<u32>,
    #[serde(default)]
    pub fcp_ms: Option<u32>,
    #[serde(default)]
    pub lcp_ms: Option<u32>,
    #[serde(default)]
    pub cls: Option<f32>,
    #[serde(default)]
    pub inp_ms: Option<u32>,
}

fn default_env() -> String {
    "production".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventBatch {
    pub events: Vec<Event>,
}

#[derive(Debug, thiserror::Error)]
pub enum ValidationError {
    #[error("event_name is required")]
    MissingEventName,
    #[error("event_name exceeds {MAX_EVENT_NAME_LEN} chars")]
    EventNameTooLong,
    #[error("must provide distinct_id or anonymous_id")]
    MissingIdentity,
    #[error("url exceeds {MAX_URL_LEN} chars")]
    UrlTooLong,
    #[error("too many properties (max {MAX_PROPERTIES_COUNT})")]
    TooManyProperties,
    #[error("property key '{0}' exceeds {MAX_PROPERTY_KEY_LEN} chars")]
    PropertyKeyTooLong(String),
    #[error("property value for '{0}' exceeds {MAX_PROPERTY_VALUE_LEN} chars")]
    PropertyValueTooLong(String),
}

impl Event {
    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.event_name.is_empty() {
            return Err(ValidationError::MissingEventName);
        }
        if self.event_name.len() > MAX_EVENT_NAME_LEN {
            return Err(ValidationError::EventNameTooLong);
        }
        if self.distinct_id.is_none() && self.anonymous_id.is_none() {
            return Err(ValidationError::MissingIdentity);
        }
        if let Some(ref url) = self.current_url {
            if url.len() > MAX_URL_LEN {
                return Err(ValidationError::UrlTooLong);
            }
        }
        if let Some(serde_json::Value::Object(ref map)) = self.properties {
            if map.len() > MAX_PROPERTIES_COUNT {
                return Err(ValidationError::TooManyProperties);
            }
            for (k, v) in map {
                if k.len() > MAX_PROPERTY_KEY_LEN {
                    return Err(ValidationError::PropertyKeyTooLong(k.clone()));
                }
                if let serde_json::Value::String(ref s) = v {
                    if s.len() > MAX_PROPERTY_VALUE_LEN {
                        return Err(ValidationError::PropertyValueTooLong(k.clone()));
                    }
                }
            }
        }
        Ok(())
    }
}
