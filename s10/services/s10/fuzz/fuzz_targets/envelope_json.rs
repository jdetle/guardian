//! One `/v2/envelopes` line: parse, then run the same steps ingest does.
//! Anything that parses must survive the pipeline and round-trip.
#![no_main]
use libfuzzer_sys::fuzz_target;
use s10_schema::envelope::SignalEnvelope;

fuzz_target!(|data: &[u8]| {
    let Ok(mut env) = serde_json::from_slice::<SignalEnvelope>(data) else {
        return;
    };
    env.inject_server_fields("t");
    let _ = s10_schema::consent::allows(&env);
    s10_core::scrub::scrub_envelope(&mut env);
    s10_core::fingerprint::ensure_fingerprint(&mut env);
    let json = serde_json::to_string(&env).expect("serialize");
    serde_json::from_str::<SignalEnvelope>(&json).expect("what we write must read back");
});
