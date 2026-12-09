//! S10Client — async HTTP client that batches envelopes to s10-ingest.
//!
//! Fire-and-forget: `send_envelope` puts the envelope on a queue that a
//! background task drains. The task sends a batch when it has `batch_size`
//! envelopes or `flush_interval` has passed, whichever comes first. Errors are
//! logged, never returned to the caller.
//!
//! The queue holds at most `DEFAULT_QUEUE_CAPACITY` envelopes. If ingest is
//! slow or down and the queue fills, new envelopes are dropped and counted
//! (see [`S10Client::dropped`]) rather than growing memory until the host app
//! runs out.
//!
//! `S10Client` must be constructed inside a Tokio runtime — `new`/`build`
//! spawn the background flush task.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use reqwest::Client as HttpClient;
use tokio::sync::{mpsc, oneshot};

use s10_schema::envelope::SignalEnvelope;

/// Default envelopes buffered before an eager flush.
pub const DEFAULT_BATCH_SIZE: usize = 32;
/// Default time-based flush cadence.
pub const DEFAULT_FLUSH_INTERVAL: Duration = Duration::from_secs(2);
/// Most envelopes waiting to be sent before new ones are dropped.
pub const DEFAULT_QUEUE_CAPACITY: usize = 10_000;
/// Give up on one batch POST after this long, so a hung connection can't
/// stall the sender forever.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// `tokio::time::interval` panics on zero, so this is the shortest we allow.
const MIN_FLUSH_INTERVAL: Duration = Duration::from_millis(10);

enum Msg {
    Envelope(Box<SignalEnvelope>),
    Flush(oneshot::Sender<()>),
}

/// Cheap-to-clone handle to the background batching task.
#[derive(Clone)]
pub struct S10Client {
    tx: mpsc::Sender<Msg>,
    dropped: Arc<AtomicU64>,
}

impl S10Client {
    /// Create a client with default batching (`DEFAULT_BATCH_SIZE`,
    /// `DEFAULT_FLUSH_INTERVAL`). Must be called within a Tokio runtime.
    pub fn new(ingest_url: impl Into<String>, key: impl Into<String>) -> Self {
        Self::builder(ingest_url, key).build()
    }

    /// Start configuring a client with a non-default batch size or cadence.
    pub fn builder(ingest_url: impl Into<String>, key: impl Into<String>) -> S10ClientBuilder {
        S10ClientBuilder {
            ingest_url: ingest_url.into(),
            key: key.into(),
            batch_size: DEFAULT_BATCH_SIZE,
            flush_interval: DEFAULT_FLUSH_INTERVAL,
            queue_capacity: DEFAULT_QUEUE_CAPACITY,
        }
    }

    /// Queue an envelope. Returns straight away; the POST happens later on
    /// the background task. Never blocks: if the queue is full the envelope
    /// is dropped and counted.
    pub async fn send_envelope(&self, envelope: &SignalEnvelope) {
        if self
            .tx
            .try_send(Msg::Envelope(Box::new(envelope.clone())))
            .is_err()
            && self.dropped.fetch_add(1, Ordering::Relaxed) == 0
        {
            tracing::warn!("s10-rust: send queue full or closed; dropping envelopes");
        }
    }

    /// How many envelopes were dropped because the queue was full.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Send everything queued so far and wait for the POST to finish.
    /// Never errors: a failed send is logged, not returned.
    pub async fn flush(&self) {
        let (ack, done) = oneshot::channel();
        if self.tx.send(Msg::Flush(ack)).await.is_err() {
            return;
        }
        let _ = done.await;
    }
}

/// Builder for [`S10Client`] — set `batch_size` / `flush_interval` then `build`.
pub struct S10ClientBuilder {
    ingest_url: String,
    key: String,
    batch_size: usize,
    flush_interval: Duration,
    queue_capacity: usize,
}

impl S10ClientBuilder {
    /// Envelopes buffered before an eager flush. A value of 0 is treated as 1.
    pub fn batch_size(mut self, batch_size: usize) -> Self {
        self.batch_size = batch_size.max(1);
        self
    }

