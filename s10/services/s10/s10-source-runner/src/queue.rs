//! Drains an Azure Storage Queue.
//!
//! Reads up to `batch` messages. Each one is an Event Grid event; for
//! BlobCreated we take `data.url` and run the handler on it. If that works we
//! delete the message. If it fails, the message shows up again after
//! `visibility_secs` and gets retried.
//!
//! Auth is managed identity, scope `https://storage.azure.com/`. API version
//! `2020-04-08` is the same one the blob download uses.

use std::future::Future;

const STORAGE_API_VERSION: &str = "2020-04-08";

/// After this many failed tries a message is dropped (with an error log)
/// instead of coming back every visibility timeout forever.
const MAX_ATTEMPTS: u32 = 5;

#[derive(Debug)]
pub(crate) struct QueueMessage {
    message_id: String,
    pop_receipt: String,
    message_text: String,
    /// How many times the queue has handed this message out, including now.
    dequeue_count: u32,
}

#[derive(serde::Deserialize, Debug)]
struct EventGridEvent {
    /// Event Grid schema calls it `eventType`; CloudEvents calls it `type`.
    /// (Careful: reading it as `event_type` never matches, and every
    /// BlobCreated event then gets deleted as "not blob-created".)
    #[serde(default, rename = "eventType", alias = "type")]
    event_type: Option<String>,
    #[serde(default)]
    data: serde_json::Value,
}

/// What to do with one queue message.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// A blob was created at this URL: ingest it.
    Ingest(String),
    /// Some other event type: nothing to do, delete it.
    Skip(Option<String>),
}

/// Decide what a queue message asks for. Messages written by Event Grid are
/// base64; plain JSON is accepted too.
pub(crate) fn classify(message_text: &str) -> anyhow::Result<Action> {
    let decoded =
        base64_decode_lenient(message_text).unwrap_or_else(|| message_text.as_bytes().to_vec());
    let event: EventGridEvent =
        serde_json::from_slice(&decoded).map_err(|e| anyhow::anyhow!("event JSON parse: {e}"))?;
    if event.event_type.as_deref() != Some("Microsoft.Storage.BlobCreated") {
        return Ok(Action::Skip(event.event_type));
    }
    let url = event
        .data
        .get("url")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("BlobCreated event missing data.url"))?;
    Ok(Action::Ingest(url.to_string()))
}

/// Drain up to `batch` messages from the queue, calling `handler` per blob URL.
/// Returns the number of successfully processed messages.
pub async fn drain<F, Fut>(
    account: &str,
    queue: &str,
    batch: usize,
    visibility_secs: u32,
    handler: F,
) -> anyhow::Result<usize>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
{
    let token = crate::get_managed_identity_token("https://storage.azure.com/").await?;
    let client = reqwest::Client::new();

    let url = format!(
        "https://{}.queue.core.windows.net/{}/messages?numofmessages={}&visibilitytimeout={}",
        account,
        queue,
        batch.min(32),
        visibility_secs
    );
    let resp = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", token))
        .header("x-ms-version", STORAGE_API_VERSION)
        .header("x-ms-date", chrono_rfc1123())
        .send()
        .await?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("queue GET failed: {} {}", status, body);
    }

    let xml = resp.text().await?;
    let messages = parse_queue_xml(&xml);
    tracing::info!(count = messages.len(), queue = %queue, "fetched messages");

    let mut ok = 0usize;
    for msg in messages {
        match process_message(account, queue, &msg, &client, &token, &handler).await {
            Ok(()) => ok += 1,
            Err(e) => {
                tracing::warn!(message_id=%msg.message_id, error=%e, "message processing failed; will retry on visibility timeout");
            }
        }
    }
    Ok(ok)
}

async fn process_message<F, Fut>(
    account: &str,
    queue: &str,
    msg: &QueueMessage,
    client: &reqwest::Client,
    token: &str,
    handler: &F,
) -> anyhow::Result<()>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = anyhow::Result<()>>,
{
    let result = match classify(&msg.message_text) {
        Ok(Action::Skip(typ)) => {
            tracing::info!(typ = ?typ, "skipping non-blob-created event");
            Ok(())
        }
        Ok(Action::Ingest(url)) => handler(url).await,
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => delete_message(account, queue, msg, client, token).await,
        Err(e) if msg.dequeue_count >= MAX_ATTEMPTS => {
            tracing::error!(
                message_id = %msg.message_id,
                attempts = msg.dequeue_count,
                error = %e,
                text = %msg.message_text,
                "giving up on queue message"
            );
            delete_message(account, queue, msg, client, token).await
        }
        Err(e) => Err(e),
    }
}

async fn delete_message(
    account: &str,
    queue: &str,
    msg: &QueueMessage,
    client: &reqwest::Client,
    token: &str,
) -> anyhow::Result<()> {
    let url = format!(
        "https://{}.queue.core.windows.net/{}/messages/{}?popreceipt={}",
        account,
        queue,
        msg.message_id,
        urlencode(&msg.pop_receipt)
    );
    let resp = client
        .delete(&url)
        .header("Authorization", format!("Bearer {}", token))
        .header("x-ms-version", STORAGE_API_VERSION)
        .header("x-ms-date", chrono_rfc1123())
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("queue DELETE failed: {} {}", status, body);
    }
    Ok(())
}

