//! Server-side error fingerprinting for `kind=bug` envelopes.
//!
//! Clients may set `bug.fingerprint` themselves. When they don't, ingest
//! works one out here so `/v1/issues` can group exceptions the way Sentry
//! does. This runs after `scrub_envelope`. Scrubbed text is more stable,
//! because secrets have already been replaced with `[REDACTED:*]` markers.
//!
//! How it works: take a message (the envelope name, or else its string body)
//! and the top stack frames, and normalize both:
//! - lowercase everything;
//! - replace id-looking tokens and path segments (like bundler build hashes)
//!   with `<id>`;
//! - drop URL origins but keep the path;
//! - rewrite V8 `at fn (loc)` frames into the JSC/Gecko `fn@loc` shape;
//! - strip line:col suffixes and hex addresses.
//!
//! Then hash with SHA-256 and keep the first 16 hex chars. Two crashes that
//! only differ by request ids, pointers, line numbers, deploy hashes or the
//! visitor's browser end up as one issue.
//!
//! KEEP IN SYNC: the console computes the same fingerprint for envelopes that
//! were stored before ingest did this. Keep this module in sync with
//! services/s10-console/lib/issue-grouping.ts. The two test suites mirror each
//! other, so if one side drifts its tests will show it.

use s10_schema::envelope::{SignalEnvelope, SignalKind};
use sha2::{Digest, Sha256};

/// How many stack frames participate in the fingerprint. Top frames identify
/// the failure site; deeper frames vary with call paths and would split
/// groups that belong together.
const FRAME_COUNT: usize = 5;

/// Ensure a bug envelope carries a fingerprint, deriving one when absent.
/// No-op for non-bug envelopes and for bugs whose emitter already set one.
pub fn ensure_fingerprint(env: &mut SignalEnvelope) {
    if env.kind != SignalKind::Bug {
        return;
    }
    let already = env
        .bug
        .as_ref()
        .and_then(|b| b.fingerprint.as_deref())
        .is_some_and(|f| !f.is_empty());
    if already {
        return;
    }

    let message = env
        .name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| match env.body.as_ref() {
            Some(serde_json::Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
            _ => None,
        })
        .unwrap_or_else(|| "(no message)".to_string());
    let stack = env.bug.as_ref().and_then(|b| b.stack.as_deref());

    let fp = compute_fingerprint(&message, stack);
    let bug = env.bug.get_or_insert_with(Default::default);
    bug.fingerprint = Some(fp);
}

/// A stack line that locates code in either browser dialect: V8's
/// `at fn (url:line:col)` or JSC/Gecko's `fn@url:line:col`.
fn is_frame_like(line: &str) -> bool {
    line.starts_with("at ") || line.contains('@')
}

/// Canonicalize a V8 frame to the `fn@loc` shape so one crash hashes
/// identically whether the visitor's browser spoke V8 or JSC/Gecko.
/// Non-V8 lines pass through.
fn canonical_frame(line: &str) -> String {
    let Some(rest) = line.strip_prefix("at ") else {
        return line.to_string();
    };
    let rest = rest.trim();
    if let Some(stripped) = rest.strip_suffix(')') {
        if let Some(i) = stripped.rfind(" (") {
            return format!("{}@{}", &stripped[..i], &stripped[i + 2..]);
        }
    }
    format!("@{rest}")
}

/// Pure fingerprint computation — unit-testable without an envelope.
pub fn compute_fingerprint(message: &str, stack: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(normalize_line(message));
    hasher.update(b"\n");
    if let Some(stack) = stack {
        let lines: Vec<&str> = stack
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        // V8 stacks start with an `Error: <message>` line that JSC/Gecko
        // stacks don't have. Only hash lines that look like frames so both
        // give the same result. If no line looks like a frame (a made-up
        // stack), keep them all instead of hashing an empty stack.
        let frames: Vec<&str> = lines.iter().copied().filter(|l| is_frame_like(l)).collect();
        let chosen = if frames.is_empty() { &lines } else { &frames };
        for frame in chosen.iter().take(FRAME_COUNT) {
            hasher.update(normalize_line(&canonical_frame(frame)));
            hasher.update(b"\n");
        }
    }
    hex::encode(hasher.finalize())[..16].to_string()
}

