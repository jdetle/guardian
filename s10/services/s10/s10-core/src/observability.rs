//! Shared Sentry + tracing initialization for the s10 binaries.
//!
//! Wiring (binary `main.rs`), kept alive for the whole process:
//! ```ignore
//! let _telemetry = s10_core::observability::init("s10-ingest", true);
//! ```
//!
//! Sentry is enabled only when `SENTRY_DSN` is set; otherwise this is plain
//! tracing and the rest of the SDK is a no-op (the normal local-dev path).

use std::sync::Arc;

use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, EnvFilter, Layer};

use crate::log_scrub::ScrubbingMakeWriter;

/// Guard returned by [`init`]. Bind it for the lifetime of `main` — dropping it
/// flushes any buffered Sentry events.
#[must_use = "bind the telemetry guard for the whole of main(); dropping it flushes Sentry"]
pub struct TelemetryGuard {
    _sentry: Option<sentry::ClientInitGuard>,
}

/// Initialize tracing and (when `SENTRY_DSN` is set) Sentry for an s10 binary.
///
/// `service_name` is the binary name, e.g. `"s10-ingest"`; it sets the tracing
/// crate log directive and the Sentry `service` tag. `scrub_logs` routes the
/// fmt layer through the PII-scrubbing writer (s10-ingest sets this).
///
/// Call once, as early as possible in `main`.
pub fn init(service_name: &str, scrub_logs: bool) -> TelemetryGuard {
    let sentry = init_sentry(service_name);

    let crate_directive = format!("{}=info", service_name.replace('-', "_"));
    let filter = EnvFilter::from_default_env()
        .add_directive(
            crate_directive
                .parse()
                .expect("static crate log directive is valid"),
        )
        .add_directive(
            "tower_http=info"
                .parse()
                .expect("static log directive is valid"),
        );

    let fmt_layer = if scrub_logs {
        fmt::layer()
            .json()
            .with_writer(ScrubbingMakeWriter::stdout())
            .boxed()
    } else {
        fmt::layer().json().boxed()
    };

    tracing_subscriber::registry()
        .with(filter)
        .with(fmt_layer)
        .with(sentry::integrations::tracing::layer())
        .init();

    TelemetryGuard { _sentry: sentry }
}

/// Build a Sentry client from the environment. Returns `None` (Sentry off)
/// when `SENTRY_DSN` is unset or empty.
fn init_sentry(service_name: &str) -> Option<sentry::ClientInitGuard> {
    let dsn = std::env::var("SENTRY_DSN").ok().filter(|d| !d.is_empty())?;

    let environment = std::env::var("ENVIRONMENT").unwrap_or_else(|_| "production".to_string());
    let traces_sample_rate = std::env::var("SENTRY_TRACES_SAMPLE_RATE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.1);
    let release = std::env::var("SENTRY_RELEASE")
        .ok()
        .filter(|r| !r.is_empty())
        .map(std::borrow::Cow::Owned)
        .or_else(|| sentry::release_name!());

    let guard = sentry::init((
        dsn,
        sentry::ClientOptions {
            release,
            environment: Some(environment.into()),
            traces_sample_rate,
            attach_stacktrace: true,
            send_default_pii: false,
            before_send: Some(Arc::new(|mut event| {
                scrub_event(&mut event);
                Some(event)
            })),
            ..Default::default()
        },
    ));

    sentry::configure_scope(|scope| scope.set_tag("service", service_name));

    Some(guard)
}

/// Run the s10 PII scrubber over the free-text fields of an outgoing event so
/// an accidentally-logged secret never reaches Sentry.
fn scrub_event(event: &mut sentry::protocol::Event<'static>) {
    if let Some(message) = event.message.take() {
        event.message = Some(crate::scrub::scrub(&message));
    }
    for exception in &mut event.exception.values {
        if let Some(value) = exception.value.take() {
            exception.value = Some(crate::scrub::scrub(&value));
        }
    }
    for breadcrumb in &mut event.breadcrumbs.values {
        if let Some(message) = breadcrumb.message.take() {
            breadcrumb.message = Some(crate::scrub::scrub(&message));
        }
    }
}
