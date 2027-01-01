//! Desktop may return cached counts long after its VM stops. Require independent
//! host evidence, and only ever target the local Docker Desktop installation.
use super::stats::DockerClient;
use crate::sampler::disk::volume_bytes;
use serde_json::Value;
use std::fs;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::os::unix::fs::FileTypeExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const PLUGIN: &str = "/Applications/Docker.app/Contents/Resources/cli-plugins/docker-desktop";
pub const UNSAFE: &str =
    "Docker is unresponsive. Couldn't verify an idle VM. Check Docker Desktop.";
pub const LOW: &str = "Docker is unresponsive. Recovery needs 5 GB of free space.";
pub const FAILED: &str = "Docker recovery failed. Check Docker Desktop.";
pub const RETRY: &str = "Docker is unresponsive. Check Docker Desktop.";

pub fn stalled(client: &DockerClient) -> bool {
    matches!(client.http_get("/containers/json", Instant::now() + Duration::from_secs(5)),
        Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock))
}

fn last_line(path: &std::path::Path) -> Option<Value> {
    let mut file = fs::File::open(path).ok()?;
    let offset = file.metadata().ok()?.len().saturating_sub(8192);
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut bytes = Vec::new();
    file.take(8193).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 8192 || !bytes.ends_with(b"\n") {
        return None;
    }
    serde_json::from_str(String::from_utf8_lossy(&bytes).lines().last()?).ok()
}

fn inspect(command: &mut Command, expected: i32) -> Option<String> {
    let out = command.output().ok()?;
    if out.status.code() != Some(expected) || !out.stderr.is_empty() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}

fn idle_owner(info: &Value, last: &Value, ps: &str, files: &str, socket: &str) -> Option<u32> {
    if info["ContainersRunning"].as_u64() != Some(0)
        || info["ContainersPaused"].as_u64() != Some(0)
        || last["component"] != "poweroff"
        || last["msg"] != "VM is ready to be powered off"
        || ps.contains("com.docker.virtualization")
        || ps.contains("com.docker.krun")
        || ps.contains("com.apple.Virtualization.VirtualMachine")
        || ps.contains("qemu-system")
        || ps.contains("com.docker.hyperkit")
    {
        return None;
    }
    // lsof is scoped to exactly two paths. Any open disk or unknown owner vetoes recovery.
    let mut pid = None;
    let mut owner = None;
    for line in files.lines() {
        if let Some(id) = line.strip_prefix('p') {
            pid = Some(id.parse::<u32>().ok()?);
        }
        if let Some(name) = line.strip_prefix('n') {
            if name != socket || owner.is_some_and(|p| Some(p) != pid) {
                return None;
            }
            owner = Some(pid?);
        }
    }
    let owner = owner?;
    let expected =
        format!("{owner} /Applications/Docker.app/Contents/MacOS/com.docker.backend services");
    ps.lines()
        .any(|line| line.trim() == expected)
        .then_some(owner)
}

fn verify(socket: &str, client: &DockerClient) -> Result<u32, &'static str> {
    let home = dirs::home_dir().ok_or(UNSAFE)?;
    let data = home.join("Library/Containers/com.docker.docker/Data");
    let raw = data.join("vms/0/data/Docker.raw");
    if home.join(".docker/run/docker.sock") != std::path::Path::new(socket)
        || !fs::symlink_metadata(socket).is_ok_and(|m| m.file_type().is_socket())
        || !fs::symlink_metadata(&raw).is_ok_and(|m| m.is_file())
    {
        return Err(UNSAFE);
    }
    let body = client
        .http_get("/info", Instant::now() + Duration::from_secs(3))
        .map_err(|_| UNSAFE)?;
    let info = serde_json::from_str(&body).map_err(|_| UNSAFE)?;
    // macOS lsof exits 1 when one of the two paths has no open descriptors.
    // Require a positive match for the socket and no matches for the disk.
    let files = inspect(
        Command::new("/usr/sbin/lsof")
            .args(["-nP", "-Fpn", socket])
            .arg(&raw),
        1,
    )
    .ok_or(UNSAFE)?;
    let ps = inspect(
        Command::new("/bin/ps").args(["-axww", "-o", "pid=,command="]),
        0,
    )
    .ok_or(UNSAFE)?;
    let last = last_line(&data.join("log/vm/init.log")).ok_or(UNSAFE)?;
    if volume_bytes(&raw).ok_or(UNSAFE)?.available < 5 * 1024u64.pow(3) {
        return Err(LOW);
    }
    idle_owner(&info, &last, &ps, &files, socket).ok_or(UNSAFE)
}

