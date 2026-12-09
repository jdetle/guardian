//! tracing MakeWriter wrapper that scrubs PII from every log line.
//!
//! `scrub::scrub` cleans envelope payloads. This module runs the same rules
//! over our own log output, so anything logged by mistake (a token in a debug
//! line, a full Authorization header in an error) is redacted before it
//! leaves the process.
//!
//! Wiring (binary main.rs):
//! ```ignore
//! use s10_core::log_scrub::ScrubbingMakeWriter;
//! tracing_subscriber::fmt()
//!     .with_writer(ScrubbingMakeWriter::stdout())
//!     .json()
//!     .init();
//! ```

use std::io::{self, Write};

use tracing_subscriber::fmt::MakeWriter;

/// MakeWriter that wraps stdout (or any other writer) and scrubs every
/// write through `crate::scrub::scrub` before forwarding.
#[derive(Clone, Copy, Default)]
pub struct ScrubbingMakeWriter;

impl ScrubbingMakeWriter {
    pub fn stdout() -> Self {
        Self
    }
}

impl<'a> MakeWriter<'a> for ScrubbingMakeWriter {
    type Writer = ScrubbingWriter<io::Stdout>;
    fn make_writer(&'a self) -> Self::Writer {
        ScrubbingWriter::new(io::stdout())
    }
}

pub struct ScrubbingWriter<W: Write> {
    inner: W,
}

impl<W: Write> ScrubbingWriter<W> {
    pub fn new(inner: W) -> Self {
        Self { inner }
    }
}

impl<W: Write> Write for ScrubbingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // Log lines are almost always valid UTF-8 (the JSON layer always is).
        // If a buffer isn't, write it as-is rather than dropping it.
        match std::str::from_utf8(buf) {
            Ok(s) => {
                let scrubbed = crate::scrub::scrub(s);
                self.inner.write_all(scrubbed.as_bytes())?;
                Ok(buf.len())
            }
            Err(_) => self.inner.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_secret_token_in_log_line() {
        let buf = std::io::Cursor::new(Vec::<u8>::new());
        let mut w = ScrubbingWriter::new(buf);
        let line = r#"{"level":"info","msg":"got Authorization: Bearer abcdef123456789012345="}"#;
        w.write_all(line.as_bytes()).unwrap();
        let out = String::from_utf8(w.inner.into_inner()).unwrap();
        assert!(
            out.contains("[REDACTED:auth_header]"),
            "no redaction: {out}"
        );
        assert!(
            !out.contains("abcdef123456789012345"),
            "secret leaked: {out}"
        );
    }

    #[test]
    fn passes_clean_log_line_through() {
        let buf = std::io::Cursor::new(Vec::<u8>::new());
        let mut w = ScrubbingWriter::new(buf);
        let line = r#"{"level":"info","msg":"ingest 202"}"#;
        w.write_all(line.as_bytes()).unwrap();
        let out = String::from_utf8(w.inner.into_inner()).unwrap();
        assert_eq!(out, line);
    }
}
