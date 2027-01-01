use crate::classifier::PressureLevel;
use crate::config::guardian_dir;
use crate::sampler::memory::MemoryPressureLevel;
use crate::sampler::thermal::ThermalState;
use serde::Serialize;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

#[derive(Serialize, Clone, Debug)]
pub struct GuardianState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_budget: Option<crate::budget::Budget>,
    /// Queued jobs and free time (`guardian work`). Absent in the state written at shutdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<crate::work::WorkState>,
    pub pressure: PressureLevel,
    /// Plain-language causes of the current sample's level (empty when clear).
    pub pressure_reasons: Vec<String>,
    /// Problems with `config.toml` the user should fix (see `guardian config check`).
    /// Absent when the file is clean.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub config_problems: Vec<String>,
    pub cpu_percent: f64,
    pub memory_available_gb: f64,
    pub memory_total_gb: f64,
    pub swap_used_percent: f64,
    /// The kernel's memory-pressure verdict: normal | warn | critical | unknown.
    pub memory_pressure_level: MemoryPressureLevel,
    pub thermal_state: ThermalState,
    pub docker: DockerState,
    pub cursor: CursorState,
    /// Resident memory per coding-agent app (Cursor / Claude / Codex).
    pub agents: AgentsState,
    #[serde(default)]
    pub disk: DiskState,
    pub process_count: u32,
    pub max_proc_per_uid: u32,
    /// 1, 5 and 15 minute load averages. Absent when the system does not report them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_average: Option<[f64; 3]>,
    /// Logical CPU cores (0 when unknown): the scale a load average is read against.
    pub cpu_cores: u32,
    /// Where physical memory is going. Absent when the kernel counters are unavailable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_breakdown: Option<MemoryBreakdownState>,
    /// Swap size and how fast pages are moving through it.
    pub swap: SwapState,
    /// The apps holding the most resident memory, largest first.
    pub top_apps: Vec<TopApp>,
    /// The limits in force for this sample (after any zeno relaxation). Absent in the
    /// state written at shutdown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thresholds: Option<ThresholdsState>,
    pub sampled_at: String,
}

