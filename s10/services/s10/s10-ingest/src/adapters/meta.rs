//! Meta Marketing API Insights pull adapter.
//! Emits kind=metric envelopes for ad spend/impressions/conversions.

use chrono::Utc;
use s10_schema::envelope::{AttrValue, MetricInfo, MetricKind, SignalEnvelope, SignalKind};
use s10_schema::ulid::Ulid;
use std::collections::HashMap;

pub struct MetaInsightsRow {
    pub campaign_id: String,
    pub ad_set_id: String,
    pub ad_id: String,
    pub date_start: String,
    pub impressions: f64,
    pub reach: f64,
    pub spend: f64,
    pub clicks: f64,
}

pub fn row_to_envelope(row: &MetaInsightsRow, tenant_id: &str) -> SignalEnvelope {
    let mut attributes = HashMap::new();
    attributes.insert(
        "meta.campaign_id".to_string(),
        AttrValue::Str(row.campaign_id.clone()),
    );
    attributes.insert(
        "meta.ad_set_id".to_string(),
        AttrValue::Str(row.ad_set_id.clone()),
    );
    attributes.insert("meta.ad_id".to_string(), AttrValue::Str(row.ad_id.clone()));

    let mut measurements = HashMap::new();
    measurements.insert("meta.impressions".to_string(), row.impressions);
    measurements.insert("meta.reach".to_string(), row.reach);
    measurements.insert("meta.spend_usd".to_string(), row.spend);
    measurements.insert("meta.clicks".to_string(), row.clicks);

    let occurred_at = chrono::NaiveDate::parse_from_str(&row.date_start, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|dt| dt.and_utc())
        .unwrap_or_else(Utc::now);

    let mut env = SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id: Ulid::generate(),
        occurred_at,
        kind: SignalKind::Metric,
        ingested_at: None,
        tenant_id: None,
        source: "meta".to_string(),
        // One row per ad per day. The puller re-fetches recent days on every
        // run, so without a stable id each run added another copy and spend
        // sums grew with every run. Note: today's row keeps the first value we
        // saw (insert does nothing on conflict) until a later fix upserts.
        source_event_id: Some(format!("{}:{}", row.ad_id, row.date_start)),
        received_via: "pull".to_string(),
        consent: None,
        resource: None,
        identity: None,
        context: None,
        trace_context: None,
        name: Some("meta.ad_insights".to_string()),
        category: None,
        severity: None,
        body: None,
        attributes,
        measurements,
        metric: Some(MetricInfo {
            metric_type: MetricKind::Gauge,
            unit: Some("count".to_string()),
            data_points: vec![],
        }),
        span: None,
        log: None,
        bug: None,
    };
    env.inject_server_fields(tenant_id);
    env
}

/// Parse Meta Insights API JSON response into envelopes.
pub fn parse_insights_response(json: &str, tenant_id: &str) -> Vec<SignalEnvelope> {
    let v: serde_json::Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => return vec![],
    };

    let data = match v["data"].as_array() {
        Some(d) => d,
        None => return vec![],
    };

    data.iter()
        .filter_map(|row| {
            Some(row_to_envelope(
                &MetaInsightsRow {
                    campaign_id: row["campaign_id"].as_str()?.to_string(),
                    ad_set_id: row["adset_id"].as_str().unwrap_or("").to_string(),
                    ad_id: row["ad_id"].as_str().unwrap_or("").to_string(),
                    date_start: row["date_start"].as_str()?.to_string(),
                    impressions: row["impressions"]
                        .as_str()
                        .unwrap_or("0")
                        .parse()
                        .unwrap_or(0.0),
                    reach: row["reach"].as_str().unwrap_or("0").parse().unwrap_or(0.0),
                    spend: row["spend"].as_str().unwrap_or("0").parse().unwrap_or(0.0),
                    clicks: row["clicks"].as_str().unwrap_or("0").parse().unwrap_or(0.0),
                },
                tenant_id,
            ))
        })
        .collect()
}
