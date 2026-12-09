use s10_core::scrub::scrub;

#[test]
fn scrubs_auth_header() {
    let input = "Authorization: Bearer supersecrettoken123";
    let out = scrub(input);
    assert!(
        !out.contains("supersecrettoken123"),
        "token should be redacted"
    );
    assert!(out.contains("REDACTED"), "should contain REDACTED marker");
}

#[test]
fn scrubs_email() {
    let input = "user@example.com triggered the error";
    let out = scrub(input);
    assert!(
        !out.contains("user@example.com"),
        "email should be scrubbed"
    );
}

#[test]
fn passthrough_clean_string() {
    let input = "NullPointerException at line 42";
    let out = scrub(input);
    assert_eq!(out, input, "clean string should be unchanged");
}
