//! Sends this computer's usage to an S10 server (`[s10]`, off by default).
//!
//! Once a minute it sends the average CPU, the lowest memory available, the highest swap use
//! and the seconds spent at each pressure level. With them go the machine's name and nothing
//! else: no process, folder, command, prompt or user name.
//!
//! Monitoring comes first. The daemon hands a finished minute to a separate thread and moves
//! on. When S10 is slow or away, up to an hour waits in memory, then the oldest minute is
//! dropped. Nothing is written to disk.
//!
//! The request goes through the `curl` that macOS ships, so the daemon needs no network or TLS
//! library. The key travels over curl's standard input, where `ps` cannot show it.

use crate::classifier::PressureLevel;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

/// Seconds of samples in one point.
const POINT_SECS: f64 = 60.0;
/// The most points kept while S10 does not answer: about an hour.
const MAX_WAITING: usize = 60;
/// First wait after a failure. It doubles up to the longest.
const FIRST_WAIT: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(30 * 60);
const KEY_ENV: &str = "GUARDIAN_S10_INGEST_KEY";
const KEY_FILE: &str = "s10_ingest_key";

/// Settings for `[s10]`. The key is never one of them.
#[derive(Deserialize, Serialize, Clone, Debug, Default, PartialEq)]
pub struct S10Config {
    #[serde(default)]
    pub enabled: bool,
    /// Where S10 takes signals in, such as `https://ingest.example.com`.
    #[serde(default)]
    pub url: String,
    /// What to call this computer. Its host name when empty.
    #[serde(default)]
    pub machine: String,
}

impl S10Config {
    /// What is wrong with the settings, if exporting is on.
    pub fn problem(&self) -> Option<String> {
        if !self.enabled {
            return None;
        }
        endpoint(&self.url)
            .is_none()
            .then(|| "`s10.url` must be an https:// address, or http:// on this computer".to_string())
    }
}

/// The address to post to. A key must not cross a network in the clear, so plain http is only
/// for this computer.
fn endpoint(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split('/').next()?;
    let safe = !host.is_empty()
        && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~:/[]".contains(&b));
    let name = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next()?,
        None => host.split(':').next()?,
    };
    let here = matches!(name, "localhost" | "127.0.0.1" | "::1");
    (safe && (scheme == "https" || (scheme == "http" && here))).then(|| format!("{url}/v2/envelopes"))
}

/// The key from the environment, or from `~/.guardian/s10_ingest_key`. launchd starts the
/// daemon without your shell's environment, so the file is the usual way.
fn read_key(file: &Path) -> Result<String, String> {
    if let Some(key) = std::env::var(KEY_ENV).ok().and_then(|k| usable_key(&k)) {
        return Ok(key);
    }
    let shown = file.display();
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(file)
        .map_err(|e| format!("no S10 key in {KEY_ENV} or {shown} ({e})"))?;
    let meta = opened.metadata().map_err(|e| format!("{shown}: {e}"))?;
    if meta.mode() & 0o077 != 0 {
        return Err(format!("{shown} can be read by other users; run chmod 600 on it"));
    }
    let mut text = String::new();
    opened
        .take(4096)
        .read_to_string(&mut text)
        .map_err(|e| format!("{shown}: {e}"))?;
    usable_key(&text).ok_or_else(|| format!("{shown} does not hold a key"))
}

fn usable_key(text: &str) -> Option<String> {
    let key = text.trim();
    (!key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic())).then(|| key.to_string())
}

/// One minute of samples.
#[derive(Clone, Debug, PartialEq)]
struct Point {
    at_ms: i64,
    cpu_percent: f64,
    memory_available_gb: f64,
    swap_used_percent: f64,
    /// Clear, strained, critical.
    seconds: [f64; 3],
    usage: crate::usage::Use,
}

/// What the daemon measured in one tick, and how long the tick lasted.
#[derive(Clone, Copy, Debug)]
pub struct Tick {
    pub idle_below: f64,
    pub cpu_percent: f64,
    pub memory_available_gb: f64,
    pub swap_used_percent: f64,
    /// The level in force during the tick.
    pub pressure: PressureLevel,
    pub secs: f64,
}

