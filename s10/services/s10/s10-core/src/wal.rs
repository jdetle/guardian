//! Write-ahead log (WAL) writer.
//!
//! Every envelope is appended to an NDJSON file before it goes to Postgres.
//! Files live under `WAL_LOCAL_PATH` (default `/tmp/s10-wal`). In Azure that
//! directory is an Azure Files share mounted into the container.
//!
//! File layout: s10-wal/{tenant_id}/dt={YYYY-MM-DD}/hr={HH}/{pod}-{seq}.ndjson
//! A new file is started every 64 MiB or every hour.

use anyhow::Context;
use chrono::Utc;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

/// The file currently being written for one tenant.
struct Segment {
    path: PathBuf,
    file: tokio::fs::File,
    bytes_written: u64,
    opened_at: chrono::DateTime<Utc>,
}

/// Start a new file at 64 MiB or after 1h, whichever comes first.
const MAX_SEGMENT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SEGMENT_AGE_SECS: i64 = 3600;

#[derive(Clone)]
pub struct WalWriter {
    base_dir: PathBuf,
    /// Pod name (or hostname, or process id) used in file names.
    pod_id: String,
    segments: Arc<Mutex<HashMap<String, Segment>>>,
    seq: Arc<Mutex<u64>>,
    max_segment_bytes: u64,
    max_segment_age_secs: i64,
}

impl WalWriter {
    pub fn new(base_dir: impl Into<PathBuf>) -> Self {
        let host = std::env::var("POD_NAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .unwrap_or_else(|_| format!("pod-{}", std::process::id()));
        // A random suffix per writer. On some hosts (e.g. AWS Fargate) every
        // task can have the same hostname-less process id, and two tasks
        // appending to one file on a shared volume would mangle each other's
        // lines.
        let suffix = s10_schema::ulid::Ulid::generate().to_string()[20..].to_lowercase();
        let pod_id = format!("{host}-{suffix}");
        Self {
            base_dir: base_dir.into(),
            pod_id,
            segments: Arc::new(Mutex::new(HashMap::new())),
            seq: Arc::new(Mutex::new(0)),
            max_segment_bytes: MAX_SEGMENT_BYTES,
            max_segment_age_secs: MAX_SEGMENT_AGE_SECS,
        }
    }

    /// Change when segments rotate. Production uses the defaults (64 MiB or
    /// one hour); tests use tiny limits to see rotation happen.
    pub fn with_rotation(mut self, max_bytes: u64, max_age_secs: i64) -> Self {
        self.max_segment_bytes = max_bytes;
        self.max_segment_age_secs = max_age_secs;
        self
    }

    /// Build a writer for the directory in `WAL_LOCAL_PATH`, or `/tmp/s10-wal`
    /// if it isn't set.
    pub fn from_env() -> Self {
        let base = std::env::var("WAL_LOCAL_PATH").unwrap_or_else(|_| "/tmp/s10-wal".to_string());
        Self::new(base)
    }

    /// Append one NDJSON line to the segment for `tenant_id`.
    ///
    /// `tenant_id` becomes part of a file path, so it may only hold
    /// `[A-Za-z0-9_.-]` segments joined by `/`. Anything else (like `..`) is
    /// refused rather than written somewhere unexpected.
    pub async fn append(&self, tenant_id: &str, line: &[u8]) -> anyhow::Result<String> {
        anyhow::ensure!(is_safe_key(tenant_id), "unsafe WAL key {tenant_id:?}");
        let mut segments = self.segments.lock().await;
        let now = Utc::now();

        // Start a new file if this one is too big or too old.
        if let Some(seg) = segments.get(tenant_id) {
            let age = now.signed_duration_since(seg.opened_at).num_seconds();
            if seg.bytes_written + line.len() as u64 > self.max_segment_bytes
                || age > self.max_segment_age_secs
            {
                segments.remove(tenant_id);
            }
        }

        if !segments.contains_key(tenant_id) {
            let mut seq = self.seq.lock().await;
            *seq += 1;
            let path = self.segment_path(tenant_id, &now, *seq);
            if let Some(parent) = path.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .context("create WAL dir")?;
            }
            let file = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .await
                .with_context(|| format!("open WAL segment {:?}", path))?;
            segments.insert(
                tenant_id.to_string(),
                Segment {
                    path,
                    file,
                    bytes_written: 0,
                    opened_at: now,
                },
            );
        }

        let seg = segments.get_mut(tenant_id).unwrap();
        let path_str = seg.path.to_string_lossy().into_owned();
        seg.file.write_all(line).await.context("WAL write")?;
        if !line.ends_with(b"\n") {
            seg.file.write_all(b"\n").await?;
        }
        seg.file.flush().await?;
        // flush() alone only gets the data into the OS cache. sync_data makes
        // sure it actually reaches the disk (or the Azure Files share), so it
        // survives a crash or power loss.
        seg.file.sync_data().await.context("WAL sync_data")?;
        seg.bytes_written += line.len() as u64 + 1;

        Ok(path_str)
    }