    /// How often a partly-full batch is sent. Values under 10ms are raised
    /// to 10ms (zero used to panic the background task).
    pub fn flush_interval(mut self, flush_interval: Duration) -> Self {
        self.flush_interval = flush_interval.max(MIN_FLUSH_INTERVAL);
        self
    }

    /// Most envelopes waiting to be sent before new ones are dropped.
    /// A value of 0 is treated as 1.
    pub fn queue_capacity(mut self, capacity: usize) -> Self {
        self.queue_capacity = capacity.max(1);
        self
    }

    /// Spawn the background flush task and return the client handle.
    pub fn build(self) -> S10Client {
        let (tx, rx) = mpsc::channel::<Msg>(self.queue_capacity);
        let url = format!("{}/v2/envelopes", self.ingest_url.trim_end_matches('/'));
        tokio::spawn(worker(
            rx,
            url,
            self.key,
            self.batch_size,
            self.flush_interval,
        ));
        S10Client {
            tx,
            dropped: Arc::new(AtomicU64::new(0)),
        }
    }
}

/// Background task: accumulates envelopes and flushes them in batches.
async fn worker(
    mut rx: mpsc::Receiver<Msg>,
    url: String,
    key: String,
    batch_size: usize,
    flush_interval: Duration,
) {
    let http = HttpClient::builder()
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(CONNECT_TIMEOUT)
        .build()
        .unwrap_or_default();
    let mut buf: Vec<SignalEnvelope> = Vec::new();
    let mut ticker = tokio::time::interval(flush_interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            msg = rx.recv() => match msg {
                Some(Msg::Envelope(env)) => {
                    buf.push(*env);
                    if buf.len() >= batch_size {
                        send_batch(&http, &url, &key, &mut buf).await;
                    }
                }
                Some(Msg::Flush(ack)) => {
                    send_batch(&http, &url, &key, &mut buf).await;
                    let _ = ack.send(());
                }
                None => {
                    // All client handles dropped — drain remaining and exit.
                    send_batch(&http, &url, &key, &mut buf).await;
                    break;
                }
            },
            _ = ticker.tick() => {
                send_batch(&http, &url, &key, &mut buf).await;
            }
        }
    }
}

/// POST the buffered envelopes as one NDJSON request. No-op when empty.
async fn send_batch(http: &HttpClient, url: &str, key: &str, buf: &mut Vec<SignalEnvelope>) {
    if buf.is_empty() {
        return;
    }
    let batch = std::mem::take(buf);

    let mut body = String::new();
    for envelope in &batch {
        match serde_json::to_string(envelope) {
            Ok(line) => {
                body.push_str(&line);
                body.push('\n');
            }
            Err(e) => tracing::warn!(error = %e, "s10-rust: skipping unserializable envelope"),
        }
    }
    if body.is_empty() {
        return;
    }

    let result = http
        .post(url)
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/x-ndjson")
        .body(body)
        .send()
        .await;

    match result {
        Ok(resp) if resp.status().is_success() => {
            // Ingest answers 202 even when it drops some lines (bad shape,
            // no consent, cardinality cap). Say so instead of staying silent.
            if let Ok(body) = resp.json::<serde_json::Value>().await {
                let rejected = body["rejected"].as_array().map_or(0, Vec::len);
                if rejected > 0 {
                    tracing::warn!(
                        rejected,
                        first = %body["rejected"][0],
                        "s10-rust: ingest rejected some envelopes"
                    );
                }
            }
        }
        Ok(resp) => tracing::warn!(
            status = resp.status().as_u16(),
            count = batch.len(),
            "s10-rust: ingest returned non-2xx (fire-and-forget, ignoring)"
        ),
        Err(e) => tracing::warn!(
            error = %e,
            count = batch.len(),
            "s10-rust: batch send failed (fire-and-forget, ignoring)"
        ),
    }
}
