use super::stats::Container;
use crate::{classifier::PressureLevel, config::DockerConfig};
use std::collections::HashSet;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Only clear limits we successfully set on this Docker engine and container ID.
#[derive(Default)]
pub(super) struct Limits {
    socket: String,
    managed: HashSet<String>,
}

impl Limits {
    pub fn apply(
        &mut self,
        config: &DockerConfig,
        pressure: PressureLevel,
        containers: &[Container],
        current: impl Fn() -> bool,
    ) {
        if self.socket != config.socket_path {
            self.socket.clone_from(&config.socket_path);
            self.managed.clear();
        }
        let cpus = match pressure {
            PressureLevel::Critical => "0.5",
            PressureLevel::Strained => "0.75",
            PressureLevel::Clear => "0",
        };
        for container in containers {
            if !current() || crate::SHUTDOWN.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            if container.state != "running"
                || container.names.is_empty()
                || container
                    .names
                    .iter()
                    .any(|n| is_essential(n.trim_start_matches('/'), &config.essential_containers))
            {
                continue;
            }
            if pressure == PressureLevel::Clear && !self.managed.contains(&container.id) {
                continue;
            }
            match update(&self.socket, &container.id, cpus) {
                Ok(()) if pressure == PressureLevel::Clear => {
                    self.managed.remove(&container.id);
                }
                Ok(()) => {
                    self.managed.insert(container.id.clone());
                }
                Err(e) => {
                    eprintln!("[guardiand] Docker CPU update failed: {e}");
                    break;
                }
            }
        }
    }
}

// Never fall through to the CLI's default context when monitoring a different socket.
// A timeout stops the client process only, never a container.
fn update(socket: &str, id: &str, cpus: &str) -> std::io::Result<()> {
    let mut child = Command::new("docker")
        .args([
            "--host",
            &format!("unix://{socket}"),
            "update",
            "--cpus",
            cpus,
            "--",
            id,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(std::io::Error::other(status.to_string()))
            };
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn is_essential(name: &str, essential: &[String]) -> bool {
    essential.iter().any(|e| {
        name == e.as_str()
            || name.starts_with(&format!("{e}-"))
            || name.starts_with(&format!("{e}_"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn essential(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn exact_match_is_essential() {
        assert!(is_essential("postgres", &essential(&["postgres"])));
    }

    #[test]
    fn dash_suffix_is_essential() {
        assert!(is_essential("postgres-1", &essential(&["postgres"])));
    }

    #[test]
    fn underscore_suffix_is_essential() {
        assert!(is_essential("postgres_replica", &essential(&["postgres"])));
    }

    #[test]
    fn unrelated_name_is_not_essential() {
        assert!(!is_essential("redis", &essential(&["postgres"])));
    }

    #[test]
    fn partial_overlap_without_separator_is_not_essential() {
        assert!(!is_essential("postgresqldb", &essential(&["postgres"])));
    }

    #[test]
    fn empty_essential_list() {
        assert!(!is_essential("anything", &essential(&[])));
    }

    #[test]
    fn multiple_essential_entries() {
        let ess = essential(&["postgres", "redis"]);
        assert!(is_essential("postgres", &ess));
        assert!(is_essential("redis-cluster", &ess));
        assert!(!is_essential("mysql", &ess));
    }
}