fn desktop(args: &[&str]) -> bool {
    Command::new(PLUGIN)
        .arg("desktop")
        .args(args)
        .args(["--timeout", "30"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn recover(socket: &str, current: impl Fn() -> bool) -> Result<(), &'static str> {
    let client = DockerClient::new(socket);
    recover_with(
        || stalled(&client),
        || verify(socket, &client),
        current,
        desktop,
    )
}

fn recover_with(
    mut stalled: impl FnMut() -> bool,
    mut verify: impl FnMut() -> Result<u32, &'static str>,
    current: impl Fn() -> bool,
    mut run: impl FnMut(&[&str]) -> bool,
) -> Result<(), &'static str> {
    if !stalled() {
        return Err(RETRY);
    }
    let owner = verify()?;
    if !current() {
        return Err(UNSAFE);
    }
    if !run(&["stop"]) {
        // A hung Desktop may ignore a graceful quit. Never escalate on an old proof.
        if !stalled() || verify()? != owner || !current() {
            return Err(UNSAFE);
        }
        if !run(&["stop", "--force"]) {
            return Err(FAILED);
        }
    }
    if !run(&["start"]) {
        return Err(FAILED);
    }
    Ok(())
}

#[derive(Default)]
pub struct Health {
    generation: Option<u64>,
    failures: u32,
    next: Option<Instant>,
    attempted: Option<Instant>,
    warning: Option<&'static str>,
}
impl Health {
    pub fn due(&mut self, generation: u64, now: Instant) -> bool {
        if self.generation != Some(generation) {
            self.success();
            self.generation = Some(generation);
        }
        self.next.is_none_or(|t| now >= t)
    }
    pub fn success(&mut self) {
        self.failures = 0;
        self.next = None;
        self.warning = None;
    }
    pub fn failure(
        &mut self,
        now: Instant,
        enabled: bool,
        attempt: impl FnOnce() -> Result<(), &'static str>,
    ) -> Option<&'static str> {
        self.failures = self.failures.saturating_add(1);
        if self.failures < 3 {
            return None;
        }
        // Bound leaked requests on a sick backend and allow time for Desktop startup.
        self.next = Some(now + Duration::from_secs(30));
        if !enabled {
            self.warning = Some(RETRY);
        } else if self
            .attempted
            .is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1800))
        {
            self.attempted = Some(now);
            self.warning = match attempt() {
                Ok(()) => {
                    // Confirm the new service on the next poll.
                    self.next = None;
                    None
                }
                Err(e) => Some(e),
            };
        } else if self.warning.is_none() {
            self.warning = Some(RETRY);
        }
        self.warning
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    #[ignore = "read-only smoke check on an idle Docker Desktop Mac"]
    fn inspect_local_idle_desktop() {
        let socket = dirs::home_dir().unwrap().join(".docker/run/docker.sock");
        let client = DockerClient::new(socket.to_str().unwrap());
        let pid = verify(socket.to_str().unwrap(), &client).unwrap();
        assert!(pid > 0);
    }

    #[test]
    fn cached_zero_needs_clean_shutdown_closed_disk_and_local_backend() {
        let zero = json!({"ContainersRunning":0,"ContainersPaused":0});
        let off = json!({"component":"poweroff","msg":"VM is ready to be powered off"});
        let ps = " 23 /Applications/Docker.app/Contents/MacOS/com.docker.backend services";
        let files = "p23\nf24\nn/sock\n";
        let check = |i: &Value, l: &Value, p: &str, f: &str| idle_owner(i, l, p, f, "/sock");
        assert_eq!(check(&zero, &off, ps, files), Some(23));
        for bad in [
            json!({}),
            json!({"ContainersPaused":0,"ContainersRunning":1}),
            json!({"ContainersPaused":1,"ContainersRunning":0}),
        ] {
            assert_eq!(check(&bad, &off, ps, files), None);
        }
        assert_eq!(check(&zero, &json!({}), ps, files), None);
        assert_eq!(check(&zero, &off, "", files), None);
        assert_eq!(check(&zero, &off, ps, ""), None);
        assert_eq!(
            check(&zero, &off, ps, &format!("{files}p24\nn/Docker.raw")),
            None
        );
        assert_eq!(
            check(
                &zero,
                &off,
                &format!("{ps}\n24 com.docker.virtualization"),
                files
            ),
            None
        );
    }

    #[test]
    fn repeated_failure_backoff_and_cooldown() {
        let now = Instant::now();
        let mut h = Health::default();
        assert!(h.due(1, now));
        for _ in 0..2 {
            assert_eq!(h.failure(now, true, || panic!()), None);
        }
        assert_eq!(h.failure(now, true, || Err(LOW)), Some(LOW));
        assert!(!h.due(1, now + Duration::from_secs(29)));
        assert!(h.due(1, now + Duration::from_secs(30)));
        assert_eq!(
            h.failure(now + Duration::from_secs(30), true, || panic!()),
            Some(LOW)
        );
        assert!(h.due(2, now + Duration::from_secs(31)));
        for _ in 0..2 {
            assert_eq!(h.failure(now, false, || panic!()), None);
        }
        assert_eq!(h.failure(now, false, || panic!()), Some(RETRY));
    }
    #[test]
    fn uncertain_proof_or_changed_policy_never_stops_desktop() {
        for e in [UNSAFE, LOW] {
            assert_eq!(
                recover_with(|| true, || Err(e), || true, |_| panic!()),
                Err(e)
            );
        }
        assert!(recover_with(|| true, || Ok(23), || false, |_| panic!()).is_err());
        assert!(recover_with(|| false, || Ok(23), || true, |_| panic!()).is_err());
    }
    #[test]
    fn normal_stop_starts_desktop_without_force() {
        let mut calls = Vec::new();
        recover_with(
            || true,
            || Ok(23),
            || true,
            |args| {
                calls.push(args.join(" "));
                true
            },
        )
        .unwrap();
        assert_eq!(calls, ["stop", "start"]);
    }

    #[test]
    fn force_requires_same_owner_and_second_proof() {
        for second in [Ok(23), Ok(24), Err(UNSAFE)] {
            let mut proofs = [Ok(23), second].into_iter();
            let mut calls = Vec::new();
            let result = recover_with(
                || true,
                || proofs.next().unwrap(),
                || true,
                |args| {
                    calls.push(args.join(" "));
                    args != ["stop"]
                },
            );
            if second == Ok(23) {
                assert!(result.is_ok());
                assert_eq!(calls, ["stop", "stop --force", "start"]);
            } else {
                assert!(result.is_err());
                assert_eq!(calls, ["stop"]);
            }
        }
    }
}