/// Physical memory by use, in GB, as Activity Monitor splits it (`app + wired + compressed`
/// is its "Memory Used"; `cached` is given back on demand).
#[derive(Serialize, Clone, Debug, Default)]
pub struct MemoryBreakdownState {
    pub app_gb: f64,
    pub wired_gb: f64,
    pub compressed_gb: f64,
    pub cached_gb: f64,
    pub free_gb: f64,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct SwapState {
    pub used_gb: f64,
    pub total_gb: f64,
    /// MB per second read back from swap since the previous sample.
    pub in_mb_per_sec: f64,
    /// MB per second written to swap since the previous sample.
    pub out_mb_per_sec: f64,
}

/// One app's processes added together.
#[derive(Serialize, Clone, Debug, Default)]
pub struct TopApp {
    pub name: String,
    pub memory_mb: u64,
    /// Summed over its processes; 100 is one full core.
    pub cpu_percent: f64,
    pub processes: u32,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct ThresholdsState {
    pub sample_interval_seconds: u64,
    pub strained_cpu_percent: f64,
    pub critical_cpu_percent: f64,
    pub strained_memory_gb: f64,
    pub critical_memory_gb: f64,
    pub strained_swap_percent: f64,
    pub critical_swap_percent: f64,
    pub disk_warn_used_percent: f64,
    pub disk_critical_used_percent: f64,
}

/// Disk usage on the volume containing the home directory (`statvfs`).
#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DiskPressureLevel {
    #[default]
    Clear,
    Warn,
    Critical,
}

#[derive(Serialize, Clone, Debug)]
pub struct DiskState {
    pub volume_path: String,
    pub available_gb: f64,
    pub total_gb: f64,
    pub used_percent: f64,
    pub level: DiskPressureLevel,
}

impl Default for DiskState {
    fn default() -> Self {
        Self {
            volume_path: String::new(),
            available_gb: 0.0,
            total_gb: 0.0,
            used_percent: 0.0,
            level: DiskPressureLevel::Clear,
        }
    }
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct DockerState {
    /// False while disabled, awaiting a sample, or after a failed or expired poll.
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    pub running_containers: u32,
    pub total_cpu_percent: f64,
    pub total_memory_mb: u64,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct CursorState {
    /// Directories under `~/.cursor/projects` (diagnostic; stale entries accumulate).
    pub active_sessions: u32,
    pub process_count: u32,
    /// Sum of RSS for processes running from `Cursor.app` (best-effort via `ps`).
    #[serde(default)]
    pub resident_memory_megabytes: u64,
}

/// Resident memory (MB) of each coding-agent app, summed over its processes (best-effort via `ps`).
#[derive(Serialize, Clone, Debug, Default)]
pub struct AgentsState {
    pub cursor_mb: u64,
    pub claude_mb: u64,
    pub codex_mb: u64,
    pub total_mb: u64,
}

pub fn state_file_path() -> PathBuf {
    guardian_dir().join("state.json")
}

pub fn write_state(state: &GuardianState) -> std::io::Result<()> {
    let dir = guardian_dir();
    fs::create_dir_all(&dir)?;

    let json = serde_json::to_string_pretty(state)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;

    let tmp_path = dir.join("state.json.tmp");
    let final_path = dir.join("state.json");

    // Symlink protection: remove the target if it's a symlink
    if final_path.is_symlink() {
        eprintln!("[guardiand] WARNING: state.json is a symlink — removing it");
        fs::remove_file(&final_path)?;
    }

    let mut file = fs::File::create(&tmp_path)?;
    file.write_all(json.as_bytes())?;
    file.sync_all()?;

    fs::rename(&tmp_path, &final_path)?;
    Ok(())
}

const BYTES_PER_GB: f64 = 1024.0 * 1024.0 * 1024.0;
const BYTES_PER_MB: f64 = 1024.0 * 1024.0;

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

impl MemoryBreakdownState {
    pub fn from_sample(b: &crate::sampler::memory::MemoryBreakdown) -> Self {
        let gb = |bytes: u64| round2(bytes as f64 / BYTES_PER_GB);
        Self {
            app_gb: gb(b.app_bytes),
            wired_gb: gb(b.wired_bytes),
            compressed_gb: gb(b.compressed_bytes),
            cached_gb: gb(b.cached_bytes),
            free_gb: gb(b.free_bytes),
        }
    }
}

impl SwapState {
    /// `prev` and `curr` are the kernel's running page totals, `elapsed_secs` apart. The
    /// rates are zero when there is no earlier sample to compare with, when the totals went
    /// backwards (a reboot), or when no time has passed.
    pub fn from_samples(
        swap: Option<&crate::sampler::swap::SwapInfo>,
        prev: Option<&crate::sampler::memory::MemoryBreakdown>,
        curr: Option<&crate::sampler::memory::MemoryBreakdown>,
        elapsed_secs: f64,
    ) -> Self {
        let (mut in_rate, mut out_rate) = (0.0, 0.0);
        if let (Some(prev), Some(curr)) = (prev, curr) {
            if elapsed_secs.is_finite() && elapsed_secs > 0.0 {
                let rate = |before: u64, after: u64| {
                    let pages = after.checked_sub(before).unwrap_or(0);
                    round2(pages as f64 * curr.page_size as f64 / BYTES_PER_MB / elapsed_secs)
                };
                in_rate = rate(prev.swapins, curr.swapins);
                out_rate = rate(prev.swapouts, curr.swapouts);
            }
        }
        Self {
            used_gb: swap.map(|s| round2(s.used_bytes as f64 / BYTES_PER_GB)).unwrap_or(0.0),
            total_gb: swap.map(|s| round2(s.total_bytes as f64 / BYTES_PER_GB)).unwrap_or(0.0),
            in_mb_per_sec: in_rate,
            out_mb_per_sec: out_rate,
        }
    }
}

impl ThresholdsState {
    pub fn from_config(config: &crate::config::GuardianConfig) -> Self {
        let t = &config.thresholds;
        Self {
            sample_interval_seconds: config.sample_interval(),
            strained_cpu_percent: t.strained_cpu_percent,
            critical_cpu_percent: t.critical_cpu_percent,
            strained_memory_gb: t.strained_memory_gb,
            critical_memory_gb: t.critical_memory_gb,
            strained_swap_percent: t.strained_swap_percent,
            critical_swap_percent: t.critical_swap_percent,
            disk_warn_used_percent: config.disk.warn_used_percent,
            disk_critical_used_percent: config.disk.critical_used_percent,
        }
    }
}

impl From<crate::sampler::process::AppUsage> for TopApp {
    fn from(app: crate::sampler::process::AppUsage) -> Self {
        Self {
            name: app.name,
            memory_mb: app.memory_mb,
            cpu_percent: app.cpu_percent,
            processes: app.processes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sampler::memory::MemoryBreakdown;
    use crate::sampler::swap::SwapInfo;

    const GB: u64 = 1024 * 1024 * 1024;

    fn counters(swapins: u64, swapouts: u64) -> MemoryBreakdown {
        MemoryBreakdown {
            page_size: 16_384,
            swapins,
            swapouts,
            ..MemoryBreakdown::default()
        }
    }

    #[test]
    fn swap_rates_come_from_the_change_in_page_totals() {
        let swap = SwapInfo { total_bytes: 6 * GB, used_bytes: 3 * GB, available_bytes: 3 * GB };
        // 128 pages of 16 KB in 2 s = 1 MB/s in; 64 pages = 0.5 MB/s out.
        let s = SwapState::from_samples(Some(&swap), Some(&counters(1000, 500)), Some(&counters(1128, 564)), 2.0);
        assert_eq!((s.used_gb, s.total_gb), (3.0, 6.0));
        assert_eq!((s.in_mb_per_sec, s.out_mb_per_sec), (1.0, 0.5));
    }

    #[test]
    fn swap_rates_are_zero_without_a_usable_earlier_sample() {
        let first = SwapState::from_samples(None, None, Some(&counters(10, 10)), 2.0);
        assert_eq!((first.in_mb_per_sec, first.out_mb_per_sec, first.total_gb), (0.0, 0.0, 0.0));
        // Totals reset by a reboot must not turn into a huge or negative rate.
        let reset = SwapState::from_samples(None, Some(&counters(9000, 9000)), Some(&counters(5, 5)), 2.0);
        assert_eq!((reset.in_mb_per_sec, reset.out_mb_per_sec), (0.0, 0.0));
        let no_time = SwapState::from_samples(None, Some(&counters(0, 0)), Some(&counters(500, 500)), 0.0);
        assert_eq!((no_time.in_mb_per_sec, no_time.out_mb_per_sec), (0.0, 0.0));
    }

    #[test]
    fn memory_breakdown_is_published_in_gb() {
        let b = MemoryBreakdown {
            app_bytes: 2 * GB,
            wired_bytes: GB + GB / 2,
            compressed_bytes: GB / 4,
            cached_bytes: 3 * GB,
            free_bytes: GB / 8,
            ..MemoryBreakdown::default()
        };
        let s = MemoryBreakdownState::from_sample(&b);
        assert_eq!((s.app_gb, s.wired_gb, s.compressed_gb, s.cached_gb, s.free_gb), (2.0, 1.5, 0.25, 3.0, 0.13));
    }

    #[test]
    fn thresholds_published_are_the_ones_in_the_config() {
        let config = crate::config::GuardianConfig::default();
        let t = ThresholdsState::from_config(&config);
        assert_eq!(t.strained_cpu_percent, config.thresholds.strained_cpu_percent);
        assert_eq!(t.critical_memory_gb, config.thresholds.critical_memory_gb);
        assert_eq!(t.disk_critical_used_percent, config.disk.critical_used_percent);
    }

    fn fixture() -> GuardianState {
        GuardianState {
            resource_budget: None,
            work: None,
            pressure: PressureLevel::Clear,
            pressure_reasons: Vec::new(),
            config_problems: Vec::new(),
            cpu_percent: 0.0,
            memory_available_gb: 0.0,
            memory_total_gb: 0.0,
            swap_used_percent: 0.0,
            memory_pressure_level: MemoryPressureLevel::Unknown,
            thermal_state: ThermalState::Unknown,
            docker: DockerState::default(),
            cursor: CursorState::default(),
            agents: AgentsState::default(),
            disk: DiskState::default(),
            process_count: 0,
            max_proc_per_uid: 0,
            load_average: None,
            cpu_cores: 0,
            memory_breakdown: None,
            swap: SwapState::default(),
            top_apps: vec![TopApp { name: "Xcode".into(), memory_mb: 900, cpu_percent: 12.5, processes: 3 }],
            thresholds: None,
            sampled_at: String::new(),
        }
    }

    #[test]
    fn resource_limits_follow_independent_signals() {
        use crate::budget::{Profile, Scheduler};
        let mut state = fixture();
        state.memory_available_gb = 3.0;
        state.memory_total_gb = 8.0;
        state.swap_used_percent = 99.0;
        state.disk.total_gb = 228.0;
        state.disk.available_gb = 3.9;
        let mut cfg = crate::config::GuardianConfig::default();
        cfg.resource_budget.profile = Profile::Balanced;
        let sample = |scheduler: &mut Scheduler, state: &GuardianState| {
            serde_json::to_value(scheduler.sample(state, &cfg)).unwrap()
        };
        let mut scheduler = Scheduler::default();
        let b = sample(&mut scheduler, &state);
        assert_eq!(b["heavy_limit"], 2);
        assert_eq!(b["disk"], "critical");
        state.cpu_percent = 90.0;
        for expected in [2, 2, 0] {
            assert_eq!(sample(&mut scheduler, &state)["heavy_limit"], expected);
        }
        state.cpu_percent = 10.0;
        state.memory_pressure_level = MemoryPressureLevel::Warn;
        state.swap.out_mb_per_sec = 20.0;
        let mut scheduler = Scheduler::default();
        for expected in [1, 1, 0] {
            assert_eq!(sample(&mut scheduler, &state)["heavy_limit"], expected);
        }
        state.memory_pressure_level = MemoryPressureLevel::Critical;
        assert_eq!(sample(&mut Scheduler::default(), &state)["heavy_limit"], 0);
        state.memory_pressure_level = MemoryPressureLevel::Normal;
        state.thermal_state = ThermalState::Serious;
        assert_eq!(sample(&mut Scheduler::default(), &state)["heavy_limit"], 0);
    }

    #[test]
    fn optional_fields_are_left_out_of_the_json_when_unknown() {
        let state = fixture();
        let json: serde_json::Value = serde_json::to_value(&state).unwrap();
        for absent in ["load_average", "memory_breakdown", "thresholds", "config_problems"] {
            assert!(json.get(absent).is_none(), "{absent} should be omitted");
        }
        assert_eq!(json["top_apps"][0]["name"], "Xcode");
        assert_eq!(json["top_apps"][0]["memory_mb"], 900);
        assert_eq!(json["swap"]["in_mb_per_sec"], 0.0);
    }
}
