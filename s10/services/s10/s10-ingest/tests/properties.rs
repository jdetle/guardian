//! Property tests for ingest's parsers of vendor payloads. These read bytes
//! straight off the internet, so they must never panic.

use proptest::prelude::*;
use s10_ingest::adapters::sentry::{parse_sentry_envelope, sentry_key_from_auth_header};
use s10_ingest::adapters::{mixpanel, posthog};

/// Byte strings that look roughly like a Sentry envelope.
fn sentry_like() -> impl Strategy<Value = Vec<u8>> {
    let item = (
        prop_oneof![
            Just("event".to_string()),
            Just("attachment".to_string()),
            Just("session".to_string()),
            "[a-z]{0,8}"
        ],
        proptest::option::of(0usize..400),
        prop_oneof![
            Just(r#"{"level":"error","message":"m"}"#.to_string()),
            any::<String>()
        ],
    )
        .prop_map(|(typ, len, payload)| match len {
            Some(n) => format!("{{\"type\":\"{typ}\",\"length\":{n}}}\n{payload}"),
            None => format!("{{\"type\":\"{typ}\"}}\n{payload}"),
        });
    prop_oneof![
        any::<Vec<u8>>(),
        proptest::collection::vec(item, 0..5).prop_map(|items| format!(
            "{{}}\n{}",
            items.join("\n")
        )
        .into_bytes()),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(3_000))]

    #[test]
    fn sentry_parser_never_panics(body in sentry_like()) {
        let (envs, _) = parse_sentry_envelope(&body, "t");
        for env in envs {
            prop_assert_eq!(env.tenant_id.as_deref(), Some("t"));
        }
    }

    #[test]
    fn sentry_auth_header_never_panics(h in any::<String>()) {
        let _ = sentry_key_from_auth_header(&h);
    }

    #[test]
    fn mixpanel_and_posthog_lines_never_panic(line in prop_oneof![
        any::<String>(),
        "\\{\"event\":\"[a-z]{0,5}\",\"properties\":\\{[ -~]{0,40}\\}\\}",
    ]) {
        let _ = mixpanel::parse_line(&line, "t");
        let _ = posthog::parse_ndjson(&line, "t");
    }
}
