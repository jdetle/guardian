//! Agent scheduling is independent of the system health classifier.
use crate::{
    config::{guardian_dir, GuardianConfig},
    sampler::{memory::MemoryPressureLevel, thermal::ThermalState},
    state::GuardianState,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    os::unix::{fs::OpenOptionsExt, io::AsRawFd},
    path::Path,
    time::Instant,
};

#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    #[default]
    Legacy,
    Advisory,
    Balanced,
    Responsive,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub profile: Profile,
    pub cpu_percent: [f64; 2],
    pub memory_gb: [f64; 2],
    pub disk_gb: [f64; 2],
    pub paging_mb_s: [f64; 2],
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            profile: Profile::Legacy,
            cpu_percent: [70., 85.],
            memory_gb: [2., 1.],
            disk_gb: [15., 5.],
            paging_mb_s: [1., 10.],
        }
    }
}
impl Settings {
    pub fn valid(&self) -> bool {
        let ascending = |[a, b]: [f64; 2]| a > 0. && a < b && b.is_finite();
        ascending(self.cpu_percent)
            && self.cpu_percent[1] <= 100.
            && ascending(self.paging_mb_s)
            && [self.memory_gb, self.disk_gb]
                .iter()
                .all(|&[a, b]| ascending([b, a]))
    }
}
#[derive(Clone, Copy, Default, Debug, Deserialize, Serialize, PartialOrd, Ord, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Level {
    #[default]
    Comfortable,
    Constrained,
    Critical,
}
use Level::*;
fn high(n: f64, [a, b]: [f64; 2]) -> Level {
    if n >= b {
        Critical
    } else if n >= a {
        Constrained
    } else {
        Comfortable
    }
}
fn low(n: f64, [a, b]: [f64; 2]) -> Level {
    if n < b {
        Critical
    } else if n < a {
        Constrained
    } else {
        Comfortable
    }
}
#[derive(Default)]
struct Band {
    level: Level,
    warning: u8,
    severe: u8,
    recovery: Option<Instant>,
}
impl Band {
    fn observe(&mut self, raw: Level, sustained: bool, now: Instant) -> Level {
        self.warning = if raw >= Constrained {
            self.warning.saturating_add(1)
        } else {
            0
        };
        self.severe = if raw == Critical {
            self.severe.saturating_add(1)
        } else {
            0
        };
        if raw < self.level {
            if now
                .duration_since(*self.recovery.get_or_insert(now))
                .as_secs()
                >= 10
            {
                self.level = raw;
                self.recovery = None;
            }
        } else {
            self.recovery = None;
            if !sustained || self.severe >= 3 {
                self.level = raw
            } else if self.warning >= 3 {
                // Never a step down: recovery has its own ten-second wait.
                self.level = self.level.max(Constrained)
            }
        }
        self.level
    }
}
#[derive(Default)]
pub(crate) struct Scheduler {
    pub profile: Option<Profile>,
    bands: [Band; 5],
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Budget {
    profile: Profile,
    cpu: Level,
    memory: Level,
    paging: Level,
    thermal: Level,
    disk: Level,
    heavy_limit: usize,
    subagent_limit: usize,
    active: usize,
    subagents: usize,
    reasons: Vec<String>,
    recovering: bool,
    activity: Vec<String>,
    seen: BTreeMap<String, i64>,
    legacy_deny: bool,
}
impl Scheduler {
    pub(crate) fn sample(&mut self, s: &GuardianState, cfg: &GuardianConfig) -> Budget {
        let mut settings = cfg.resource_budget.clone();
        let profile = settings.profile;
        self.profile = Some(profile);
        if !settings.valid() {
            settings = Settings::default()
        }
        let responsive = profile == Profile::Responsive;
        let scale = (s.memory_total_gb / 8.).clamp(1., 4.) * if responsive { 1.5 } else { 1. };
        let cpu = settings
            .cpu_percent
            .map(|v| v * if responsive { 0.85 } else { 1. });
        let mem = settings.memory_gb.map(|v| v * scale);
        let disk = settings
            .disk_gb
            .map(|v| v * if responsive { 1.5 } else { 1. });
        let rate = s.swap.in_mb_per_sec + s.swap.out_mb_per_sec;
        let ram = low(s.memory_available_gb, mem).max(match s.memory_pressure_level {
            MemoryPressureLevel::Warn => Constrained,
            MemoryPressureLevel::Critical => Critical,
            _ => Comfortable,
        });
        let paging = high(rate, settings.paging_mb_s).min(if ram >= Constrained {
            Critical
        } else {
            Constrained
        });
        let heat = match s.thermal_state {
            ThermalState::Fair => Constrained,
            ThermalState::Serious | ThermalState::Critical => Critical,
            _ => Comfortable,
        };
        let storage = cfg.disk.enabled && s.disk.total_gb > 0.;
        if !storage {
            self.bands[4] = Band::default()
        }
        let raw = [
            high(s.cpu_percent, cpu),
            ram,
            paging,
            heat,
            if storage {
                low(s.disk.available_gb, disk)
            } else {
                Comfortable
            },
        ];
        let now = Instant::now();
        let levels: [Level; 5] =
            std::array::from_fn(|i| self.bands[i].observe(raw[i], i == 0 || i == 2, now));
        let [cpu_level, memory, paging, thermal, disk_level] = levels;
        let mut reasons = Vec::new();
        for (level, reason) in levels.into_iter().zip([
            format!("CPU {:.0}% (target below {:.0}%)", s.cpu_percent, cpu[0]),
            format!(
                "Memory {:.2} GB available (target {:.2} GB and normal pressure)",
                s.memory_available_gb, mem[0]
            ),
            format!(
                "Paging {rate:.1} MB/s (target below {} MB/s)",
                settings.paging_mb_s[0]
            ),
            format!("Thermal {:?} (target nominal)", s.thermal_state),
            format!(
                "Disk {:.2} GB free (target {:.1} GB)",
                s.disk.available_gb, disk[0]
            ),
        ]) {
            if level != Comfortable {
                reasons.push(reason)
            }
        }
        // Advisory context only. Docker availability never reduces the work limits.
        if let Some(warning) = &s.docker.warning {
            reasons.push(warning.clone());
        }
        let compute = cpu_level.max(memory).max(paging).max(thermal);
        let heavy_limit = match compute {
            Comfortable if !responsive => 2,
            Critical => 0,
            _ => 1,
        };
        let book = Book::load(&guardian_dir(), Utc::now().timestamp());
        let legacy_deny = match cfg.tool_gate.deny_subagents_on.as_str() {
            "critical" => s.pressure == crate::classifier::PressureLevel::Critical,
            "strained" => s.pressure != crate::classifier::PressureLevel::Clear,
            _ => false,
        };
        Budget {
            profile,
            cpu: cpu_level,
            memory,
            paging,
            thermal,
            disk: disk_level,
            heavy_limit,
            subagent_limit: if compute == Comfortable {
                heavy_limit
            } else {
                0
            },
            active: book.leases.len(),
            subagents: book.leases.iter().filter(|l| l.agent).count(),
            reasons,
            recovering: self.bands.iter().any(|b| b.recovery.is_some()),
            activity: book.activity,
            seen: book.seen,
            legacy_deny,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Lease {
    session: u64,
    call: Option<u64>,
    agent: bool,
    writes: bool,
    until: i64,
}
#[derive(Default, Serialize, Deserialize)]
struct Book {
    #[serde(default)]
    boot: Option<u64>,
    leases: Vec<Lease>,
    activity: Vec<String>,
    seen: BTreeMap<String, i64>,
    last_advice: BTreeMap<String, i64>,
}
// A daemon restart can leave real jobs running. Only a new OS boot invalidates them.
fn boot_id() -> Option<u64> {
    static BOOT: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *BOOT.get_or_init(|| {
        let mut bytes = [0u8; 64];
        let mut len = bytes.len();
        // SAFETY: sysctl writes at most len bytes to our stack buffer. No new value is supplied.
        let rc = unsafe {
            libc::sysctlbyname(
                b"kern.bootsessionuuid\0".as_ptr().cast(),
                bytes.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 || len == 0 {
            return None;
        }
        Some(key(std::str::from_utf8(bytes.get(..len)?).ok()?))
    })
}

impl Book {
    fn load(dir: &Path, now: i64) -> Self {
        let mut b: Self = read_json(&dir.join("reservations.json")).unwrap_or_default();
        if let Some(boot) = boot_id() {
            if b.boot.is_some_and(|old| old != boot) {
                b.leases.clear();
                b.seen.clear();
                b.last_advice.clear();
            }
            b.boot = Some(boot);
        }
        b.leases.retain(|l| l.until > now && l.until <= now + 1800);
        b.last_advice.retain(|_, t| *t > now - 120 && *t <= now);
        b
    }
    fn event(&mut self, client: &str, what: &str) {
        self.activity.insert(
            0,
            format!(
                "{}  {client}  {what}",
                chrono::Local::now().format("%H:%M:%S")
            ),
        );
        self.activity.truncate(16);
    }
    // Lock a stable inode, publish the small ledger by rename for lock-free readers.
    fn change(dir: &Path, f: impl FnOnce(&mut Self, i64) -> String) -> io::Result<String> {
        let lock = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(dir.join("budget.lock"))?;
        let start = Instant::now();
        while unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::WouldBlock || start.elapsed().as_millis() >= 40 {
                return Err(e);
            }
            std::thread::sleep(std::time::Duration::from_micros(300));
        }
        let now = Utc::now().timestamp();
        let mut b = Self::load(dir, now);
        let result = f(&mut b, now);
        atomic(dir, "reservations.json", &serde_json::to_vec(&b)?)?;
        Ok(result)
    }
}
fn atomic(dir: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let tmp = dir.join(format!(".{name}.{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = file
        .write_all(data)
        .and_then(|_| fs::rename(&tmp, dir.join(name)));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}
pub fn profile_override() -> Option<Profile> {
    read_json(&guardian_dir().join("budget-profile.json"))
}
#[derive(Deserialize)]
struct Snapshot {
    sampled_at: chrono::DateTime<Utc>,
    resource_budget: Budget,
}
fn fresh(dir: &Path) -> Option<Budget> {
    let s: Snapshot = read_json(&dir.join("state.json"))?;
    let age = Utc::now() - s.sampled_at;
    if age < chrono::Duration::zero() || age > chrono::Duration::seconds(30) {
        return None;
    }
    let b = s.resource_budget;
    (b.heavy_limit <= 2 && b.subagent_limit <= b.heavy_limit).then_some(b)
}
fn blocking(dir: &Path) -> bool {
    dir.join("blocking_on")
        .symlink_metadata()
        .is_ok_and(|m| m.is_file())
}
fn snoozed(dir: &Path, now: i64) -> bool {
    let p = dir.join("snooze_until");
    !p.is_symlink()
        && fs::read_to_string(p)
            .ok()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s.trim()).ok())
            .is_some_and(|t| (1..=7320).contains(&(t.timestamp() - now)))
}
pub fn status(profile: Option<Profile>, json: bool) -> Result<(), String> {
    let dir = guardian_dir();
    if let Some(p) = profile {
        fs::create_dir_all(&dir)
            .and_then(|_| atomic(&dir, "budget-profile.json", &serde_json::to_vec(&p)?))
            .map_err(|e| e.to_string())?;
        println!("Selected {p:?}. Active after the next daemon sample. Blocking requires guardian blocking on.");
        return Ok(());
    }
    let b = fresh(&dir).ok_or("No fresh resource budget. Check guardiand.")?;
    if json {
        println!("{}", serde_json::to_string(&b).unwrap())
    } else {
        println!(
            "{}\nBlocking opt-in {} / snooze {}",
            summary(&b),
            blocking(&dir),
            snoozed(&dir, Utc::now().timestamp())
        );
        for item in b.activity {
            println!("{item}")
        }
    }
    Ok(())
}
fn summary(b: &Budget) -> String {
    format!(
        "Guardian {:?} · heavy {}/{} · subagents {}/{} · disk {:?}. {} {}",
        b.profile,
        b.active,
        b.heavy_limit,
        b.subagents,
        b.subagent_limit,
        b.disk,
        b.reasons.join(". "),
        if b.recovering {
            "Recovering. Allow 10 stable seconds."
        } else {
            ""
        }
    )
}
pub fn seen(client: &str) -> bool {
    let now = Utc::now().timestamp();
    Book::load(&guardian_dir(), now)
        .seen
        .get(client)
        .is_some_and(|t| (0..=900).contains(&(now - t)))
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Work {
    Agent,
    Build,
    Test,
    Browser,
    Install,
    Image,
    Unknown,
    Light,
}
use Work::*;
impl Work {
    fn writes(self) -> bool {
        matches!(self, Build | Install | Image)
    }
    fn hint(self) -> &'static str {
        match self {
            Agent => "Continue in this session.",
            Build => "Use a single build worker, e.g. cargo build -j 1.",
            Browser => "Run one browser worker, e.g. playwright test --workers=1.",
            Test => "Run one targeted test with one worker.",
            Install | Image => "Avoid parallel downloads and check available space.",
            _ => "Keep work small.",
        }
    }
}
// Only require serial flags on tools with a known worker control. Script wrappers
// can invoke arbitrary runners, so give advice without guessing their arguments.
fn serial_hint(work: Work, cmd: &str) -> Option<&'static str> {
    if !matches!(work, Build | Test | Browser) {
        return None;
    }
    let (flag, hint) = if cmd.starts_with("cargo ") {
        (
            "-j",
            "Set -j 1 before any -- separator. For tests also use -- --test-threads=1.",
        )
    } else if cmd.starts_with("swift ") {
        ("-j", "Use -j 1 for Swift.")
    } else if cmd.starts_with("go ") {
        ("-p", "Use -p 1 for Go.")
    } else if cmd.starts_with("xcodebuild ") {
        ("-jobs", "Use -jobs 1 -parallel-testing-enabled NO.")
    } else if work == Browser && cmd.contains("playwright") {
        ("--workers", "Use playwright test --workers=1.")
    } else {
        return None;
    };
    let mut args = cmd.split_whitespace().take_while(|s| *s != "--");
    let mut single = false;
    while let Some(arg) = args.next() {
        if arg == flag || (flag == "-j" && arg == "--jobs") {
            single = args.next() == Some("1")
        } else if let Some(value) = arg
            .strip_prefix(flag)
            .or_else(|| (flag == "-j").then(|| arg.strip_prefix("--jobs")).flatten())
        {
            single = value.trim_start_matches('=') == "1";
        }
    }
    (!single).then_some(hint)
}
fn classify(tool: &str, cmd: &str) -> Work {
    if matches!(tool, "Task" | "Agent" | "spawn_agent") {
        return Agent;
    }
    if !matches!(
        tool,
        "Shell" | "Bash" | "shell" | "shell_command" | "exec_command"
    ) {
        return Unknown;
    }
    // Only simple invocations. Never expand substitutions, interpret scripts, or run input.
    if cmd.contains([';', '|', '\n', '`', '$', '<', '>']) {
        return Unknown;
    }
    if cmd
        .split_whitespace()
        .any(|a| matches!(a, "--help" | "-h" | "--version" | "--dry-run"))
    {
        return Light;
    }
    let cmd = match cmd.split_once("&&") {
        Some((cd, rest)) if cd.trim_start().starts_with("cd ") => rest,
        _ => cmd,
    };
    if cmd.contains('&') {
        return Unknown;
    }
    let mut args = cmd
        .split_whitespace()
        .skip_while(|s| {
            *s == "env"
                || s.split_once('=').is_some_and(|(k, _)| {
                    !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                })
        })
        .peekable();
    let mut bin = args.next().unwrap_or("").rsplit('/').next().unwrap_or("");
    if matches!(bin, "npx" | "bunx")
        || (matches!(bin, "python" | "python3") && args.next_if_eq(&"-m").is_some())
    {
        bin = args.next().unwrap_or("")
    }
    // A clean that builds nothing frees disk, wherever the action sits.
    if bin == "xcodebuild" {
        let mut rest = args.clone().peekable();
        let (mut clean, mut builds) = (false, false);
        while let Some(a) = rest.next() {
            // An option's value can spell an action: `-scheme clean` is a build.
            if matches!(
                a,
                "-scheme" | "-workspace" | "-project" | "-target" | "-configuration" | "-sdk"
                    | "-destination" | "-derivedDataPath" | "-arch" | "-xcconfig" | "-jobs"
                    | "-resultBundlePath"
            ) {
                rest.next();
                continue;
            }
            clean |= a == "clean";
            builds |= matches!(a, "build" | "test" | "archive" | "analyze" | "install")
                || a.starts_with("build-")
                || a.starts_with("test-");
        }
        if clean && !builds {
            return Light;
        }
    }
    let mut action = args.next().unwrap_or("");
    if matches!(
        (bin, action),
        ("npm" | "pnpm" | "yarn" | "bun", "run") | ("docker", "compose" | "buildx") | ("go", "mod")
    ) {
        action = args.next().unwrap_or("")
    }
    match (bin, action) {
        (
            "git" | "ls" | "cat" | "rg" | "grep" | "df" | "du" | "pwd" | "head" | "tail" | "find",
            _,
        ) => Light,
        ("docker", "pull" | "build") => Image,
        (
            "pip" | "pip3" | "npm" | "yarn" | "pnpm" | "bun" | "cargo" | "go",
            "install" | "i" | "add" | "ci" | "download" | "fetch",
        )
        | ("yarn", "")
        | ("playwright", "install") => Install,
        ("playwright", "test") | ("cypress", "run") => Browser,
        ("cargo" | "go" | "npm" | "pnpm" | "yarn" | "bun" | "swift", "build" | "check")
        | ("xcodebuild", _)
        | ("make", "" | "all")
        | ("cmake", "--build") => Build,
        ("pytest" | "jest" | "vitest" | "unittest", _)
        | ("cargo" | "go" | "npm" | "pnpm" | "yarn" | "bun" | "swift", "test") => Test,
        _ => Unknown,
    }
}
fn key(text: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    hash.finish()
}
fn reply(client: &str, deny: bool, msg: &str) -> String {
    let response = if client == "cursor" {
        if deny {
            json!({"permission": "deny", "agent_message": msg, "user_message": msg})
        } else if msg.is_empty() {
            json!({"permission": "allow"})
        } else {
            json!({"permission": "allow", "agent_message": msg})
        }
    } else if deny {
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse", "permissionDecision": "deny",
            "permissionDecisionReason": msg
        }})
    } else if !msg.is_empty() {
        json!({"systemMessage": msg, "hookSpecificOutput": {"hookEventName": "PreToolUse", "additionalContext": msg}})
    } else {
        return String::new();
    };
    response.to_string()
}

fn evaluate(dir: &Path, client: &str, event: &str, v: &Value) -> Option<String> {
    let get = |names: &[&str]| {
        names
            .iter()
            .find_map(|k| v[*k].as_str().filter(|s| !s.is_empty()))
    };
    let sid = get(&["session_id", "conversation_id"]);
    let session = key(&format!("{client}/{}", sid.unwrap_or("")));
    let call = get(&["tool_use_id", "tool_call_id", "call_id"]).map(key);
    let empty = || Some(String::new());
    if matches!(event, "tool" | "stop" | "end" | "failure") {
        if sid.is_none()
            || (!matches!(event, "end" | "stop") && call.is_none())
            || !dir.join("reservations.json").exists()
        {
            return empty();
        }
        let matches =
            |l: &Lease| l.session == session && (matches!(event, "stop" | "end") || l.call == call);
        if !Book::load(dir, Utc::now().timestamp())
            .leases
            .iter()
            .any(matches)
        {
            return empty();
        }
        return Book::change(dir, |b, _| {
            b.leases.retain(|l| !matches(l));
            let failed = v["hook_event_name"] == "PostToolUseFailure"
                || event == "failure"
                || v.pointer("/tool_response/is_error") == Some(&Value::Bool(true));
            b.event(
                client,
                if failed {
                    "failed · released"
                } else {
                    "released"
                },
            );
            String::new()
        })
        .ok();
    }
    let Some(b) = fresh(dir) else {
        // A pre-budget daemon can still have an active legacy subagent policy.
        if event == "pre"
            && read_json::<Value>(&dir.join("hook_policy.json"))
                .is_some_and(|p| p.get("resource_budget").is_none())
        {
            return None;
        }
        return empty();
    };
    if b.profile == Profile::Legacy {
        return None;
    }
    if event == "context" {
        return Some(summary(&b));
    }
    if event == "prompt" {
        // The shell applies the same local-work classifier as the prompt gate.
        if (b.reasons.is_empty() && b.active < b.heavy_limit)
            || snoozed(dir, Utc::now().timestamp())
        {
            return empty();
        }
        return Some(format!(
            "{} Try a targeted run with one worker, or wait for capacity.",
            summary(&b)
        ));
    }
    if event != "pre" {
        return empty();
    }
    let tool = get(&["tool_name", "toolName"]).unwrap_or("");
    let input = &v["tool_input"];
    let cmd = input["command"]
        .as_str()
        .or(input["cmd"].as_str())
        .or(v["command"].as_str())
        .unwrap_or("");
    let work = classify(tool, cmd);
    let pass = || reply(client, false, "");
    let now = Utc::now().timestamp();
    let lightweight = matches!(work, Light | Unknown);
    if lightweight
        && b.seen
            .get(client)
            .is_some_and(|t| (0..60).contains(&(now - t)))
    {
        return Some(pass());
    }
    Some(
        Book::change(dir, |book, now| {
            book.seen.insert(client.into(), now);
            if lightweight {
                return pass();
            }
            let agent = work == Agent;
            let full = book.leases.len() >= b.heavy_limit;
            let disk = work.writes()
                && (b.disk == Critical
                    || (b.disk == Constrained && book.leases.iter().any(|x| x.writes)));
            let capped = agent
                && (b.legacy_deny
                    || book.leases.iter().filter(|l| l.agent).count() >= b.subagent_limit);
            let duplicate = call.is_some()
                && sid.is_some()
                && book
                    .leases
                    .iter()
                    .any(|l| l.session == session && l.call == call);
            if duplicate {
                return pass();
            }
            let serial = if b.cpu.max(b.memory).max(b.thermal).max(b.paging) == Constrained {
                serial_hint(work, cmd.trim())
            } else {
                None
            };
            let restricted = !lightweight && (disk || full || capped || serial.is_some());
            let pause = snoozed(dir, now);
            // The older `deny_subagents_on` setting holds whatever the profile says.
            let enforced = b.profile != Profile::Advisory || (agent && b.legacy_deny);
            let deny = restricted && !pause && blocking(dir) && enforced;
            let why = if disk {
                "Storage budget reached"
            } else if capped {
                "Subagent limit reached"
            } else if full {
                "Heavy work limit reached"
            } else if serial.is_some() {
                "Parallel work adds load"
            } else {
                "Resource pressure"
            };
            let relevant = b
                .reasons
                .iter()
                .filter(|s| {
                    if disk || (work.writes() && b.disk != Comfortable && !full && !capped) {
                        s.starts_with("Disk")
                    } else {
                        !s.starts_with("Disk")
                    }
                })
                .cloned()
                .collect::<Vec<_>>()
                .join(". ");
            let message = format!(
                "Guardian · {why}. {relevant} {} {}",
                serial.unwrap_or_else(|| work.hint()),
                if deny {
                    "Do not retry automatically. Wait for recovery or a free slot."
                } else {
                    "If possible, run one job at a time."
                }
            );
            if !lightweight {
                if !deny && book.leases.len() < 128 {
                    let paired =
                        sid.is_some() && call.is_some() && input["run_in_background"] != true;
                    book.leases.push(Lease {
                        session,
                        call,
                        agent,
                        writes: work.writes(),
                        until: now + if paired { 1800 } else { 12 },
                    });
                }
                let decision = if deny {
                    "deferred"
                } else if pause {
                    "snoozed"
                } else if restricted {
                    "advised"
                } else {
                    "admitted"
                };
                book.event(client, &format!("{work:?} · {decision}"));
            }
            if deny {
                return reply(client, true, &message);
            }
            if pause
                || (!restricted && b.heavy_limit == 2 && (!work.writes() || b.disk == Comfortable))
            {
                return pass();
            }
            let id = format!("{session}/{work:?}/{why}");
            if book.last_advice.contains_key(&id) {
                return pass();
            }
            if book.last_advice.len() < 128 {
                book.last_advice.insert(id, now);
            }
            reply(client, false, &message)
        })
        .unwrap_or_else(|_| pass()),
    )
}

pub fn hook(client: &str, event: &str) {
    if !matches!(client, "cursor" | "codex" | "claude") {
        return;
    }
    let mut input = Vec::new();
    if io::stdin()
        .take(4 * 1024 * 1024)
        .read_to_end(&mut input)
        .is_err()
    {
        return;
    }
    let Ok(v) = serde_json::from_slice::<Value>(&input) else {
        return;
    };
    match evaluate(&guardian_dir(), client, event, &v) {
        Some(output) => print!("{output}"),
        None => std::process::exit(78),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escalation_and_recovery() {
        let mut b = Band::default();
        let t = Instant::now();
        for l in [Critical, Critical, Comfortable, Critical, Critical] {
            assert_eq!(b.observe(l, true, t), Comfortable)
        }
        assert_eq!(b.observe(Critical, true, t), Critical);
        assert_eq!(b.observe(Comfortable, true, t), Critical);
        assert_eq!(
            b.observe(Comfortable, true, t + std::time::Duration::from_secs(9)),
            Critical
        );
        assert_eq!(
            b.observe(Comfortable, true, t + std::time::Duration::from_secs(10)),
            Comfortable
        );
        assert_eq!(b.observe(Critical, false, t), Critical);
    }
    #[test]
    fn classification_and_workers() {
        for (cmd, w) in [
            ("cd repo && env KEY=value cargo build", Build),
            ("npx playwright test", Browser),
            ("docker compose pull", Image),
            ("go mod download", Install),
            ("python3 -m pytest", Test),
            ("npm run build", Build),
            ("git status", Light),
            ("npm test | cat", Unknown),
            ("xcodebuild clean", Light),
        ] {
            assert_eq!(classify("Bash", cmd), w)
        }
        assert!(serial_hint(Build, "cargo build -j1").is_none());
        assert!(serial_hint(Test, "cargo test -- -j1").is_some());
        assert!(serial_hint(Browser, "npx playwright test --workers=1").is_none());
    }
}
