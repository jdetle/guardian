//! Sentry envelope adapter.
//!
//! Parses the Sentry envelope format (NDJSON-like multipart) into `SignalEnvelope`.
//!
//! Format: an envelope header line, then any number of items. Each item is a
//! header line (`{"type":"event","length":N}`) followed by its payload. When
//! `length` is given the payload is exactly that many bytes and may contain
//! newlines; without it the payload runs to the end of the line.
//!
//! Only `event` items are turned into signals: `error`/`fatal` become `Bug`,
//! anything else becomes `Event`. Other item types (transactions, sessions,
//! attachments) are counted as skipped.
//!
//! Real SDKs disagree on field types (Python sends `timestamp` as an ISO
//! string, JS lets `user.id` be a number, `message` can be an object), so
//! those fields are read leniently instead of failing the whole event.

use std::collections::HashMap;

use chrono::Utc;
use serde::Deserialize;

use s10_schema::envelope::{
    AttrValue, BugInfo, SignalEnvelope, SignalIdentity, SignalKind, StackFrame,
};
use s10_schema::ulid::Ulid;

#[derive(Debug, Deserialize)]
pub struct SentryEnvelopeHeader {
    pub event_id: Option<String>,
    pub sent_at: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SentryItemHeader {
    #[serde(rename = "type")]
    pub item_type: String,
    #[serde(default)]
    pub length: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct SentryEvent {
    pub event_id: Option<String>,
    /// Unix seconds (float) or an RFC 3339 string, depending on the SDK.
    #[serde(default)]
    pub timestamp: serde_json::Value,
    pub level: Option<String>,
    /// A plain string, or `{"formatted": "...", "message": "..."}`.
    #[serde(default)]
    pub message: serde_json::Value,
    pub exception: Option<SentryException>,
    pub user: Option<SentryUser>,
    pub release: Option<String>,
    pub environment: Option<String>,
    pub platform: Option<String>,
    /// Custom grouping set by the app. `{{ default }}` means "use normal grouping".
    #[serde(default)]
    pub fingerprint: Option<Vec<String>>,
    /// A `{key: value}` map, or a list of `[key, value]` pairs.
    #[serde(default)]
    pub tags: serde_json::Value,
}

#[derive(Debug, Deserialize)]
pub struct SentryException {
    pub values: Option<Vec<SentryExceptionValue>>,
}

#[derive(Debug, Deserialize)]
pub struct SentryExceptionValue {
    #[serde(rename = "type")]
    pub exc_type: Option<String>,
    pub value: Option<String>,
    pub stacktrace: Option<SentryStacktrace>,
}

#[derive(Debug, Deserialize)]
pub struct SentryStacktrace {
    pub frames: Option<Vec<SentryFrame>>,
}

#[derive(Debug, Deserialize)]
pub struct SentryFrame {
    pub function: Option<String>,
    pub filename: Option<String>,
    pub abs_path: Option<String>,
    pub module: Option<String>,
    pub lineno: Option<u64>,
    pub colno: Option<u64>,
    pub in_app: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct SentryUser {
    /// A string or a number, depending on the SDK.
    #[serde(default)]
    pub id: serde_json::Value,
    pub email: Option<String>,
}

/// Parse a raw Sentry envelope body into `SignalEnvelope`s.
/// Returns `(envelopes, skipped_count)`.
pub fn parse_sentry_envelope(raw: &[u8], tenant_id: &str) -> (Vec<SignalEnvelope>, usize) {
    let mut envelopes = Vec::new();
    let mut skipped = 0usize;

    // Skip the envelope header line.
    let Some(mut rest) = split_line(raw).map(|(_, rest)| rest) else {
        return (envelopes, 0);
    };

    while !rest.is_empty() {
        let Some((header_line, after_header)) = split_line(rest) else {
            break;
        };
        if header_line.iter().all(u8::is_ascii_whitespace) {
            rest = after_header;
            continue;
        }
        let header: SentryItemHeader = match serde_json::from_slice(header_line) {
            Ok(h) => h,
            Err(_) => {
                // We can't know where this item ends, so stop here.
                skipped += 1;
                break;
            }
        };
        let (payload, after_payload) = match header.length {
            Some(len) if len <= after_header.len() => {
                let (payload, tail) = after_header.split_at(len);
                // A newline may follow a fixed-length payload.
                (payload, tail.strip_prefix(b"\n").unwrap_or(tail))
            }
            Some(_) => {
                skipped += 1;
                break;
            }
            None => split_line(after_header).unwrap_or((after_header, &[])),
        };
        rest = after_payload;

        if header.item_type != "event" {
            skipped += 1;
            continue;
        }
        match serde_json::from_slice::<SentryEvent>(payload) {
            Ok(event) => {
                let mut env = sentry_event_to_envelope(event);
                env.inject_server_fields(tenant_id);
                envelopes.push(env);
            }
            Err(_) => skipped += 1,
        }
    }

    (envelopes, skipped)
}

/// Split off the first line (without its `\n`). `None` when `buf` is empty.
fn split_line(buf: &[u8]) -> Option<(&[u8], &[u8])> {
    if buf.is_empty() {
        return None;
    }
    Some(match buf.iter().position(|&b| b == b'\n') {
        Some(i) => (&buf[..i], &buf[i + 1..]),
        None => (buf, &[]),
    })
}

/// Pull the sentry key out of an `X-Sentry-Auth: Sentry sentry_key=…, …` header.
pub fn sentry_key_from_auth_header(value: &str) -> Option<&str> {
    value
        .trim()
        .strip_prefix("Sentry")?
        .split(',')
        .find_map(|part| part.trim().strip_prefix("sentry_key="))
        .map(str::trim)
        .filter(|k| !k.is_empty())
}

fn value_as_string(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) if !s.is_empty() => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_timestamp(v: &serde_json::Value) -> Option<chrono::DateTime<Utc>> {
    match v {
        serde_json::Value::Number(n) => {
            let millis = (n.as_f64()? * 1000.0) as i64;
            chrono::DateTime::from_timestamp_millis(millis)
        }
        serde_json::Value::String(s) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|d| d.with_timezone(&Utc)),
        _ => None,
    }
}

fn message_text(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::Object(m) => m
            .get("formatted")
            .or_else(|| m.get("message"))
            .and_then(value_as_string),
        other => value_as_string(other),
    }
}

fn tag_pairs(v: &serde_json::Value) -> Vec<(String, String)> {
    match v {
        serde_json::Value::Object(m) => m
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), value_as_string(v)?)))
            .collect(),
        serde_json::Value::Array(items) => items
            .iter()
            .filter_map(|pair| {
                let pair = pair.as_array()?;
                Some((
                    value_as_string(pair.first()?)?,
                    value_as_string(pair.get(1)?)?,
                ))
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// Render frames like a browser stack (`fn@file:line:col`), crash site first,
/// so the shared fingerprinting groups them the same way.
fn render_frames(frames: &[SentryFrame]) -> String {
    frames
        .iter()
        .rev()
        .map(|f| {
            let func = f.function.as_deref().unwrap_or("?");
            let file = f
                .filename
                .as_deref()
                .or(f.abs_path.as_deref())
                .or(f.module.as_deref())
                .unwrap_or("?");
            format!(
                "{func}@{file}:{}:{}",
                f.lineno.unwrap_or(0),
                f.colno.unwrap_or(0)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The same frame with its fields kept apart, so a reader can find the file.
/// A module name is not a path, so it stays in the text only.
fn structured_frame(f: &SentryFrame) -> StackFrame {
    let number = |n: Option<u64>| n.and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
    StackFrame {
        path: f.filename.clone().or_else(|| f.abs_path.clone()),
        function: f.function.clone(),
        line: number(f.lineno),
        column: number(f.colno),
        in_app: f.in_app,
    }
}

/// The app's own grouping, if it set one. `["{{ default }}"]` (or anything
/// containing it) means "group normally", so we leave the fingerprint empty
/// and let `ensure_fingerprint` derive it from the message and stack.
fn custom_fingerprint(parts: Option<&[String]>) -> Option<String> {
    let parts = parts.filter(|p| !p.is_empty())?;
    if parts
        .iter()
        .any(|p| p.contains("{{ default }}") || p.contains("{{default}}"))
    {
        return None;
    }
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(parts.join("\n").as_bytes());
    Some(hex::encode(digest)[..16].to_string())
}

fn sentry_event_to_envelope(event: SentryEvent) -> SignalEnvelope {
    let is_error = event
        .level
        .as_deref()
        .is_some_and(|l| l == "error" || l == "fatal");
    let kind = if is_error {
        SignalKind::Bug
    } else {
        SignalKind::Event
    };

    let occurred_at = parse_timestamp(&event.timestamp).unwrap_or_else(Utc::now);
    let message = message_text(&event.message);
    let exceptions = event
        .exception
        .as_ref()
        .and_then(|e| e.values.as_deref())
        .unwrap_or_default();

    let name = exceptions
        .first()
        .and_then(|v| v.exc_type.clone())
        .or_else(|| message.clone())
        .unwrap_or_else(|| "sentry.event".to_string());

    let stack = (!exceptions.is_empty()).then(|| {
        exceptions
            .iter()
            .map(|v| {
                let frames = v
                    .stacktrace
                    .as_ref()
                    .and_then(|st| st.frames.as_deref())
                    .map(render_frames)
                    .unwrap_or_default();
                format!(
                    "{}: {}\n{frames}",
                    v.exc_type.as_deref().unwrap_or("Error"),
                    v.value.as_deref().unwrap_or("")
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    });

    let frames: Vec<StackFrame> = exceptions
        .iter()
        .filter_map(|v| v.stacktrace.as_ref()?.frames.as_deref())
        .flat_map(|frames| frames.iter().rev())
        .map(structured_frame)
        .collect();

    let distinct_id = event
        .user
        .as_ref()
        .and_then(|u| value_as_string(&u.id).or_else(|| u.email.clone()));

    let mut attributes: HashMap<String, AttrValue> = HashMap::new();
    for (key, value) in [
        ("sentry.release", &event.release),
        ("sentry.environment", &event.environment),
        ("sentry.platform", &event.platform),
    ] {
        if let Some(v) = value {
            attributes.insert(key.to_string(), AttrValue::Str(v.clone()));
        }
    }
    for (k, v) in tag_pairs(&event.tags) {
        attributes.insert(format!("sentry.tag.{k}"), AttrValue::Str(v));
    }

    // Sentry event ids are 32-char hex, not ULIDs, so we mint our own signal
    // id and keep theirs as `source_event_id` for dedup.
    let signal_id = Ulid::generate();

    SignalEnvelope {
        schema_version: s10_schema::envelope::SCHEMA_VERSION.to_string(),
        signal_id,
        occurred_at,
        kind,
        ingested_at: None,
        tenant_id: None,
        source: "sentry".to_string(),
        source_event_id: event.event_id.clone(),
        received_via: "webhook".to_string(),
        consent: None,
        resource: None,
        identity: distinct_id.map(|id| SignalIdentity {
            distinct_id: Some(id),
            anonymous_id: None,
            session_id: None,
            project_id: None,
        }),
        context: None,
        trace_context: None,
        name: Some(name),
        category: None,
        severity: event.level,
        body: message.map(serde_json::Value::String),
        attributes,
        measurements: HashMap::new(),
        metric: None,
        span: None,
        log: None,
        bug: Some(BugInfo {
            // Not the event id: that's unique per event, which made every
            // Sentry error its own issue. Left empty, ingest derives one from
            // the message and stack.
            fingerprint: custom_fingerprint(event.fingerprint.as_deref()),
            stack,
            frames,
            breadcrumbs: vec![],
            release: event.release,
        }),
    }
}