    /// Check that the WAL base directory is writable.
    pub async fn ping(&self) -> anyhow::Result<()> {
        tokio::fs::create_dir_all(&self.base_dir)
            .await
            .context("WAL base dir not writable")?;
        Ok(())
    }

    fn segment_path(&self, tenant_id: &str, now: &chrono::DateTime<Utc>, seq: u64) -> PathBuf {
        let date = now.format("%Y-%m-%d").to_string();
        let hour = now.format("%H").to_string();
        self.base_dir
            .join(format!("s10-wal/{tenant_id}/dt={date}/hr={hour}"))
            .join(format!("{}-{seq:06}.ndjson", self.pod_id))
    }
}

/// A WAL key is one or more `/`-separated parts, each made of
/// `[A-Za-z0-9_.-]`, none of them empty, `.` or `..`.
fn is_safe_key(key: &str) -> bool {
    !key.is_empty()
        && key.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn append_round_trips_through_ndjson_files() {
        let dir = TempDir::new().unwrap();
        let wal = WalWriter::new(dir.path());
        wal.ping().await.unwrap();

        let envelopes: Vec<(String, Vec<u8>)> = (0..200)
            .map(|i| {
                let tenant = if i % 2 == 0 { "alpha" } else { "beta" };
                let line = format!(r#"{{"signal_id":"sig-{i:06}","kind":"event","name":"test"}}"#);
                (tenant.to_string(), line.into_bytes())
            })
            .collect();

        for (tenant, line) in &envelopes {
            wal.append(tenant, line).await.unwrap();
        }

        // Walk the WAL dir and reconstruct envelopes back out of NDJSON.
        let mut found_alpha = 0usize;
        let mut found_beta = 0usize;
        let mut paths = vec![dir.path().to_path_buf()];
        while let Some(p) = paths.pop() {
            if !p.is_dir() {
                continue;
            }
            let mut rd = tokio::fs::read_dir(&p).await.unwrap();
            while let Some(e) = rd.next_entry().await.unwrap() {
                let path = e.path();
                if path.is_dir() {
                    paths.push(path);
                    continue;
                }
                let body = tokio::fs::read_to_string(&path).await.unwrap();
                for line in body.lines() {
                    if line.contains("\"kind\":\"event\"") {
                        // Tenant inferred from the on-disk partition key.
                        if path.to_string_lossy().contains("/alpha/") {
                            found_alpha += 1;
                        } else if path.to_string_lossy().contains("/beta/") {
                            found_beta += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(found_alpha, 100, "expected 100 alpha envelopes on disk");
        assert_eq!(found_beta, 100, "expected 100 beta envelopes on disk");
    }

    #[test]
    fn unsafe_keys_are_refused() {
        for ok in [
            "rust-blog",
            "_platform",
            "otlp/rust-blog",
            "sources/stripe/acme",
        ] {
            assert!(is_safe_key(ok), "{ok} should be allowed");
        }
        for bad in [
            "", "..", "../etc", "a/../b", "/abs", "a//b", "a/", "sp ace", "a\\b", "x%2Fy",
        ] {
            assert!(!is_safe_key(bad), "{bad:?} should be refused");
        }
    }

    #[tokio::test]
    async fn append_refuses_path_traversal() {
        let dir = TempDir::new().unwrap();
        let wal = WalWriter::new(dir.path().join("wal"));
        let err = wal.append("sources/../../escape", b"{}").await.unwrap_err();
        assert!(err.to_string().contains("unsafe WAL key"));
        assert!(!dir.path().join("escape").exists());
    }

    #[tokio::test]
    async fn one_key_reuses_one_open_segment() {
        let dir = TempDir::new().unwrap();
        let wal = WalWriter::new(dir.path());
        for i in 0..50 {
            wal.append("otlp/acme", format!("{{\"n\":{i}}}").as_bytes())
                .await
                .unwrap();
        }
        assert_eq!(wal.segments.lock().await.len(), 1);
    }

    /// `(file name, lines in it)` for every WAL file under `dir`, sorted.
    fn files_and_line_counts(dir: &std::path::Path) -> Vec<(String, usize)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(p) = stack.pop() {
            for e in std::fs::read_dir(&p).unwrap() {
                let path = e.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let name = path.file_name().unwrap().to_string_lossy().into_owned();
                    out.push((name, text.lines().count()));
                }
            }
        }
        out.sort();
        out
    }

    #[tokio::test]
    async fn segments_rotate_when_full() {
        let dir = TempDir::new().unwrap();
        // 40-byte lines take 41 bytes with the newline. With a 100-byte
        // limit, two fit (82) and a third (82 + 40) would not.
        let wal = WalWriter::new(dir.path()).with_rotation(100, 3600);
        let line = [b'x'; 40];
        for _ in 0..5 {
            wal.append("acme", &line).await.unwrap();
        }
        let files = files_and_line_counts(dir.path());
        let counts: Vec<usize> = files.iter().map(|(_, n)| *n).collect();
        assert_eq!(counts, vec![2, 2, 1], "{files:?}");
        // Every segment gets its own sequence number.
        assert!(files[0].0.ends_with("-000001.ndjson"), "{files:?}");
        assert!(files[2].0.ends_with("-000003.ndjson"), "{files:?}");
    }

    #[tokio::test]
    async fn a_line_that_exactly_fills_the_segment_stays_in_it() {
        let dir = TempDir::new().unwrap();
        // 41 + 40 = 81: the second line still fits a limit of 81.
        let wal = WalWriter::new(dir.path()).with_rotation(81, 3600);
        wal.append("acme", &[b'x'; 40]).await.unwrap();
        wal.append("acme", &[b'y'; 40]).await.unwrap();
        assert_eq!(files_and_line_counts(dir.path()).len(), 1);
        wal.append("acme", &[b'z'; 1]).await.unwrap();
        assert_eq!(files_and_line_counts(dir.path()).len(), 2);
    }

    #[tokio::test]
    async fn segments_rotate_when_old() {
        let dir = TempDir::new().unwrap();
        let wal = WalWriter::new(dir.path()).with_rotation(u64::MAX, 0);
        wal.append("acme", b"{}").await.unwrap();
        wal.append("acme", b"{}").await.unwrap(); // same second: same segment
        assert_eq!(files_and_line_counts(dir.path()).len(), 1);
        tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
        wal.append("acme", b"{}").await.unwrap(); // over a second old: new one
        assert_eq!(files_and_line_counts(dir.path()).len(), 2);
    }

    #[tokio::test]
    async fn two_writers_on_one_volume_never_share_a_file() {
        let dir = TempDir::new().unwrap();
        let a = WalWriter::new(dir.path());
        let b = WalWriter::new(dir.path());
        let pa = a.append("acme", b"{}").await.unwrap();
        let pb = b.append("acme", b"{}").await.unwrap();
        assert_ne!(pa, pb);
    }

    #[test]
    fn default_limits_are_64_mib_and_an_hour() {
        let wal = WalWriter::new("/unused");
        assert_eq!(wal.max_segment_bytes, 64 * 1024 * 1024);
        assert_eq!(wal.max_segment_age_secs, 3600);
    }

    #[tokio::test]
    async fn ping_creates_base_dir() {
        let dir = TempDir::new().unwrap();
        let nested = dir.path().join("a/b/c");
        let wal = WalWriter::new(&nested);
        assert!(!nested.exists());
        wal.ping().await.unwrap();
        assert!(nested.exists());
    }
}
