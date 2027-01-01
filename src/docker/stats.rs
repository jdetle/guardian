use crate::state::DockerState;
use serde::Deserialize;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

#[derive(Deserialize)]
pub(super) struct Container {
    #[serde(rename = "Id")]
    pub id: String,
    #[serde(rename = "Names")]
    pub names: Vec<String>,
    #[serde(rename = "State")]
    pub state: String,
}

#[derive(Deserialize)]
struct ContainerStats {
    cpu_stats: Option<CpuStats>,
    precpu_stats: Option<CpuStats>,
    memory_stats: Option<MemoryStats>,
}

#[derive(Deserialize)]
struct CpuStats {
    cpu_usage: Option<CpuUsage>,
    system_cpu_usage: Option<u64>,
    online_cpus: Option<u32>,
}

#[derive(Deserialize)]
struct CpuUsage {
    total_usage: Option<u64>,
}

#[derive(Deserialize)]
struct MemoryStats {
    usage: Option<u64>,
}

pub struct DockerClient {
    socket_path: String,
}

impl DockerClient {
    pub fn new(socket_path: &str) -> Self {
        Self {
            socket_path: socket_path.to_string(),
        }
    }

    pub(super) fn sample(&self) -> Result<(DockerState, Vec<Container>), String> {
        // One deadline for the entire poll, even with many containers.
        let deadline = Instant::now() + Duration::from_secs(5);
        let containers = self.list_running_containers(deadline)?;
        let count = containers.len() as u32;
        let mut total_cpu = 0.0f64;
        let mut total_mem = 0u64;

        for container in &containers {
            let stats = self.get_container_stats(&container.id, deadline)?;
            if let (Some(cpu), Some(precpu)) = (&stats.cpu_stats, &stats.precpu_stats) {
                let cpu_delta = cpu
                    .cpu_usage
                    .as_ref()
                    .and_then(|u| u.total_usage)
                    .unwrap_or(0)
                    .saturating_sub(
                        precpu
                            .cpu_usage
                            .as_ref()
                            .and_then(|u| u.total_usage)
                            .unwrap_or(0),
                    );
                let sys_delta = cpu
                    .system_cpu_usage
                    .unwrap_or(0)
                    .saturating_sub(precpu.system_cpu_usage.unwrap_or(0));
                let ncpus = cpu.online_cpus.unwrap_or(1);

                if sys_delta > 0 {
                    total_cpu += (cpu_delta as f64 / sys_delta as f64) * ncpus as f64 * 100.0;
                }
            }

            if let Some(mem) = &stats.memory_stats {
                total_mem += mem.usage.unwrap_or(0);
            }
        }

        Ok((
            DockerState {
                available: true,
                warning: None,
                running_containers: count,
                total_cpu_percent: (total_cpu * 10.0).round() / 10.0,
                total_memory_mb: total_mem / (1024 * 1024),
            },
            containers,
        ))
    }

    fn list_running_containers(&self, deadline: Instant) -> Result<Vec<Container>, String> {
        let response = self
            .http_get("/containers/json", deadline)
            .map_err(|e| format!("list containers: {e}"))?;
        serde_json::from_str(&response).map_err(|e| format!("parse containers: {e}"))
    }

    fn get_container_stats(&self, id: &str, deadline: Instant) -> Result<ContainerStats, String> {
        let path = format!("/containers/{id}/stats?stream=false&one-shot=true");
        let response = self
            .http_get(&path, deadline)
            .map_err(|e| format!("stats {id}: {e}"))?;
        serde_json::from_str(&response).map_err(|e| format!("parse stats: {e}"))
    }

    pub(super) fn http_get(&self, path: &str, deadline: Instant) -> std::io::Result<String> {
        use std::io::{Error, ErrorKind};
        let remaining = || {
            deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or(ErrorKind::TimedOut)
        };
        remaining()?;
        let mut stream = UnixStream::connect(&self.socket_path)?;
        // Set options before writing. macOS can return EINVAL from setsockopt
        // after a fast peer has already sent its response and closed the socket.
        stream.set_read_timeout(Some(remaining()?))?;
        stream.set_write_timeout(Some(remaining()?.min(Duration::from_secs(2))))?;
        write!(
            stream,
            "GET {path} HTTP/1.0\r\nHost: localhost\r\nAccept: application/json\r\n\r\n"
        )?;
        let mut response = Vec::new();
        let mut buf = [0; 8192];
        loop {
            remaining()?;
            let n = stream.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if response.len() + n > 8 * 1024 * 1024 {
                return Err(ErrorKind::InvalidData.into());
            }
            response.extend_from_slice(&buf[..n]);
        }
        let response =
            String::from_utf8(response).map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
        let (headers, body) = response
            .split_once("\r\n\r\n")
            .ok_or(ErrorKind::InvalidData)?;
        if headers.split_whitespace().nth(1) != Some("200") {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(body.to_owned())
    }
}