/// Adds ticks up until they cover a minute.
#[derive(Default)]
struct Minute {
    cpu_seconds: f64,
    memory_low: Option<f64>,
    swap_high: f64,
    seconds: [f64; 3],
    usage: crate::usage::Use,
}

impl Minute {
    fn add(&mut self, tick: Tick, now_ms: i64) -> Option<Point> {
        let numbers = [tick.cpu_percent, tick.memory_available_gb, tick.swap_used_percent, tick.secs];
        if !numbers.iter().all(|n| n.is_finite()) || tick.secs <= 0.0 {
            return None;
        }
        self.usage.record(tick.pressure, tick.cpu_percent, tick.secs, tick.idle_below);
        self.cpu_seconds += tick.cpu_percent * tick.secs;
        let low = self.memory_low.unwrap_or(f64::MAX);
        self.memory_low = Some(low.min(tick.memory_available_gb));
        self.swap_high = self.swap_high.max(tick.swap_used_percent);
        self.seconds[tick.pressure as usize] += tick.secs;
        let total: f64 = self.seconds.iter().sum();
        if total < POINT_SECS {
            return None;
        }
        let done = std::mem::take(self);
        Some(Point {
            at_ms: now_ms,
            cpu_percent: done.cpu_seconds / total,
            memory_available_gb: done.memory_low.unwrap_or(0.0),
            swap_used_percent: done.swap_high,
            seconds: done.seconds,
            usage: done.usage,
        })
    }
}

/// The daemon's end. `tick` never waits.
#[derive(Default)]
pub struct Exporter {
    settings: S10Config,
    minute: Minute,
    /// Dropping it ends the sending thread.
    queue: Option<SyncSender<Point>>,
}

impl Exporter {
    /// Start, stop or change sending to match the settings.
    pub fn apply(&mut self, settings: &S10Config) {
        if *settings == self.settings {
            return;
        }
        *self = Self {
            settings: settings.clone(),
            ..Self::default()
        };
        let Some(url) = settings.enabled.then(|| endpoint(&settings.url)).flatten() else {
            return;
        };
        let machine = machine_name(&settings.machine);
        let (queue, points) = sync_channel(8);
        let key_file = crate::config::guardian_dir().join(KEY_FILE);
        let started = std::thread::Builder::new().name("s10-export".into()).spawn(move || {
            send_loop(points, |batch| {
                post(&url, &read_key(&key_file)?, &encode(batch, &machine))
            });
        });
        match started {
            Ok(_) => {
                eprintln!("[guardiand] sending usage to S10 once a minute");
                self.queue = Some(queue);
            }
            Err(e) => eprintln!("[guardiand] could not start sending usage to S10: {e}"),
        }
    }

    pub fn tick(&mut self, tick: Tick) {
        let Some(queue) = &self.queue else { return };
        if let Some(point) = self.minute.add(tick, chrono::Utc::now().timestamp_millis()) {
            // Full means the thread is inside a slow request. Losing a minute is the right loss.
            let _ = queue.try_send(point);
        }
    }
}