/// Normalize one message or stack-frame line: lowercase, `0x…` addresses →
/// `<addr>`, identifier-looking tokens → `<id>`, and every remaining digit
/// run masked to `#` (which also collapses `file.js:120:9` ↔ `file.js:999:1`
/// without caring about surrounding punctuation).
fn normalize_line(line: &str) -> String {
    line.to_lowercase()
        .split_whitespace()
        .map(normalize_token)
        .collect::<Vec<_>>()
        .join(" ")
}

fn normalize_token(tok: &str) -> String {
    if tok.starts_with("0x") && tok.len() > 4 {
        return "<addr>".to_string();
    }
    let trimmed = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    if looks_like_identifier(trimmed) {
        return "<id>".to_string();
    }
    // The same frame can come from `https://site.com/x.js` or
    // `https://www.site.com/x.js`, depending on which host the visitor used.
    // Only the path matters, so drop `scheme://host` and keep the path.
    let stripped = strip_origins(tok);
    if stripped.is_empty() {
        return "<url>".to_string();
    }
    mask_digit_runs(&mask_id_segments(&stripped))
}

/// Drop `scheme://host` anywhere in the token, keeping the path:
/// `e@https://www.site.com/x.js:1:2` → `e@/x.js:1:2`.
fn strip_origins(tok: &str) -> String {
    fn origin_start(s: &str) -> Option<usize> {
        match (s.find("http://"), s.find("https://")) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
    let mut out = String::with_capacity(tok.len());
    let mut rest = tok;
    while let Some(start) = origin_start(rest) {
        out.push_str(&rest[..start]);
        let after_scheme = if rest[start..].starts_with("https://") {
            &rest[start + 8..]
        } else {
            &rest[start + 7..]
        };
        rest = match after_scheme.find('/') {
            Some(slash) => &after_scheme[slash..],
            None => "",
        };
    }
    out.push_str(rest);
    out
}

/// Mask identifier-looking segments (runs of `[a-z0-9_~-]`) inside a token.
/// Browser stack frames arrive as one token with no spaces
/// (`e@https://…/chunks/42mjphmh9am0s.js:31:470`). So id-looking segments like
/// bundler build hashes or ulids in paths slip past the whole-token check
/// above, and each deploy would get its own issue. `~` counts as part of a
/// segment because Turbopack chunk names use it (`5qu3i9nd~pz.js`).
fn mask_id_segments(tok: &str) -> String {
    fn flush(out: &mut String, seg: &mut String) {
        if looks_like_id_segment(seg) {
            out.push_str("<id>");
        } else {
            out.push_str(seg);
        }
        seg.clear();
    }
    let mut out = String::with_capacity(tok.len());
    let mut seg = String::new();
    for c in tok.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '~' | '-') {
            seg.push(c);
        } else {
            flush(&mut out, &mut seg);
            out.push(c);
        }
    }
    flush(&mut out, &mut seg);
    out
}

/// Like `looks_like_identifier`, but for path segments. There's no all-digits
/// rule here: digit runs already become `#`. Turning `:120:` into `<id>` while
/// `:9` stays `#` would split frames in the same file that only differ by line
/// number. The mixed letters-and-digits rule kicks in at 8 chars instead of 12,
/// because bundler chunk hashes (`5qu3i9nd~pz`, `8by5c-0y~_j`) are shorter than
/// the ids the whole-token rule targets. A path segment that long with digits
/// in it is almost never a real word.
fn looks_like_id_segment(seg: &str) -> bool {
    let digits = seg.chars().filter(|c| c.is_ascii_digit()).count();
    if digits == seg.len() {
        return false;
    }
    if seg.len() == 36
        && seg.split('-').count() == 5
        && seg.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
    {
        return true;
    }
    if seg.len() >= 16 && seg.chars().all(|c| c.is_ascii_hexdigit()) {
        return true;
    }
    if seg.len() == 26 && digits > 0 && seg.chars().all(|c| c.is_ascii_alphanumeric()) {
        return true;
    }
    if seg.len() >= 8
        && digits > 0
        && seg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '~' | '-'))
    {
        return true;
    }
    false
}

