//! Pulled sources re-fetch overlapping windows on every run. Each adapter
//! must give a stable `source_event_id`, or every run stores another copy.

use s10_ingest::adapters::{meta, mixpanel};

#[test]
fn meta_rows_have_a_stable_id_per_ad_per_day() {
    let row = |spend| meta::MetaInsightsRow {
        campaign_id: "c".into(),
        ad_set_id: "s".into(),
        ad_id: "ad1".into(),
        date_start: "2026-10-01".into(),
        impressions: 1.0,
        reach: 1.0,
        spend,
        clicks: 0.0,
    };
    let first = meta::row_to_envelope(&row(1.0), "t");
    let second = meta::row_to_envelope(&row(2.0), "t");
    assert_eq!(first.source_event_id.as_deref(), Some("ad1:2026-10-01"));
    assert_eq!(first.source_event_id, second.source_event_id);
    assert_ne!(first.signal_id, second.signal_id);
}

#[test]
fn mixpanel_events_use_insert_id() {
    let line = r#"{"event":"signup","properties":{"time":1760000000,"distinct_id":"u1","$insert_id":"abc123"}}"#;
    let env = mixpanel::parse_line(line, "t").unwrap();
    assert_eq!(env.source_event_id.as_deref(), Some("abc123"));

    let no_id = r#"{"event":"signup","properties":{"time":1760000000}}"#;
    assert_eq!(
        mixpanel::parse_line(no_id, "t").unwrap().source_event_id,
        None
    );
}
