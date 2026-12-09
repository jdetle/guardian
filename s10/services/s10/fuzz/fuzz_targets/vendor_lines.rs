//! Lines from vendor exports (PostHog, Mixpanel, GA4), which the source
//! runner reads from blobs and APIs we don't control.
#![no_main]
use libfuzzer_sys::fuzz_target;
use s10_ingest::adapters::{ga4, mixpanel, posthog};

fuzz_target!(|text: &str| {
    let _ = mixpanel::parse_line(text, "t");
    let _ = posthog::parse_ndjson(text, "t");
    let _ = ga4::parse_ndjson(text, "t");
});
