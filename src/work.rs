//! Keeping the machine busy: run queued agent jobs while nobody is using it.
//!
//! `guardian work add` puts a job in the queue the menu bar already shows
//! (`~/.guardian/agent_queue.jsonl`). Once a person has run `guardian work on`, `guardiand`
//! starts the next job when the machine has been free for a few minutes, one at a time, as
//! a separate `guardian work run-next` process.
//!
//! The rules it keeps, because it spends money and edits code with nobody watching:
//!
//! - Off until a person turns it on in a terminal.
//! - It runs only jobs added with `guardian work add`. A prompt that a gate saved, or a
//!   note added with `guardian-queue add`, stays a note.
//! - A job works in a git worktree of its own, never in the folder a person has open.
//! - It passes no flag that skips permission checks: the agent may edit files in its
//!   worktree, and may run what the person's own settings already allow.
//! - Limits on the jobs in a day, and on the time and cost of each.
//! - A job stays in the queue until it succeeds. One that fails is marked and skipped, not
//!   tried again and again.

use crate::classifier::PressureLevel;
use crate::config::QueueConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::io::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Exit codes of `guardian work run-next`.
pub const EXIT_NOTHING: i32 = 3;
/// How long the machine has to be free again after a job before the next one starts.
const BETWEEN_JOBS: Duration = Duration::from_secs(60);
/// A session that says it is working but has done nothing for this long has gone away.
/// Long, because a session is only heard from when a step ends, and a build is one step.
const WORKING_MINUTES: u32 = 60;
/// How often the daemon looks up agents and the queue.
const LOOK_EVERY: Duration = Duration::from_secs(30);
/// Never start work in the daemon's first minutes, which are usually login.
const STARTUP_GRACE: Duration = Duration::from_secs(5 * 60);
/// After a start that ran no job, wait before another.
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);
/// Say that the queue is empty no more often than this.
const SAY_EMPTY_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// A job that fails this fast did no work: a plan limit or an outage looks like this.
const QUICK_FAILURE_SECS: i64 = 60;
const AUTH_LIMIT: Duration = Duration::from_secs(30);

/// Set by a signal, so that a runner that is told to end takes its job with it.
static ENDING: AtomicBool = AtomicBool::new(false);

extern "C" fn end(_signal: libc::c_int) {
    ENDING.store(true, Ordering::SeqCst);
}

/// The files this uses, under one folder so that tests have their own.
#[derive(Clone, Debug)]
pub struct Work {
    dir: PathBuf,
}

/// One finished job, a line of `work_runs.jsonl`.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Run {
    pub id: String,
    pub title: String,
    pub folder: String,
    pub worktree: String,
    pub started_at: String,
    pub ended_at: String,
    pub ok: bool,
    /// Why it failed; empty when it did not.
    #[serde(default)]
    pub why: String,
    pub log: String,
}

/// A job as the queue holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: String,
    pub title: String,
    pub body: String,
    pub folder: PathBuf,
    /// Why the last try failed.
    pub failed: Option<String>,
    /// Being run now, or it was when its runner died.
    pub started: bool,
}

/// What a runner did.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Nothing ran, and why.
    Nothing(String),
    Done(String),
    Failed(String),
}

impl Default for Work {
    fn default() -> Self {
        Self { dir: crate::config::guardian_dir() }
    }
}

/// A held `flock`; dropping it lets go.
struct Lock(#[allow(dead_code)] fs::File);

fn lock(path: &Path, wait: bool) -> io::Result<Lock> {
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let how = libc::LOCK_EX | if wait { 0 } else { libc::LOCK_NB };
    // SAFETY: the descriptor belongs to `file`, which outlives the call.
    if unsafe { libc::flock(file.as_raw_fd(), how) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Lock(file))
}

const CUT_OFF: &str = "it was cut off before it finished";

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// Read a queue line as a job Guardian may run. `None` for a note.
fn job(line: &str) -> Option<Job> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("run") != Some(&Value::Bool(true)) {
        return None;
    }
    let job = Job {
        id: text(&v, "id"),
        title: text(&v, "title"),
        body: text(&v, "body"),
        folder: PathBuf::from(text(&v, "workspace_path")),
        failed: v.get("failed").and_then(Value::as_str).map(str::to_string),
        started: v.get("started_at").is_some(),
    };
    // The id names a worktree and a log file.
    let plain = job.id.len() >= 8 && job.id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    (plain && !job.body.trim().is_empty() && job.folder.is_absolute()).then_some(job)
}

fn new_id() -> io::Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn short(id: &str) -> &str {
    &id[..id.len().min(8)]
}

impl Work {
    pub fn at(dir: &Path) -> Self {
        Self { dir: dir.to_path_buf() }
    }

    fn queue(&self) -> PathBuf {
        self.dir.join("agent_queue.jsonl")
    }

    fn marker(&self) -> PathBuf {
        self.dir.join("work_on")
    }

    fn paused(&self) -> PathBuf {
        self.dir.join("work_paused")
    }

    /// Whether a person has turned it on. A symlink is not an opt-in.
    pub fn is_on(&self) -> bool {
        fs::symlink_metadata(self.marker()).is_ok_and(|m| m.is_file())
    }

