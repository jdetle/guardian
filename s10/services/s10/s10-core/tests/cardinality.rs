#[cfg(test)]
mod tests {
    use s10_core::cardinality::CardinalityGuard;

    #[test]
    fn test_under_cap() {
        let guard = CardinalityGuard::new();
        for i in 0..10 {
            let key = format!("key_{}", i);
            assert!(guard
                .check_and_record("t1", "event", "my_event", &[key.as_str()])
                .is_ok());
        }
    }

    #[test]
    fn test_over_cap() {
        let guard = CardinalityGuard::new();
        for i in 0..501 {
            let k = format!("k{}", i);
            let _ = guard.check_and_record("t1", "metric", "http_duration", &[k.as_str()]);
        }
        let result = guard.check_and_record("t1", "metric", "http_duration", &["k502"]);
        assert!(result.is_err(), "should reject over cap");
    }
}