/// Collect points and send them, until the daemon drops its end.
fn send_loop(points: Receiver<Point>, mut send: impl FnMut(&[Point]) -> Result<(), String>) {
    let mut waiting: VecDeque<Point> = VecDeque::new();
    let mut wait = FIRST_WAIT;
    let mut not_before = Instant::now();
    let mut failing = false;
    loop {
        let point = if waiting.is_empty() {
            points.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            points.recv_timeout(not_before.saturating_duration_since(Instant::now()))
        };
        match point {
            Ok(point) => {
                if waiting.len() == MAX_WAITING {
                    waiting.pop_front();
                }
                waiting.push_back(point);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if waiting.is_empty() || Instant::now() < not_before {
            continue;
        }
        match send(waiting.make_contiguous()) {
            Ok(()) => {
                if failing {
                    eprintln!("[guardiand] S10 is taking usage again");
                }
                waiting.clear();
                failing = false;
                wait = FIRST_WAIT;
            }
            Err(why) => {
                // Said once per outage. A server that is away all night must not fill the log.
                if !failing {
                    eprintln!("[guardiand] could not send usage to S10, will keep trying: {why}");
                }
                failing = true;
                not_before = Instant::now() + wait;
                wait = (wait * 2).min(LONGEST_WAIT);
            }
        }
    }
}

/// One JSON object per line, the way `/v2/envelopes` takes them. The ids come from the time and
/// the machine, so S10 drops the copy when an answer got lost and we send again.
fn encode(batch: &[Point], machine: &str) -> String {
    let mut out = String::new();
    for p in batch {
        let mut add = |name: &str, unit: &str, value: f64, level: Option<&str>| {
            let mut attributes = serde_json::json!({ "machine": machine });
            if let Some(level) = level {
                attributes["level"] = level.into();
            }
            let mut measurements = serde_json::json!({ "value": (value * 100.0).round() / 100.0 });
            if name == "guardian.cpu_percent" {
                measurements["observed_s"] = p.usage.total_secs().into();
                measurements["idle_s"] = p.usage.idle_secs.into();
                measurements["critical_s"] = p.usage.past_redline_secs.into();
            }
            let line = serde_json::json!({
                "schema_version": "s10/2",
                "kind": "metric",
                "signal_id": signal_id(p.at_ms, &[machine, name, level.unwrap_or("")]),
                "occurred_at": chrono::DateTime::from_timestamp_millis(p.at_ms)
                    .unwrap_or_default()
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                "source": "own",
                "received_via": "sdk",
                "resource": { "service_name": "guardian", "service_version": env!("CARGO_PKG_VERSION") },
                "name": name,
                "attributes": attributes,
                "measurements": measurements,
                "metric": { "type": "gauge", "unit": unit },
            });
            out.push_str(&line.to_string());
            out.push('\n');
        };
        add("guardian.cpu_percent", "percent", p.cpu_percent, None);
        add("guardian.memory_available_gb", "GB", p.memory_available_gb, None);
        add("guardian.swap_used_percent", "percent", p.swap_used_percent, None);
        for (level, secs) in ["clear", "strained", "critical"].iter().zip(p.seconds) {
            if secs > 0.0 {
                add("guardian.pressure_seconds", "s", secs, Some(level));
            }
        }
    }
    out
}

/// A ULID: 48 bits of time, then 80 bits from the parts (FNV-1a, twice).
fn signal_id(at_ms: i64, parts: &[&str]) -> String {
    let hash = |seed: u64| {
        parts
            .iter()
            .flat_map(|p| p.bytes().chain([0xff]))
            .fold(seed, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
    };
    let low = (u128::from(hash(0xcbf2_9ce4_8422_2325)) << 64) | u128::from(hash(0x9e37_79b9_7f4a_7c15));
    let time = (at_ms.max(0) as u128) & ((1 << 48) - 1);
    let bits = (time << 80) | (low & ((1 << 80) - 1));
    (0..26)
        .rev()
        .map(|i| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ"[((bits >> (i * 5)) & 31) as usize] as char)
        .collect()
}

/// The configured name, or the host name without its domain.
fn machine_name(configured: &str) -> String {
    let configured = configured.trim();
    let name = if configured.is_empty() { host_name() } else { configured.to_string() };
    let name: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
    if name.is_empty() { "unnamed".into() } else { name }
}

fn host_name() -> String {
    let mut buf = [0u8; 256];
    // Safety: the pointer and the length describe `buf`. The last byte stays zero.
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) } == 0;
    let end = buf.iter().position(|b| *b == 0).unwrap_or(0);
    let full = if ok { String::from_utf8_lossy(&buf[..end]).into_owned() } else { String::new() };
    full.split('.').next().unwrap_or("").to_string()
}

/// A value inside double quotes in a curl config file.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"))
}

fn post(url: &str, key: &str, body: &str) -> Result<(), String> {
    let config = format!(
        "url = {}\nheader = {}\nheader = \"Content-Type: application/x-ndjson\"\ndata-binary = {}\n",
        quoted(url),
        quoted(&format!("Authorization: Bearer {key}")),
        quoted(body),
    );
    // `-q` ignores ~/.curlrc. No redirects are followed, so the key stays with this address.
    let mut child = Command::new("/usr/bin/curl")
        .args(["-q", "--silent", "--globoff", "--proto", "=http,https"])
        .args(["--connect-timeout", "5", "--max-time", "15"])
        .args(["--output", "/dev/null", "--write-out", "%{http_code}", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("curl did not start: {e}"))?;
    let written = child.stdin.take().map(|mut stdin| stdin.write_all(config.as_bytes()));
    let answer = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
    if let Some(Err(e)) = written {
        return Err(format!("curl: {e}"));
    }
    match String::from_utf8_lossy(&answer.stdout).trim() {
        "200" | "202" => Ok(()),
        "401" | "403" => Err("S10 refused the key".to_string()),
        "" | "000" => Err("no answer".to_string()),
        code => Err(format!("S10 answered {code}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn tick(cpu_percent: f64, pressure: PressureLevel, secs: f64) -> Tick {
        Tick { idle_below: 15.0, cpu_percent, memory_available_gb: 8.0 - cpu_percent / 50.0, swap_used_percent: cpu_percent / 2.0, pressure, secs }
    }

    fn point(at_ms: i64) -> Point {
        Point { at_ms, cpu_percent: 42.123, memory_available_gb: 6.5, swap_used_percent: 3.0, seconds: [50.0, 0.0, 10.0], usage: crate::usage::Use { idle_secs: 20.0, useful_secs: 30.0, past_redline_secs: 10.0 } }
    }

    #[test]
    fn off_unless_asked_for() {
        let mut exporter = Exporter::default();
        exporter.apply(&S10Config::default());
        exporter.apply(&S10Config { url: "https://s10.example".into(), ..Default::default() });
        assert!(exporter.queue.is_none());
    }

    #[test]
    fn a_key_never_crosses_a_network_in_the_clear() {
        for good in ["https://s10.example", "https://s10.example:8443/in/", "http://localhost:18080", "http://127.0.0.1:1", "http://[::1]:9"] {
            assert!(endpoint(good).is_some(), "{good}");
        }
        assert_eq!(endpoint("https://s10.example/in/").as_deref(), Some("https://s10.example/in/v2/envelopes"));
        for bad in ["", "s10.example", "http://s10.example", "http://localhost.evil.example", "https://", "file:///etc/passwd", "https://a@b", "https://a/{x}", "https://a/\"\nx"] {
            assert!(endpoint(bad).is_none(), "{bad}");
            let config = S10Config { enabled: true, url: bad.into(), ..Default::default() };
            assert!(config.problem().is_some(), "{bad}");
        }
    }

    #[test]
    fn a_minute_is_weighted_by_time_and_keeps_the_worst() {
        let mut minute = Minute::default();
        assert_eq!(minute.add(tick(100.0, PressureLevel::Critical, 20.0), 1), None);
        assert_eq!(minute.add(tick(f64::NAN, PressureLevel::Clear, 60.0), 1), None);
        let p = minute.add(tick(10.0, PressureLevel::Clear, 40.0), 9).unwrap();
        assert_eq!((p.at_ms, p.cpu_percent, p.seconds), (9, 40.0, [40.0, 0.0, 20.0]));
        assert_eq!((p.usage.idle_secs, p.usage.past_redline_secs), (40.0, 20.0));
        assert_eq!((p.memory_available_gb, p.swap_used_percent), (6.0, 50.0));
        assert_eq!(minute.add(tick(10.0, PressureLevel::Clear, 40.0), 9), None, "starts again");
    }

    #[test]
    fn sends_numbers_the_name_and_nothing_else() {
        let text = encode(&[point(1_800_000_000_000)], "studio");
        let lines: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines.len(), 5, "three numbers and two levels that had time");
        for line in &lines {
            let keys: Vec<&str> = line.as_object().unwrap().keys().map(String::as_str).collect();
            assert_eq!(keys, ["attributes", "kind", "measurements", "metric", "name", "occurred_at", "received_via", "resource", "schema_version", "signal_id", "source"]);
            let allowed = ["level", "machine"];
            assert!(line["attributes"].as_object().unwrap().keys().all(|k| allowed.contains(&k.as_str())));
        }
        assert_eq!(lines[0]["measurements"]["value"], 42.12);
        assert_eq!(lines[0]["measurements"]["observed_s"], 60.0);
        assert_eq!(lines[0]["measurements"]["idle_s"], 20.0);
        assert_eq!(lines[0]["measurements"]["critical_s"], 10.0);
        assert_eq!(lines[4]["attributes"]["level"], "critical");
    }

    #[test]
    fn the_same_point_sent_again_keeps_its_ids() {
        let ids = |machine| {
            encode(&[point(1_800_000_000_000)], machine)
                .lines()
                .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["signal_id"].as_str().unwrap().to_string())
                .collect::<std::collections::BTreeSet<_>>()
        };
        assert_eq!(ids("a"), ids("a"));
        assert_eq!(ids("a").len(), 5);
        assert!(ids("a").is_disjoint(&ids("b")));
        assert!(ids("a").iter().all(|id| id.len() == 26 && id.as_bytes()[0] <= b'7'));
    }

    #[test]
    fn a_key_file_others_can_read_is_refused() {
        let file = std::env::temp_dir().join(format!("guardian-s10-key-{}", std::process::id()));
        let write = |mode: u32, text: &str| {
            let _ = std::fs::remove_file(&file);
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&file).unwrap();
            f.write_all(text.as_bytes()).unwrap();
            read_key(&file)
        };
        // The error names the file, and the file name ends in the process id, so the key must not look like either.
        assert_eq!(write(0o600, " sesame\n").as_deref(), Ok("sesame"));
        let refused = write(0o644, "sesame").unwrap_err();
        assert!(refused.contains("chmod 600") && !refused.contains("sesame"), "{refused}");
        assert!(write(0o600, "two\nlines").is_err());
        assert!(write(0o600, "").is_err());
        std::fs::remove_file(&file).unwrap();
        assert!(read_key(&file).is_err());
    }

    /// Answers one request with `status` and gives back what it was sent.
    fn stand_in(status: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let seen = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            let (mut head, mut length) = (String::new(), 0);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                head.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            write!(socket, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            head + &String::from_utf8(body).unwrap()
        });
        (url, seen)
    }

    #[test]
    fn the_request_arrives_whole() {
        let (url, seen) = stand_in("202 Accepted");
        let body = encode(&[point(1), point(2)], "a \"quoted\" \\ name");
        post(&endpoint(&url).unwrap(), "key-1", &body).unwrap();
        let seen = seen.join().unwrap();
        assert!(seen.starts_with("POST /v2/envelopes "), "{seen}");
        assert!(seen.contains("Authorization: Bearer key-1\r\n"), "{seen}");
        assert!(seen.ends_with(&body), "the body is what we encoded");
    }

    #[test]
    fn a_refusal_and_a_silence_are_errors_that_hold_no_key() {
        let (url, seen) = stand_in("401 Unauthorized");
        let refused = post(&url, "key-1", "x").unwrap_err();
        seen.join().unwrap();
        assert_eq!(refused, "S10 refused the key");
        assert_eq!(post("http://127.0.0.1:1/v2/envelopes", "key-1", "x").unwrap_err(), "no answer");
    }

    #[test]
    fn the_daemon_never_waits_and_old_minutes_go_first() {
        let (queue, points) = sync_channel(500);
        for at in 0..200 {
            queue.send(point(at)).unwrap();
        }
        let (told, sizes) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            send_loop(points, |batch| {
                told.send((batch.len(), batch.last().unwrap().at_ms)).unwrap();
                Err("away".into())
            })
        });
        // The first try fails, and the next is half a minute off. The rest only pile up.
        assert_eq!(sizes.recv().unwrap(), (1, 0));
        assert!(sizes.recv_timeout(Duration::from_millis(100)).is_err(), "it backs off");
        drop(queue);
        thread.join().unwrap();

        // An exporter whose thread is stuck still returns at once.
        let (queue, _stuck) = sync_channel(1);
        let mut exporter = Exporter { queue: Some(queue), ..Default::default() };
        let start = Instant::now();
        for _ in 0..50 {
            exporter.tick(tick(1.0, PressureLevel::Clear, 60.0));
        }
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