    /// Something a person has to fix before any job can run.
    pub fn why_paused(&self) -> Option<String> {
        fs::read_to_string(self.paused()).ok().map(|s| s.trim().to_string())
    }

    pub fn turn_on(&self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        if fs::symlink_metadata(self.marker()).is_ok_and(|m| !m.is_file()) {
            fs::remove_file(self.marker())?;
        }
        // The PATH of the terminal this is run in finds a `claude` that the daemon's would
        // not (nvm, Volta, a prefix of one's own).
        let path = std::env::var("PATH").unwrap_or_default();
        fs::write(self.marker(), format!("{}\n{path}\n", now()))?;
        remove_if_there(&self.paused())
    }

    pub fn turn_off(&self) -> io::Result<()> {
        remove_if_there(&self.marker())
    }

    fn lines(&self) -> io::Result<Vec<String>> {
        match fs::read_to_string(self.queue()) {
            Ok(all) => Ok(all.lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    /// Change the queue under the lock `guardian-queue.sh` also takes. Lines this does not
    /// understand pass through `change` as they are.
    fn edit<T>(&self, change: impl FnOnce(&mut Vec<String>) -> T) -> io::Result<T> {
        fs::create_dir_all(&self.dir)?;
        let _lock = lock(&self.dir.join("agent_queue.jsonl.lock"), true)?;
        let before = self.lines()?;
        let mut lines = before.clone();
        let out = change(&mut lines);
        if lines != before {
            let tmp = self.dir.join("agent_queue.jsonl.tmp");
            let _ = fs::remove_file(&tmp);
            let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
            for line in &lines {
                writeln!(file, "{line}")?;
            }
            file.sync_all()?;
            fs::rename(&tmp, self.queue())?;
        }
        Ok(out)
    }

    pub fn jobs(&self) -> io::Result<Vec<Job>> {
        Ok(self.lines()?.iter().filter_map(|l| job(l)).collect())
    }

    /// The jobs that can be started, in order.
    pub fn ready(&self) -> usize {
        self.jobs().unwrap_or_default().iter().filter(|j| j.failed.is_none()).count()
    }

    pub fn add(&self, folder: &Path, title: Option<&str>, body: &str) -> Result<Job, String> {
        let body = body.trim();
        if body.is_empty() {
            return Err("say what the job is".to_string());
        }
        let top = Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(["rev-parse", "--show-toplevel"])
            .output()
            .map_err(|e| format!("git could not be run: {e}"))?;
        let has_commit = Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(["rev-parse", "--verify", "--quiet", "HEAD"])
            .output()
            .is_ok_and(|o| o.status.success());
        if !top.status.success() || !has_commit {
            return Err(format!(
                "{} is not in a git repository with a commit: a job works in a git worktree of its own",
                folder.display()
            ));
        }
        let folder = String::from_utf8_lossy(&top.stdout).trim_end_matches('\n').to_string();
        if !cfg!(test) && !trusted(Path::new(&folder)) {
            return Err(format!(
                "you have not told Claude Code that you trust {folder}: run `claude` there once and answer its question"
            ));
        }
        let first: String = body.lines().next().unwrap_or_default().trim().chars().take(80).collect();
        let record = json!({
            "id": new_id().map_err(|e| e.to_string())?,
            "enqueued_at": now(),
            "title": title.map(str::trim).filter(|t| !t.is_empty()).unwrap_or(&first),
            "body": body,
            "source": "work",
            "workspace_path": folder,
            "run": true,
        })
        .to_string();
        let added = job(&record).ok_or("the job could not be saved")?;
        self.edit(|lines| lines.push(record)).map_err(|e| e.to_string())?;
        Ok(added)
    }

    /// Apply `change` to the one job whose id starts with `id`.
    fn with_job(&self, id: &str, change: impl FnOnce(&mut Vec<String>, usize)) -> Result<Job, String> {
        self.edit(|lines| {
            let found: Vec<(usize, Job)> = lines
                .iter()
                .enumerate()
                .filter_map(|(i, l)| Some((i, job(l)?)))
                .filter(|(_, j)| !id.is_empty() && j.id.starts_with(id))
                .collect();
            match found.as_slice() {
                [] => Err(format!("no job {id} (see: guardian work list)")),
                [(at, job)] => {
                    change(lines, *at);
                    Ok(job.clone())
                }
                _ => Err(format!("more than one job starts with {id}")),
            }
        })
        .map_err(|e| e.to_string())?
    }

    /// A job being run is not removed: its runner would carry on regardless.
    pub fn remove(&self, id: &str) -> Result<Job, String> {
        let running = self.running();
        let mut busy = false;
        let removed = self.with_job(id, |lines, at| {
            busy = running && job(&lines[at]).is_some_and(|j| j.started);
            if !busy {
                lines.remove(at);
            }
        })?;
        if busy {
            return Err("that job is running; stop it first: guardian work stop".to_string());
        }
        Ok(removed)
    }

    pub fn retry(&self, id: &str) -> Result<Job, String> {
        self.with_job(id, |lines, at| set(&mut lines[at], "failed", None))
    }

    /// Whether a runner holds the run lock now.
    pub fn running(&self) -> bool {
        lock(&self.dir.join("work_run.lock"), false)
            .is_err_and(|e| e.raw_os_error() == Some(libc::EWOULDBLOCK))
    }

    /// Finished jobs, oldest first.
    pub fn runs(&self) -> Vec<Run> {
        fs::read_to_string(self.dir.join("work_runs.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// Jobs started on the local day `day` (`YYYY-MM-DD`).
    pub fn runs_on(&self, day: &str) -> usize {
        self.runs()
            .iter()
            .filter(|r| {
                chrono::DateTime::parse_from_rfc3339(&r.started_at)
                    .is_ok_and(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string() == day)
            })
            .count()
    }

    /// Ask the running job to stop. Its worktree is left as it is.
    pub fn stop(&self) -> Result<bool, String> {
        if !self.running() {
            return Ok(false);
        }
        let pid = self.live_job().ok_or("the job is still starting; try again in a moment")?;
        // SAFETY: signals the job's own process group.
        if unsafe { libc::killpg(pid, libc::SIGTERM) } != 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        Ok(true)
    }

    /// The process group of the job that was last started, if it is still that process: a
    /// pid alone may by now belong to something else.
    fn live_job(&self) -> Option<i32> {
        let saved = fs::read_to_string(self.dir.join("work_run.pid")).ok()?;
        let (pid, born) = saved.split_once('\n')?;
        let pid: i32 = pid.parse().ok().filter(|p| *p > 1)?;
        (born_at(pid).as_deref() == Some(born)).then_some(pid)
    }

    fn record(&self, run: &Run) -> io::Result<()> {
        let mut history = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(self.dir.join("work_runs.jsonl"))?;
        writeln!(history, "{}", serde_json::to_string(run)?)
    }

    /// Whether the last two runs both failed at once, which says more about Claude Code
    /// than about the jobs.
    fn failing_at_once(&self) -> bool {
        let runs = self.runs();
        let quick = |r: &Run| {
            let at = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok();
            !r.ok
                && r.why.starts_with("claude exited")
                && at(&r.started_at).zip(at(&r.ended_at)).is_some_and(|(a, b)| (b - a).num_seconds() < QUICK_FAILURE_SECS)
        };
        runs.len() >= 2 && runs[runs.len() - 2..].iter().all(quick)
    }

    /// Where a try at a job works and what it is called. A retry gets a new worktree and
    /// log: the earlier ones may hold work worth reading.
    fn name(&self, job: &Job) -> String {
        match self.runs().iter().filter(|r| r.id == job.id).count() {
            0 => format!("guardian-{}", short(&job.id)),
            n => format!("guardian-{}-{}", short(&job.id), n + 1),
        }
    }

    fn run_record(&self, job: &Job, name: &str, started_at: String, why: String) -> Run {
        Run {
            id: job.id.clone(),
            title: job.title.clone(),
            folder: job.folder.display().to_string(),
            worktree: job.folder.join(".claude/worktrees").join(name).display().to_string(),
            started_at,
            ended_at: now(),
            ok: why.is_empty(),
            why,
            log: self.dir.join("work_logs").join(format!("{name}.log")).display().to_string(),
        }
    }

    /// Take the next job, marking it started. A job still marked from an earlier run lost
    /// its runner (a restart, a crash); it is marked failed and left for a person.
    fn take(&self) -> io::Result<Option<Job>> {
        let mut cut_off = Vec::new();
        let next = self.edit(|lines| {
            for line in lines.iter_mut() {
                if let Some(lost) = job(line).filter(|j| j.started) {
                    let at = serde_json::from_str(line).map(|v: Value| text(&v, "started_at"));
                    cut_off.push((lost, at.unwrap_or_default()));
                    set(line, "started_at", None);
                    set(line, "failed", Some(CUT_OFF));
                }
            }
            let next = lines.iter_mut().find(|l| job(l).is_some_and(|j| j.failed.is_none()))?;
            let taken = job(next);
            set(next, "started_at", Some(&now()));
            taken
        })?;
        for (lost, at) in cut_off {
            let name = self.name(&lost);
            self.record(&self.run_record(&lost, &name, at, CUT_OFF.to_string()))?;
        }
        Ok(next)
    }

    /// Run the next job to its end.
    pub fn run_next(&self, cfg: &QueueConfig) -> Result<Outcome, String> {
        let err = |e: io::Error| e.to_string();
        fs::create_dir_all(&self.dir).map_err(err)?;
        let Ok(_running) = lock(&self.dir.join("work_run.lock"), false) else {
            return Ok(Outcome::Nothing("another job is running".to_string()));
        };
        ENDING.store(false, Ordering::SeqCst);
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            // SAFETY: the handler only stores to an atomic.
            unsafe { libc::signal(signal, end as extern "C" fn(libc::c_int) as libc::sighandler_t) };
        }
        // A runner that was killed outright leaves its agent going, with nobody to hold it
        // to its limits.
        if let Some(orphan) = self.live_job() {
            // SAFETY: the group was created for the job, and is still the same process.
            unsafe { libc::killpg(orphan, libc::SIGTERM) };
        }
        let _ = fs::remove_file(self.dir.join("work_run.pid"));
        if self.ready() == 0 {
            return Ok(Outcome::Nothing("no job is waiting".to_string()));
        }
        let path = self.tool_path();
        let ready = Command::new("claude")
            .args(["auth", "status"])
            .env("PATH", &path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn();
        let problem = match ready {
            Err(_) => Some("the claude command was not found"),
            Ok(mut asked) => {
                let group = asked.id() as i32;
                match wait(&mut asked, group, AUTH_LIMIT) {
                    Ok(()) => None,
                    Err(_) if ENDING.load(Ordering::SeqCst) => {
                        return Ok(Outcome::Nothing("it was stopped".to_string()))
                    }
                    Err(_) => Some("Claude Code is signed out, or did not answer: run `claude auth login`"),
                }
            }
        };
        if let Some(why) = problem {
            fs::write(self.paused(), why).map_err(err)?;
            return Ok(Outcome::Nothing(why.to_string()));
        }
        remove_if_there(&self.paused()).map_err(err)?;

        let Some(job) = self.take().map_err(err)? else {
            return Ok(Outcome::Nothing("no job is waiting".to_string()));
        };
        let started_at = now();
        let logs = self.dir.join("work_logs");
        fs::create_dir_all(&logs).map_err(err)?;
        let name = self.name(&job);
        let log = logs.join(format!("{name}.log"));
        let result = self.run_job(&job, &name, &log, &path, cfg);
        let _ = fs::remove_file(self.dir.join("work_run.pid"));

        let why = result.err().unwrap_or_default();
        let run = self.run_record(&job, &name, started_at, why.clone());
        self.record(&run).map_err(err)?;
        self.edit(|lines| {
            let Some(at) = lines.iter().position(|l| crate::work::job(l).is_some_and(|j| j.id == job.id)) else {
                return;
            };
            if why.is_empty() {
                lines.remove(at);
            } else {
                set(&mut lines[at], "started_at", None);
                set(&mut lines[at], "failed", Some(&why));
            }
        })
        .map_err(err)?;
        if self.failing_at_once() {
            fs::write(self.paused(), "two jobs in a row failed at once; see `guardian work log`").map_err(err)?;
        }
        Ok(if run.ok { Outcome::Done(job.title) } else { Outcome::Failed(format!("{}: {why}", job.title)) })
    }

    fn run_job(&self, job: &Job, name: &str, log: &Path, path: &str, cfg: &QueueConfig) -> Result<(), String> {
        let open = || {
            fs::OpenOptions::new().create(true).append(true).mode(0o600).open(log).map_err(|e| e.to_string())
        };
        let scratch = crate::scratch::Scratch::new().ok();
        let mut command = Command::new("claude");
        command.env_remove("GUARDIAN_SCRATCH");
        if let Some(dir) = &scratch {
            command.env("GUARDIAN_SCRATCH",dir.path());
        }
        let mut child = command
            .args(["--print", "--worktree", name, "--permission-mode", "acceptEdits"])
            .arg("--max-budget-usd")
            .arg(cfg.max_usd_per_job.to_string())
            .current_dir(&job.folder)
            .env("PATH", path)
            .stdin(Stdio::piped())
            .stdout(open()?)
            .stderr(open()?)
            // Its own group, so that stopping it also stops what it started.
            .process_group(0)
            .spawn()
            .map_err(|e| format!("claude could not be started in {}: {e}", job.folder.display()))?;
        let pid = child.id() as i32;
        let born = born_at(pid).unwrap_or_default();
        let _ = fs::write(self.dir.join("work_run.pid"), format!("{pid}\n{born}"));
        // On mains power the machine must not go to sleep under a job; on battery it may.
        let mut awake = Command::new("/usr/bin/caffeinate")
            .args(["-s", "-w", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok();
        // The prompt goes in on stdin: as an argument it would show in `ps`, and one that
        // starts with a dash would be read as an option. From a thread, because a child
        // that never reads would otherwise hold this up past the time limit.
        let stdin = child.stdin.take();
        let body = job.body.clone();
        std::thread::spawn(move || {
            if let Some(mut pipe) = stdin {
                let _ = pipe.write_all(body.as_bytes());
            }
        });
        let ended = wait(&mut child, pid, Duration::from_secs(cfg.max_job_minutes.max(1).saturating_mul(60)));
        if let Some(awake) = &mut awake {
            let _ = awake.kill();
            let _ = awake.wait();
        }
        if let Some(dir) = scratch {
            dir.finish(pid, ended.is_ok());
        }
        ended
    }
}

fn wait(child: &mut Child, group: i32, limit: Duration) -> Result<(), String> {
    match wait_code(child, group, limit)? {
        0 => Ok(()),
        code => Err(format!("claude exited with status {code}")),
    }
}

/// A normal nonzero exit is evidence for comparisons and a failure for queued jobs.
fn wait_code(child: &mut Child, group: i32, limit: Duration) -> Result<i32, String> {
    use std::os::unix::process::ExitStatusExt;
    let started = Instant::now();
    // SAFETY (both calls): signals only the group this process created for the job.
    let signal = |sig| unsafe { libc::killpg(group, sig) };
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // Anything the agent left running goes with it.
                signal(libc::SIGTERM);
                return match (status.code(), status.signal()) {
                    (Some(code), _) => Ok(code),
                    (_, Some(_)) => Err("it was stopped".to_string()),
                    _ => Err("process ended without a status".to_string()),
                };
            }
            Ok(None) if ENDING.load(Ordering::SeqCst) => {
                signal(libc::SIGTERM);
                std::thread::sleep(Duration::from_secs(2));
                signal(libc::SIGKILL);
                let _ = child.wait();
                return Err("it was stopped".to_string());
            }
            Ok(None) if started.elapsed() >= limit => {
                signal(libc::SIGTERM);
                std::thread::sleep(Duration::from_secs(5));
                signal(libc::SIGKILL);
                let _ = child.wait();
                return Err(format!("it was stopped at the {} second limit", limit.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Set a field of a queue line, or drop it, and leave the other fields alone.
fn set(line: &mut String, key: &str, value: Option<&str>) {
    if let Ok(Value::Object(mut fields)) = serde_json::from_str::<Value>(line) {
        match value {
            Some(v) => fields.insert(key.to_string(), v.into()),
            None => fields.remove(key),
        };
        *line = Value::Object(fields).to_string();
    }
}

fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// When a process started, as `ps` words it.
fn born_at(pid: i32) -> Option<String> {
    let out = Command::new("/bin/ps").args(["-o", "lstart=", "-p", &pid.to_string()]).output().ok()?;
    let born = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!born.is_empty()).then_some(born)
}

/// Whether the person has told Claude Code they trust this folder or one it is in. A job
/// runs with `--print`, which does not ask, and a repository can carry settings and hooks
/// of its own.
fn trusted(folder: &Path) -> bool {
    let Some(home) = dirs::home_dir() else { return false };
    let Ok(all) = fs::read_to_string(home.join(".claude.json")) else { return false };
    let Ok(settings) = serde_json::from_str::<Value>(&all) else { return false };
    folder.ancestors().any(|f| settings["projects"][f.to_string_lossy().as_ref()]["hasTrustDialogAccepted"] == true)
}

/// Seconds since the keyboard, mouse or trackpad was last used. `None` when unknown.
fn hands_off_secs() -> Option<u64> {
    let out = Command::new("/usr/sbin/ioreg").args(["-c", "IOHIDSystem", "-r", "-d", "1"]).output().ok()?;
    hid_idle(&String::from_utf8_lossy(&out.stdout))
}

fn hid_idle(ioreg: &str) -> Option<u64> {
    let line = ioreg.lines().find(|l| l.contains("\"HIDIdleTime\""))?;
    let nanos: u64 = line.rsplit('=').next()?.trim().parse().ok()?;
    Some(nanos / 1_000_000_000)
}

impl Work {
    /// launchd gives the daemon a short PATH; add the places `claude` is installed to.
    fn tool_path(&self) -> String {
        let mut dirs: Vec<String> = std::env::var("PATH").unwrap_or_default().split(':').map(str::to_string).collect();
        if let Some(path) = fs::read_to_string(self.marker()).ok().as_deref().and_then(|s| s.lines().nth(1)) {
            dirs.extend(path.split(':').filter(|d| d.starts_with('/')).map(str::to_string));
        }
        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join(".local/bin").display().to_string());
            dirs.push(home.join(".claude/local").display().to_string());
        }
        dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(str::to_string));
        let mut seen = std::collections::HashSet::new();
        dirs.retain(|d| !d.is_empty() && seen.insert(d.clone()));
        dirs.join(":")
    }
}

/// Agent sessions at work now, in any client whose Guardian hooks are installed. `None`
/// when that cannot be told, which must not be read as nobody.
pub fn agents_working() -> Option<u32> {
    let db = crate::session_db::db_path();
    // sqlite3 would make an empty one.
    if !db.is_file() {
        return None;
    }
    let sql = format!(
        "SELECT count(*) FROM sessions WHERE state='working' \
         AND last_activity_at > datetime('now','-{WORKING_MINUTES} minutes');"
    );
    let out = Command::new("sqlite3")
        // Not -readonly: that cannot open a WAL database whose -wal and -shm files are gone,
        // and some builds of sqlite3 remove them each time they close it.
        .args(["-cmd", ".timeout 500"])
        .arg(db)
        .arg(sql)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

fn on_battery() -> bool {
    Command::new("/usr/bin/pmset")
        .args(["-g", "batt"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("'Battery Power'"))
}

fn notify(message: &str) {
    // The message is an argument, not part of the script, so a title cannot add to it.
    let _ = Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv", "-e", "display notification (item 1 of argv) with title \"Guardian\"", "-e", "end run"])
        .arg(message)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Whether load leaves room for one more agent.
fn has_room(cfg: &QueueConfig, pressure: PressureLevel, cpu: f64) -> bool {
    let highest = if cfg.start_at == "clear" { PressureLevel::Clear } else { PressureLevel::Strained };
    pressure <= highest && cpu < cfg.idle_cpu_percent
}

pub mod compare;

/// The `work` block of `state.json`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct WorkState {
    pub on: bool,
    /// Jobs that can be started.
    pub waiting: usize,
    pub running: bool,
    /// Agent sessions at work, `null` when unknown.
    pub agents_working: Option<u32>,
    /// Nobody has touched the keyboard, mouse or trackpad for `idle_minutes`.
    pub away: bool,
    /// How long there has been room and nobody using it.
    pub free_seconds: u64,
    /// Additional quiet time required before automatically starting another job.
    #[serde(default)]
    pub recovery_seconds: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused: Option<String>,
}

/// How the time since the last sample was spent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// An agent was at work.
    Agent,
    /// There was room for one, none was, and nobody was at the machine.
    Free,
    /// Neither: load was too high, or it cannot be told.
    Other,
}

/// Local to this daemon and Mac. Only a completed automatic job changes the
/// delay. Many critical samples within one job count as a single observation.
#[derive(Default)]
struct Recovery {
    critical: bool,
    steps: u8,
}

impl Recovery {
    fn observe(&mut self, pressure: PressureLevel) {
        self.critical |= pressure == PressureLevel::Critical;
    }

    fn finish(&mut self, ran: bool, succeeded: bool) {
        if ran && self.critical {
            self.steps = (self.steps + 1).min(4);
        } else if ran && succeeded {
            self.steps = self.steps.saturating_sub(1);
        }
        self.critical = false;
    }

    fn delay(&self, step: u64) -> Duration {
        Duration::from_secs(step.min(300) * u64::from(self.steps))
    }
}

/// The daemon's side: watches for free time and starts jobs in it.
pub struct KeepBusy {
    work: Work,
    daemon_started: Instant,
    cpu: Option<f64>,
    looked: Option<Instant>,
    free_since: Option<Instant>,
    runner: Option<Child>,
    recovery: Recovery,
    last_start: Option<Instant>,
    /// A job ended and nobody has used the machine since: the next needs no long wait.
    just_ran: bool,
    said_empty: Option<Instant>,
    pub state: WorkState,
}

impl KeepBusy {
    pub fn new() -> Self {
        Self {
            work: Work::default(),
            daemon_started: Instant::now(),
            cpu: None,
            looked: None,
            free_since: None,
            runner: None,
            recovery: Recovery::default(),
            last_start: None,
            just_ran: false,
            said_empty: None,
            state: WorkState::default(),
        }
    }

    /// Call once per sample, `secs` after the last. Says how the time was spent.
    pub fn tick(&mut self, cfg: &QueueConfig, pressure: PressureLevel, cpu: f64, secs: f64, disk_room: bool) -> Use {
        // Averaged over about a minute: one busy sample is not somebody at work.
        let weight = (secs / 60.0).clamp(0.05, 1.0);
        let cpu = self.cpu.map_or(cpu, |was| was + (cpu - was) * weight);
        self.cpu = Some(cpu);

        if cfg.recovery_step_seconds == 0 {
            self.recovery = Recovery::default();
        } else if self.runner.is_some() {
            self.recovery.observe(pressure);
        }
        if let Some(Ok(Some(status))) = self.runner.as_mut().map(Child::try_wait) {
            self.runner = None;
            self.just_ran = status.code() != Some(EXIT_NOTHING);
            self.recovery.finish(self.just_ran, status.success());
            self.free_since = None;
            self.looked = None;
        }
        if self.looked.is_none_or(|t| t.elapsed() >= LOOK_EVERY) {
            self.looked = Some(Instant::now());
            self.state.on = self.work.is_on();
            self.state.running = self.work.running();
            self.state.waiting = self.work.ready();
            self.state.paused = self.work.why_paused();
            self.state.agents_working = agents_working();
            let wait = cfg.idle_minutes.saturating_mul(60);
            self.state.away = !cfg.wait_until_away || hands_off_secs().is_some_and(|s| s >= wait);
        }

        let agents = self.state.agents_working;
        let used = if self.state.running || agents.is_some_and(|n| n > 0) {
            Use::Agent
        } else if disk_room && agents == Some(0) && self.state.away && has_room(cfg, pressure, cpu) {
            Use::Free
        } else {
            Use::Other
        };
        if used != Use::Free {
            self.free_since = None;
            if !self.state.away || (used == Use::Agent && !self.state.running) {
                self.just_ran = false;
            }
        } else if self.free_since.is_none() {
            self.free_since = Some(Instant::now());
        }
        let free = self.free_since.map(|t| t.elapsed()).unwrap_or_default();
        self.state.free_seconds = free.as_secs();

        let wanted = if self.just_ran { BETWEEN_JOBS } else { Duration::from_secs(cfg.idle_minutes.saturating_mul(60)) };
        let recovery = self.recovery.delay(cfg.recovery_step_seconds);
        self.state.recovery_seconds = recovery.as_secs();
        if used == Use::Free
            && self.state.on
            && self.runner.is_none()
            && self.state.paused.is_none()
            && free >= wanted.saturating_add(recovery)
            && self.daemon_started.elapsed() >= STARTUP_GRACE
        {
            self.fill(cfg, free);
        }
        used
    }

    /// There is free time and permission to use it: start a job, or say there is none.
    fn fill(&mut self, cfg: &QueueConfig, free: Duration) {
        if self.state.waiting == 0 {
            if self.said_empty.is_none_or(|t| t.elapsed() >= SAY_EMPTY_EVERY) {
                self.said_empty = Some(Instant::now());
                notify(&format!(
                    "This Mac has been free for {} min and no job is waiting. Add one: guardian work add",
                    free.as_secs() / 60
                ));
            }
            return;
        }
        let gap = if self.just_ran { BETWEEN_JOBS } else { RETRY_AFTER };
        if self.last_start.is_some_and(|t| t.elapsed() < gap) {
            return;
        }
        self.last_start = Some(Instant::now());
        self.just_ran = false;
        if self.work.runs_on(&crate::stats::today_key()) >= cfg.max_jobs_per_day as usize || on_battery() {
            return;
        }
        let Some(guardian) = beside_this("guardian") else { return };
        // A group of its own, so that updating Guardian does not end a job half way.
        self.runner = Command::new(guardian)
            .args(["work", "run-next", "--notify"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .ok();
        if self.runner.is_some() {
            self.state.running = true;
            eprintln!("[guardiand] free for {} min: started the next queued job", free.as_secs() / 60);
        }
    }
}

fn beside_this(name: &str) -> Option<PathBuf> {
    let path = std::env::current_exe().ok()?.parent()?.join(name);
    path.is_file().then_some(path)
}

/// Tell a person how a job started by the daemon ended.
pub fn notify_outcome(outcome: &Outcome) {
    match outcome {
        // Another job got there first, or the queue emptied: nothing for a person to do.
        Outcome::Nothing(_) if Work::default().why_paused().is_none() => {}
        Outcome::Nothing(why) => notify(&format!("Queued work is paused: {why}. Then: guardian work on")),
        Outcome::Done(title) => notify(&format!("Finished: {title}. See: guardian work log")),
        Outcome::Failed(what) => notify(&format!("Did not finish: {what}. See: guardian work log")),
    }
}

/// Whether the log file is worth pointing at.
pub fn has_output(log: &str) -> bool {
    fs::metadata(log).is_ok_and(|m| m.size() > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use PressureLevel::{Clear, Critical, Strained};

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("guardian-work-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(dir).unwrap()
    }

    fn repo(dir: &Path) -> PathBuf {
        let repo = dir.join("repo");
        fs::create_dir_all(repo.join("sub")).unwrap();
        let git = |args: &[&str]| {
            let ok = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(ok.status.success(), "{ok:?}");
        };
        git(&["init", "-q"]);
        git(&["commit", "-q", "--allow-empty", "-m", "first"]);
        repo
    }

    #[test]
    fn a_job_needs_a_repository_and_a_prompt() {
        let dir = temp("add");
        let work = Work::at(&dir.join("g"));
        assert!(work.add(&dir, None, "do it").unwrap_err().contains("git repository"));
        let repo = repo(&dir);
        assert!(work.add(&repo, None, "  \n").is_err());
        let job = work.add(&repo.join("sub"), None, "Fix the test\nand more").unwrap();
        assert_eq!((job.title.as_str(), job.folder.as_path()), ("Fix the test", repo.as_path()));
        assert_eq!(work.ready(), 1);
        assert_eq!(fs::metadata(work.queue()).unwrap().mode() & 0o777, 0o600);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn notes_and_lines_it_cannot_read_are_never_run_and_never_lost() {
        let dir = temp("notes");
        let work = Work::at(&dir);
        let notes = "{\"id\":\"aaaaaaaa\",\"title\":\"n\",\"body\":\"rm\",\"workspace_path\":\"/tmp\",\"source\":\"blocked_submit\"}\nnot json\n\
                     {\"id\":\"../../../x\",\"title\":\"n\",\"body\":\"b\",\"workspace_path\":\"/tmp\",\"run\":true}\n";
        fs::write(work.queue(), notes).unwrap();
        assert_eq!(work.ready(), 0);
        assert_eq!(work.take().unwrap(), None);
        let job = work.add(&repo(&dir), None, "x").unwrap();
        assert_eq!(work.take().unwrap().unwrap().id, job.id);
        work.remove(&job.id).unwrap();
        assert_eq!(fs::read_to_string(work.queue()).unwrap(), notes);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_job_that_lost_its_runner_is_marked_not_repeated() {
        let dir = temp("lost");
        let work = Work::at(&dir);
        let repo = repo(&dir);
        let first = work.add(&repo, None, "one").unwrap();
        let second = work.add(&repo, None, "two").unwrap();
        assert_eq!(work.take().unwrap().unwrap().id, first.id);
        assert_eq!(work.take().unwrap().unwrap().id, second.id);
        assert!(work.jobs().unwrap()[0].failed.as_deref().unwrap().contains("cut off"));
        assert_eq!(work.runs().len(), 1, "and it is in the log");
        assert!(work.name(&first).ends_with("-2"), "so a retry gets a worktree of its own");
        work.retry(&first.id[..8]).unwrap();
        assert_eq!(work.take().unwrap().unwrap().id, first.id);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn only_one_runner_and_only_a_real_file_turns_it_on() {
        let dir = temp("lock");
        let work = Work::at(&dir);
        assert!(!work.running());
        let held = lock(&dir.join("work_run.lock"), false).unwrap();
        assert!(work.running());
        assert!(matches!(work.run_next(&QueueConfig::default()), Ok(Outcome::Nothing(_))));
        drop(held);
        // A process that another test starts at this moment holds a copy of the lock until it execs.
        let give_up = std::time::Instant::now() + Duration::from_secs(5);
        while work.running() && std::time::Instant::now() < give_up {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!work.running());
        std::os::unix::fs::symlink("/etc/hosts", work.marker()).unwrap();
        assert!(!work.is_on());
        work.turn_on().unwrap();
        assert!(work.is_on());
        work.turn_off().unwrap();
        assert!(!work.is_on());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn pressure_extends_only_this_macs_quiet_time_and_clean_runs_restore_it() {
        let mut recovery = Recovery::default();
        recovery.observe(PressureLevel::Critical);
        recovery.finish(false, false);
        assert_eq!(recovery.delay(60), Duration::ZERO);
        for _ in 0..2 {
            recovery.observe(PressureLevel::Critical);
        }
        recovery.finish(true, true);
        assert_eq!(recovery.delay(60).as_secs(), 60);
        assert_eq!(Recovery::default().delay(60), Duration::ZERO);
        for _ in 0..10 {
            recovery.observe(PressureLevel::Critical);
            recovery.finish(true, false);
        }
        assert_eq!(recovery.delay(u64::MAX).as_secs(), 1200);
        assert_eq!(recovery.delay(0), Duration::ZERO);
        recovery.finish(true, false);
        assert_eq!(recovery.delay(60).as_secs(), 240);
        for _ in 0..5 {
            recovery.observe(PressureLevel::Clear);
            recovery.finish(true, true);
        }
        assert_eq!(recovery.delay(60), Duration::ZERO);
    }

    #[test]
    fn room_means_quiet_cpu_and_pressure_no_higher_than_asked() {
        let cfg = QueueConfig::default();
        assert!(has_room(&cfg, Clear, 10.0));
        assert!(has_room(&cfg, Strained, 10.0));
        assert!(!has_room(&cfg, Critical, 10.0));
        assert!(!has_room(&cfg, Clear, 80.0));
        let careful = QueueConfig { start_at: "clear".into(), ..cfg };
        assert!(!has_room(&careful, Strained, 10.0));
    }

    #[test]
    fn two_quick_failures_in_a_row_pause_the_queue() {
        let dir = temp("quick");
        let work = Work::at(&dir);
        let run = |secs: u32, why: &str| {
            work.record(&Run {
                id: "a".into(), title: "t".into(), folder: "/r".into(), worktree: "/w".into(),
                started_at: "2026-01-01T10:00:00Z".into(),
                ended_at: format!("2026-01-01T10:{:02}:{:02}Z", secs / 60, secs % 60),
                ok: why.is_empty(), why: why.into(), log: "/l".into(),
            })
            .unwrap();
            work.failing_at_once()
        };
        assert!(!run(3, "claude exited with status 1"));
        assert!(!run(600, "claude exited with status 1"));
        assert!(!run(3, "claude exited with status 1"));
        assert!(!run(3, "it was stopped"));
        assert!(!run(3, "claude exited with status 1"));
        assert!(run(3, "claude exited with status 1"));
        assert!(!run(3, ""));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_saved_pid_counts_only_while_it_is_the_same_process() {
        let dir = temp("pid");
        let work = Work::at(&dir);
        let me = std::process::id() as i32;
        fs::write(dir.join("work_run.pid"), format!("{me}\n{}", born_at(me).unwrap())).unwrap();
        assert_eq!(work.live_job(), Some(me));
        fs::write(dir.join("work_run.pid"), format!("{me}\nThu Jan  1 00:00:00 1970")).unwrap();
        assert_eq!(work.live_job(), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn reads_how_long_hands_have_been_off() {
        assert_eq!(hid_idle("  \"HIDIdleTime\" = 65000000000\n"), Some(65));
        assert_eq!(hid_idle("nothing"), None);
    }

    #[test]
    fn a_job_past_its_limit_is_ended_with_everything_it_started() {
        let mut child = Command::new("/bin/sh").args(["-c", "sleep 60 & sleep 60"]).process_group(0).spawn().unwrap();
        let group = child.id() as i32;
        let why = wait(&mut child, group, Duration::from_millis(300)).unwrap_err();
        assert!(why.contains("limit"), "{why}");
        // SAFETY: signal 0 only asks whether the group is still there.
        assert_ne!(unsafe { libc::killpg(group, 0) }, 0);
    }
}
