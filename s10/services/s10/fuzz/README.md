# s10 fuzzing

Coverage-guided fuzz targets (libFuzzer via `cargo-fuzz`) for the code that
reads bytes we don't control.

| Target | What it feeds |
|---|---|
| `sentry_envelope` | raw bodies into the Sentry envelope parser, then scrub + fingerprint |
| `envelope_json` | one `/v2/envelopes` line through the ingest pipeline; must round-trip |
| `scrub_and_fingerprint` | free text into the scrubber (must be idempotent), route fuzzer, fingerprint, ULID parser |
| `vendor_lines` | PostHog / Mixpanel / GA4 export lines |

Run one (needs a nightly toolchain):

```bash
cargo install cargo-fuzz
cd services/s10/fuzz
cargo +nightly fuzz run sentry_envelope -- -max_total_time=60
```

A crash leaves its input in `artifacts/<target>/`. Turn it into a normal unit
test next to the code it broke, then fix the code.

The cheaper, always-on version of this is the `proptest` suites in
`*/tests/properties.rs`, which run with plain `cargo test`.
