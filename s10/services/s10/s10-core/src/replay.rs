//! Restore trusted, post-scrub native WAL records without generating another WAL.
use crate::{RawEnvelopeRow, RawStore};
use s10_schema::envelope::SignalEnvelope;
use std::collections::HashMap;
use std::io::BufRead;

pub fn authorize(tenant: &str, key: &str, keys: &HashMap<String, String>) -> anyhow::Result<()> {
    anyhow::ensure!(
        !key.is_empty()
            && !tenant.is_empty()
            && crate::auth::tenant_for_key(key, keys) == Some(tenant)
            && keys.values().filter(|v| v.as_str() == key).count() == 1,
        "expected one matching tenant credential"
    );
    Ok(())
}

#[derive(Debug, Default, serde::Serialize)]
pub struct Report {
    pub verified: usize,
    pub rejected: usize,
    pub unsupported: usize,
}

pub async fn restore(
    store: &dyn RawStore,
    tenant: &str,
    mut reader: impl BufRead,
) -> anyhow::Result<Report> {
    use std::io::Read;
    let mut report = Report::default();
    let mut line = Vec::new();
    let mut number = 0;
    const LIMIT: u64 = 16 * 1024 * 1024;
    loop {
        line.clear();
        if reader.by_ref().take(LIMIT).read_until(b'\n', &mut line)? == 0 {
            break;
        }
        number += 1;
        if !line.ends_with(b"\n") {
            if line.len() as u64 == LIMIT {
                // Drain the remainder without allocating a second unbounded line.
                while !line.ends_with(b"\n") {
                    line.clear();
                    if reader.by_ref().take(LIMIT).read_until(b'\n', &mut line)? == 0 {
                        break;
                    }
                }
            }
            eprintln!("line {number}: incomplete or oversized record");
            report.rejected += 1;
            continue;
        }
        let Ok(env) = serde_json::from_slice::<SignalEnvelope>(&line) else {
            eprintln!("line {number}: malformed or unsupported format");
            report.unsupported += 1;
            continue;
        };
        if env.tenant_id.as_deref() != Some(tenant)
            || env.schema_version != "s10/2"
            || env.ingested_at.is_none()
        {
            eprintln!("line {number}: wrong tenant or missing server metadata");
            report.rejected += 1;
            continue;
        }
        let mut row = RawEnvelopeRow::from_envelope(tenant, &env, String::from_utf8(line.clone())?);
        row.ingested_at_ms = env.ingested_at.unwrap().timestamp_millis();
        store.insert_raw(&row).await?;
        // ON CONFLICT can suppress a write on a different source ID. Verify
        // both the primary key and content before counting a record as restored.
        let mut stored = store.get_envelope(Some(tenant), &row.signal_id).await?;
        let mut expected: serde_json::Value = serde_json::from_slice(&line)?;
        // A retry receives a new server timestamp. Keep the first receipt
        // and require every other field to match, including occurred_at.
        if let Some(actual) = &mut stored {
            if actual["ingested_at"].is_string() {
                expected["ingested_at"] = actual["ingested_at"].clone();
            }
        }
        if stored == Some(expected) {
            report.verified += 1;
        } else {
            report.rejected += 1;
            eprintln!("line {number}: missing or conflicting stored record");
        }
    }
    Ok(report)
}

#[test]
fn credential_must_have_one_owner() {
    let keys = [
        ("a".to_string(), "shared".to_string()),
        ("b".to_string(), "shared".to_string()),
    ]
    .into();
    assert!(authorize("a", "shared", &keys).is_err());
    assert!(authorize("b", "shared", &keys).is_err());
}