/// Replace each run of ascii digits with a single `#`.
fn mask_digit_runs(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_digits = false;
    for c in s.chars() {
        if c.is_ascii_digit() {
            if !in_digits {
                out.push('#');
                in_digits = true;
            }
        } else {
            in_digits = false;
            out.push(c);
        }
    }
    out
}

/// Guess whether a word in a message or frame is an id: numbers, uuids, long
/// hex, ulids, or long mixed tokens. Same rules rbac uses for route segments.
fn looks_like_identifier(tok: &str) -> bool {
    if tok.len() < 2 {
        return false;
    }
    let digits = tok.chars().filter(|c| c.is_ascii_digit()).count();
    if digits == tok.len() {
        return true;
    }
    if tok.len() == 36
        && tok.split('-').count() == 5
        && tok.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
    {
        return true;
    }
    if tok.len() >= 16 && tok.chars().all(|c| c.is_ascii_hexdigit()) {
        return true;
    }
    if tok.len() == 26 && digits > 0 && tok.chars().all(|c| c.is_ascii_alphanumeric()) {
        return true;
    }
    if tok.len() >= 12
        && digits > 0
        && tok
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_crash_with_different_ids_collapses() {
        let a = compute_fingerprint(
            "TypeError: cannot read user 12345",
            Some("at loadUser (app.js:120:9)\nat main (app.js:30:1)"),
        );
        let b = compute_fingerprint(
            "TypeError: cannot read user 99999",
            Some("at loadUser (app.js:999:1)\nat main (app.js:31:7)"),
        );
        assert_eq!(a, b);
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn different_messages_differ() {
        let a = compute_fingerprint("TypeError: x is undefined", None);
        let b = compute_fingerprint("ReferenceError: y is not defined", None);
        assert_ne!(a, b);
    }

    #[test]
    fn hex_addresses_and_uuids_normalize() {
        let a = compute_fingerprint(
            "panic at 0xdeadbeef for 550e8400-e29b-41d4-a716-446655440000",
            None,
        );
        let b = compute_fingerprint(
            "panic at 0xcafebabe for 123e4567-e89b-12d3-a456-426614174000",
            None,
        );
        assert_eq!(a, b);
    }

    #[test]
    fn bundler_hashes_and_hosts_collapse_across_deploys() {
        // Safari-style frames are one whitespace token: the per-deploy chunk
        // hash and the www/bare-host variance must not split the issue.
        let a = compute_fingerprint(
            "Resource failed to load: script https://www.clarity.ms/tag/vx6vutcs1m",
            Some(
                "e@https://www.jdetle.com/_next/static/chunks/42mjphmh9am0s.js:31:470\n\
                 r@https://www.jdetle.com/_next/static/chunks/1igqn2ngw3ukl.js:7:5342",
            ),
        );
        let b = compute_fingerprint(
            "Resource failed to load: script https://www.clarity.ms/tag/vx6vutcs1m",
            Some(
                "e@https://jdetle.com/_next/static/chunks/0vdp2qkr-5heu.js:31:470\n\
                 r@https://jdetle.com/_next/static/chunks/3wws3yg9s16nw.js:7:5342",
            ),
        );
        assert_eq!(a, b);
    }

    #[test]
    fn v8_and_jsc_stack_dialects_collapse() {
        // Chrome: `Error: <message>` preamble + `at fn (loc)` frames.
        let v8 = compute_fingerprint(
            "Resource failed to load: script https://www.googletagmanager.com/gtag/js?id=G-ABC123",
            Some(
                "Error: Resource failed to load: script https://www.googletagmanager.com/gtag/js?id=G-ABC123\n\
                 at e (https://jdetle.com/_next/static/chunks/42mjphmh9am0s.js:31:470)\n\
                 at r (https://jdetle.com/_next/static/chunks/1igqn2ngw3ukl.js:7:5342)",
            ),
        );
        // Safari/Firefox: bare `fn@loc` frames, no preamble.
        let jsc = compute_fingerprint(
            "Resource failed to load: script https://www.googletagmanager.com/gtag/js?id=G-ABC123",
            Some(
                "e@https://www.jdetle.com/_next/static/chunks/0vdp2qkr-5heu.js:31:470\n\
                 r@https://www.jdetle.com/_next/static/chunks/3wws3yg9s16nw.js:7:5342",
            ),
        );
        assert_eq!(v8, jsc);
    }

    #[test]
    fn frameless_synthetic_stacks_still_participate() {
        let a = compute_fingerprint(
            "s10 canary — startup probe",
            Some("s10 canary — startup probe"),
        );
        let b = compute_fingerprint("s10 canary — startup probe", None);
        assert_ne!(a, b);
    }

    #[test]
    fn pinned_cross_language_vectors_match_console_port() {
        // Mirrored verbatim in services/s10-console/lib/issue-grouping.test.ts.
        // The canary value is also what older ingest stored in live envelopes,
        // so it checks we still match the old algorithm for inputs the newer
        // rules don't change. If either value breaks on either side, the two
        // implementations have drifted and console grouping will stop
        // matching server grouping.
        assert_eq!(
            compute_fingerprint(
                "s10 canary — startup probe",
                Some("s10 canary — startup probe")
            ),
            "e60be9f605a28537"
        );
        let msg =
            "Resource failed to load: script https://www.googletagmanager.com/gtag/js?id=G-ABC123";
        let v8 = format!(
            "Error: {msg}\n\
             at e (https://jdetle.com/_next/static/chunks/42mjphmh9am0s.js:31:470)\n\
             at r (https://jdetle.com/_next/static/chunks/1igqn2ngw3ukl.js:7:5342)"
        );
        assert_eq!(compute_fingerprint(msg, Some(&v8)), "285ee80bdaf21634");
    }

    #[test]
    fn url_origins_drop_and_id_segments_mask() {
        assert_eq!(
            normalize_line("e@https://www.jdetle.com/_next/static/chunks/42mjphmh9am0s.js:31:470"),
            "e@/_next/static/chunks/<id>.js:#:#"
        );
        // A bare origin with no path still leaves a marker.
        assert_eq!(
            normalize_line("ping https://example.com failed"),
            "ping <url> failed"
        );
    }

    #[test]
    fn only_top_frames_participate() {
        let head =
            "at a (x.rs:1:1)\nat b (x.rs:2:2)\nat c (x.rs:3:3)\nat d (x.rs:4:4)\nat e (x.rs:5:5)";
        let a = compute_fingerprint("boom", Some(&format!("{head}\nat tail1 (y.rs:9:9)")));
        let b = compute_fingerprint("boom", Some(&format!("{head}\nat tail2 (z.rs:8:8)")));
        assert_eq!(a, b);
    }

    #[test]
    fn ensure_respects_emitter_fingerprint_and_fills_missing() {
        let mut with_fp: SignalEnvelope = serde_json::from_value(serde_json::json!({
            "schema_version": "s10/2",
            "signal_id": "01HZX3V9K8TESTTESTTESTTEST",
            "occurred_at": "2026-01-01T00:00:00Z",
            "kind": "bug",
            "name": "boom",
            "bug": { "fingerprint": "custom-group" }
        }))
        .unwrap();
        ensure_fingerprint(&mut with_fp);
        assert_eq!(
            with_fp.bug.as_ref().unwrap().fingerprint.as_deref(),
            Some("custom-group")
        );

        let mut without: SignalEnvelope = serde_json::from_value(serde_json::json!({
            "schema_version": "s10/2",
            "signal_id": "01HZX3V9K8TESTTESTTESTTEST",
            "occurred_at": "2026-01-01T00:00:00Z",
            "kind": "bug",
            "name": "boom",
            "bug": { "stack": "at a (x.rs:1:1)" }
        }))
        .unwrap();
        ensure_fingerprint(&mut without);
        let fp = without.bug.as_ref().unwrap().fingerprint.clone().unwrap();
        assert_eq!(fp.len(), 16);

        // Non-bug envelopes are untouched.
        let mut event: SignalEnvelope = serde_json::from_value(serde_json::json!({
            "schema_version": "s10/2",
            "signal_id": "01HZX3V9K8TESTTESTTESTTEST",
            "occurred_at": "2026-01-01T00:00:00Z",
            "kind": "event",
            "name": "boom"
        }))
        .unwrap();
        ensure_fingerprint(&mut event);
        assert!(event.bug.is_none());
    }
}
