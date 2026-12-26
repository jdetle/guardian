//! One explicit local check. No queue entry, uploaded data or global opt-in.
use super::{ENDING, Work, WorkState, end, lock, wait_code};
use std::{
    fs, io,
    os::unix::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

fn commit(rev: &str) -> Result<String, String> {
    let out = Command::new("git")
        .args([
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ])
        .output()
        .map_err(error)?;
    if !out.status.success() {
        return Err(format!("cannot resolve commit {rev}"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
fn error(e: io::Error) -> String {
    e.to_string()
}

fn worktree() -> Command {
    // Git's own checkout subprocess also inherits a caller-supplied index.
    // It must create the detached worktree's index, never reset the user's.
    let mut git = Command::new("git");
    git.env_remove("GIT_INDEX_FILE").arg("worktree");
    git
}

struct Checkout(PathBuf);
impl Drop for Checkout {
    fn drop(&mut self) {
        let result = worktree().args(["remove", "--force"]).arg(&self.0).status();
        if !result.is_ok_and(|s| s.success()) {
            eprintln!("Check temporary worktree {}", self.0.display())
        }
        if let Some(dir) = self.0.parent() {
            let _ = fs::remove_dir(dir);
        }
    }
}
fn check(sha: &str, args: &[String], limit: Duration) -> Result<String, String> {
    if ENDING.load(Ordering::SeqCst) {
        return Err("comparison stopped".into());
    }
    let temp = Command::new("/usr/bin/mktemp")
        .arg("-d")
        .output()
        .map_err(error)?;
    if !temp.status.success() {
        return Err("cannot create private temporary folder".into());
    }
    let parent = PathBuf::from(
        String::from_utf8(temp.stdout)
            .map_err(|_| "invalid temporary path")?
            .trim_end(),
    );
    let path = parent.join("check");
    if !worktree()
        .args(["add", "--quiet", "--detach"])
        .arg(&path)
        .arg(sha)
        .stdout(Stdio::null())
        .status()
        .map_err(error)?
        .success()
    {
        let _ = fs::remove_dir(parent);
        return Err(format!("cannot check out {sha}"));
    }
    let tree = Checkout(path);
    // A Git hook or IDE may have pinned Git to the caller's checkout.
    // Changing directory alone would silently test the same revision twice.
    let mut command = Command::new(&args[0]);
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_PREFIX",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_SUPER_PREFIX",
        "GIT_NAMESPACE",
    ] {
        command.env_remove(key);
    }
    let mut child = command
        .args(&args[1..])
        .current_dir(&tree.0)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .map_err(error)?;
    let pid = child.id() as i32;
    match wait_code(&mut child, pid, limit)? {
        0 => Ok("passed".into()),
        code => Ok(format!("check exited with status {code}")),
    }
}

fn ready(state: &WorkState, age: Duration, minimum: u64) -> bool {
    age <= Duration::from_secs(30)
        && state.away
        && !state.running
        && state.paused.is_none()
        && state.agents_working == Some(0)
        && state.free_seconds >= minimum.max(1)
}
impl Work {
    fn idle_for_check(&self, minimum: u64) -> Option<bool> {
        #[derive(serde::Deserialize)]
        struct Snapshot {
            work: WorkState,
        }
        let file = fs::File::open(self.dir.join("state.json")).ok()?;
        let age = file.metadata().ok()?.modified().ok()?.elapsed().ok()?;
        let snapshot: Snapshot = serde_json::from_reader(file).ok()?;
        Some(ready(&snapshot.work, age, minimum))
    }
    pub fn compare(
        &self,
        base: &str,
        head: &str,
        claim: &str,
        wait_seconds: Option<u64>,
        timeout: u64,
        args: &[String],
    ) -> Result<serde_json::Value, String> {
        if claim.trim().is_empty() || claim.len() > 4096 || args.is_empty() || timeout == 0 {
            return Err("supply a short claim, a command and a positive timeout".into());
        }
        let base = commit(base)?;
        let head = commit(head)?;
        if base == head {
            return Err("choose two different commits".into());
        }
        fs::create_dir_all(&self.dir).map_err(error)?;
        if let Some(seconds) = wait_seconds {
            let minimum = crate::config::load_config()
                .queue
                .idle_minutes
                .saturating_mul(60);
            let started = Instant::now();
            while self.idle_for_check(minimum) != Some(true) {
                if started.elapsed() >= Duration::from_secs(seconds) {
                    return Err("no confirmed idle window from guardiand".into());
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        let _held = lock(&self.dir.join("work_run.lock"), false)
            .map_err(|_| "another job is running or lock unavailable")?;
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            // SAFETY: handler only sets an atomic cancellation flag.
            unsafe {
                libc::signal(
                    signal,
                    end as extern "C" fn(libc::c_int) as libc::sighandler_t,
                )
            };
        }
        let limit = Duration::from_secs(timeout);
        let before = check(&base, args, limit)?;
        let after = check(&head, args, limit)?;
        Ok(
            serde_json::json!({"format":"guardian-comparison/1","base":base,"head":head,"claim":claim,"before":before,"after":after}),
        )
    }
}
#[test]
fn requires_recent_confirmed_idle() {
    let mut s = WorkState {
        away: true,
        agents_working: Some(0),
        free_seconds: 120,
        ..Default::default()
    };
    assert!(ready(&s, Duration::ZERO, 120));
    assert!(!ready(&s, Duration::from_secs(31), 120));
    assert!(!ready(&s, Duration::ZERO, 121));
    s.agents_working = None;
    assert!(!ready(&s, Duration::ZERO, 120));
}