fn chrono_rfc1123() -> String {
    chrono::Utc::now()
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string()
}

/// Tiny XML reader for the Storage Queue list-messages response. It only
/// pulls out MessageId, PopReceipt and MessageText, which saves us an XML
/// crate dependency.
pub(crate) fn parse_queue_xml(xml: &str) -> Vec<QueueMessage> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<QueueMessage>") {
        rest = &rest[start + "<QueueMessage>".len()..];
        let end = match rest.find("</QueueMessage>") {
            Some(i) => i,
            None => break,
        };
        let block = &rest[..end];
        rest = &rest[end + "</QueueMessage>".len()..];
        let id = extract_tag(block, "MessageId");
        let pop = extract_tag(block, "PopReceipt");
        let text = extract_tag(block, "MessageText");
        let dequeue_count = extract_tag(block, "DequeueCount")
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or(1);
        if let (Some(id), Some(pop), Some(text)) = (id, pop, text) {
            out.push(QueueMessage {
                message_id: id,
                pop_receipt: pop,
                message_text: text,
                dequeue_count,
            });
        }
    }
    out
}

fn extract_tag(s: &str, tag: &str) -> Option<String> {
    let open = format!("<{}>", tag);
    let close = format!("</{}>", tag);
    let start = s.find(&open)? + open.len();
    let end = s[start..].find(&close)?;
    Some(s[start..start + end].to_string())
}

fn base64_decode_lenient(s: &str) -> Option<Vec<u8>> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    STANDARD.decode(s.trim()).ok()
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{:02X}", b),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_queue_xml() {
        let xml = r#"<?xml version="1.0"?>
<QueueMessagesList>
  <QueueMessage>
    <MessageId>m1</MessageId>
    <PopReceipt>pop1</PopReceipt>
    <MessageText>aGVsbG8=</MessageText>
  </QueueMessage>
  <QueueMessage>
    <MessageId>m2</MessageId>
    <PopReceipt>pop2/with/slashes</PopReceipt>
    <MessageText>{"plain":true}</MessageText>
  </QueueMessage>
</QueueMessagesList>"#;
        let msgs = parse_queue_xml(xml);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].message_id, "m1");
        assert_eq!(msgs[1].pop_receipt, "pop2/with/slashes");
    }

    fn b64(s: &str) -> String {
        use base64::{engine::general_purpose::STANDARD, Engine};
        STANDARD.encode(s)
    }

    #[test]
    fn real_event_grid_blob_created_is_ingested() {
        // Shape Event Grid writes to a Storage Queue (base64'd).
        let event = r#"{"topic":"/subscriptions/x","subject":"/blobServices/default/containers/s10-sources-inbound/blobs/posthog/1/a.jsonl","eventType":"Microsoft.Storage.BlobCreated","id":"1","data":{"api":"PutBlob","url":"https://acct.blob.core.windows.net/s10-sources-inbound/posthog/1/a.jsonl"},"dataVersion":"","metadataVersion":"1","eventTime":"2026-10-07T00:00:00Z"}"#;
        assert_eq!(
            classify(&b64(event)).unwrap(),
            Action::Ingest(
                "https://acct.blob.core.windows.net/s10-sources-inbound/posthog/1/a.jsonl".into()
            )
        );
    }

    #[test]
    fn cloud_events_blob_created_is_ingested() {
        let event = r#"{"specversion":"1.0","type":"Microsoft.Storage.BlobCreated","source":"x","id":"1","data":{"url":"https://a/b"}}"#;
        assert_eq!(
            classify(event).unwrap(),
            Action::Ingest("https://a/b".into())
        );
    }

    #[test]
    fn other_events_are_skipped_and_garbage_is_an_error() {
        let deleted =
            r#"{"eventType":"Microsoft.Storage.BlobDeleted","data":{"url":"https://a/b"}}"#;
        assert_eq!(
            classify(deleted).unwrap(),
            Action::Skip(Some("Microsoft.Storage.BlobDeleted".into()))
        );
        assert!(classify("not json at all").is_err());
        assert!(classify(r#"{"eventType":"Microsoft.Storage.BlobCreated","data":{}}"#).is_err());
    }

    #[test]
    fn dequeue_count_is_read_and_defaults_to_one() {
        let xml = "<QueueMessage><MessageId>m</MessageId><PopReceipt>p</PopReceipt>\
                   <DequeueCount>7</DequeueCount><MessageText>t</MessageText></QueueMessage>\
                   <QueueMessage><MessageId>n</MessageId><PopReceipt>p</PopReceipt>\
                   <MessageText>t</MessageText></QueueMessage>";
        let msgs = parse_queue_xml(xml);
        assert_eq!(msgs[0].dequeue_count, 7);
        assert_eq!(msgs[1].dequeue_count, 1);
    }

    #[test]
    fn urlencode_handles_slash() {
        assert_eq!(urlencode("a/b"), "a%2Fb");
    }
}
