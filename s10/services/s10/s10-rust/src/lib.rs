pub mod client;
pub mod layer;

pub use client::S10Client;
pub use layer::S10Layer;

// Re-export schema types for convenience
pub use s10_schema::envelope::{BugInfo, SignalEnvelope, SignalKind, SpanInfo};
pub use s10_schema::ulid::Ulid;

/// Macro: send an event envelope.
/// Usage: `s10::event!("event_name")` or `s10::event!("name", {"key" => "val"})`
#[macro_export]
macro_rules! event {
    ($name:expr) => {
        $crate::EnvelopeBuilder::new($crate::SignalKind::Event)
            .name($name)
    };
    ($name:expr, { $($key:expr => $val:expr),* $(,)? }) => {{
        let mut builder = $crate::EnvelopeBuilder::new($crate::SignalKind::Event)
            .name($name);
        $(
            builder = builder.attr($key, serde_json::json!($val));
        )*
        builder
    }};
}

/// Macro: send a bug envelope.
/// Usage: `s10::bug!(err)` where err: impl std::error::Error
#[macro_export]
macro_rules! bug {
    ($err:expr) => {
        $crate::EnvelopeBuilder::new($crate::SignalKind::Bug)
            .name(format!("{}", $err))
            .bug_stack(format!("{:?}", $err))
    };
}

/// Macro: instrument an async block as a span envelope.
/// Usage: `s10::span!("op_name", client, async { ... }).await`
#[macro_export]
macro_rules! span {
    ($name:expr, $client:expr, $body:expr) => {
        async {
            use std::time::SystemTime;
            let start = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;
            let result = $body.await;
            let end = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;
            let builder = $crate::EnvelopeBuilder::new($crate::SignalKind::Span)
                .name($name)
                .span_times(start, end);
            builder.send(&$client).await;
            result
        }
    };
}

pub use builder::EnvelopeBuilder;
pub mod builder;

pub mod task;
