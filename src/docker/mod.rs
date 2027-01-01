mod recovery;
mod stats;
mod throttle;

use crate::{classifier::PressureLevel, config::DockerConfig, state::DockerState};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Slot {
    generation: u64,
    policy: Option<(DockerConfig, PressureLevel)>,
    reading: Option<(Instant, DockerState)>,
    watching: Option<Instant>,
    warning: Option<&'static str>,
}

/// One worker, one pending wakeup, no queue of old pressure decisions.
/// Only local state is copied under the lock. Socket and CLI work never hold it.
pub(crate) struct Monitor {
    slot: Arc<Mutex<Slot>>,
    wake: mpsc::SyncSender<()>,
}

impl Monitor {
    pub fn new() -> Self {
        let slot = Arc::new(Mutex::new(Slot::default()));
        let (wake, events) = mpsc::sync_channel(1);
        let shared = Arc::clone(&slot);
        // Do not join this thread on daemon shutdown: even connect can stall.
        if let Err(e) = std::thread::Builder::new()
            .name("guardian-docker".into())
            .spawn(move || {
                let mut limits = throttle::Limits::default();
                let mut health = recovery::Health::default();
                while events.recv().is_ok() {
                    let (generation, config) = {
                        let state = shared.lock().unwrap();
                        let Some((config, _)) = &state.policy else {
                            continue;
                        };
                        (state.generation, config.clone())
                    };
                    if !health.due(generation, Instant::now()) {
                        continue;
                    }
                    let result = stats::DockerClient::new(&config.socket_path).sample();
                    let current = || shared.lock().unwrap().generation == generation;
                    if result.is_err() && current() {
                        shared.lock().unwrap().reading = None;
                        let warning = health.failure(Instant::now(), config.auto_recover, || {
                            recovery::recover(&config.socket_path, current)
                        });
                        let mut state = shared.lock().unwrap();
                        if state.generation == generation && state.warning != warning {
                            state.warning = warning;
                            if let Some(text) = warning {
                                eprintln!("[guardiand] {text}");
                            }
                        }
                        continue;
                    }
                    let (containers, pressure) = {
                        let mut state = shared.lock().unwrap();
                        if state.generation != generation {
                            continue;
                        }
                        let Ok((reading, containers)) = result else {
                            continue;
                        };
                        health.success();
                        state.warning = None;
                        state.watching = Some(Instant::now());
                        state.reading = Some((Instant::now(), reading));
                        (containers, state.policy.as_ref().unwrap().1)
                    };
                    if config.auto_throttle {
                        limits.apply(&config, pressure, &containers, || {
                            let state = shared.lock().unwrap();
                            state.generation == generation
                                && state.policy.as_ref().is_some_and(|(_, p)| *p == pressure)
                        });
                    }
                }
            })
        {
            eprintln!("[guardiand] cannot start Docker monitor: {e}");
        }
        Self { slot, wake }
    }

    pub fn tick(
        &mut self,
        config: &DockerConfig,
        pressure: PressureLevel,
        interval: Duration,
    ) -> DockerState {
        let mut state = self.slot.lock().unwrap();
        let enabled = config.enabled.then_some(config);
        if state.policy.as_ref().map(|(c, _)| c) != enabled {
            state.generation = state.generation.wrapping_add(1);
            state.reading = None;
            state.warning = None;
            state.watching = enabled.map(|_| Instant::now());
            state.policy = enabled.map(|c| (c.clone(), pressure));
        }
        let Some((_, latest)) = state.policy.as_mut() else {
            return DockerState::default();
        };
        *latest = pressure;
        // A full channel already has a wakeup. The worker reads the latest
        // policy when it wakes, never an old copy from the queue.
        let _ = self.wake.try_send(());
        state
            .reading
            .as_ref()
            .filter(|(time, _)| time.elapsed() <= interval * 3)
            .map(|(_, reading)| reading.clone())
            .unwrap_or_else(|| {
                // A blocked connect or subprocess must also surface on the host side.
                let overdue = state
                    .watching
                    .is_some_and(|t| t.elapsed() >= (interval * 4).max(Duration::from_secs(30)));
                DockerState {
                    warning: state
                        .warning
                        .or(overdue.then_some(recovery::RETRY))
                        .map(str::to_owned),
                    ..Default::default()
                }
            })
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let mut state = self.slot.lock().unwrap();
        state.generation = state.generation.wrapping_add(1);
        state.policy = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_wakeups_coalesce_and_stale_or_reconfigured_readings_disappear() {
        // No receiver thread: model a worker indefinitely stuck on Docker I/O.
        let (wake, events) = mpsc::sync_channel(1);
        let mut monitor = Monitor {
            slot: Default::default(),
            wake,
        };
        let mut config = DockerConfig::default();
        let interval = Duration::from_secs(2);
        let tick = |monitor: &mut Monitor, config: &DockerConfig| {
            monitor.tick(config, PressureLevel::Clear, interval)
        };
        assert!(!tick(&mut monitor, &config).available);
        let reading = DockerState {
            available: true,
            ..Default::default()
        };
        let prime = |monitor: &Monitor, age| {
            monitor.slot.lock().unwrap().reading = Some((Instant::now() - age, reading.clone()));
        };
        prime(&monitor, Duration::ZERO);
        assert!(tick(&mut monitor, &config).available);
        prime(&monitor, interval * 4);
        assert!(!tick(&mut monitor, &config).available);
        prime(&monitor, Duration::ZERO);
        config.socket_path.push_str(".new");
        assert!(!tick(&mut monitor, &config).available);
        prime(&monitor, Duration::ZERO);
        config.enabled = false;
        assert!(!tick(&mut monitor, &config).available);
        assert_eq!(events.try_iter().count(), 1);
        config.enabled = true;
        assert!(!tick(&mut monitor, &config).available);
    }
}
