//! Time spent at each pressure level, per local day (`~/.guardian/pressure_stats.json`).
//!
//! The daemon accumulates this as it samples; `guardian stats` prints it. It answers the
//! question the thresholds have to be judged by: how much of the day does this machine
//! spend at `critical`, and how often does the level flip?

use crate::classifier::PressureLevel;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;

const STATS_JSON: &str = "pressure_stats.json";
/// Days of history kept on disk.
pub const KEEP_DAYS: usize = 30;
/// `critical` should be the exception; above this share of sampled time the thresholds
/// (or the machine) need attention.
pub const CRITICAL_TARGET_PERCENT: f64 = 5.0;

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct DayStats {
    #[serde(default)]
    pub clear_secs: f64,
    #[serde(default)]
    pub strained_secs: f64,
    #[serde(default)]
    pub critical_secs: f64,
    /// Every change of the published level.
    #[serde(default)]
    pub transitions: u32,
    /// Changes that ended at `critical`.
    #[serde(default)]
    pub critical_entries: u32,
    /// Time with an agent at work.
    #[serde(default)]
    pub agent_secs: f64,
    /// Time with room for an agent and none at work.
    #[serde(default)]
    pub free_secs: f64,
    /// Idle, useful and past redline (0.20+). Zero for days recorded by an older version.
    #[serde(default, rename = "use")]
    pub usage: crate::usage::Use,
}

impl DayStats {
    pub fn total_secs(&self) -> f64 {
        self.clear_secs + self.strained_secs + self.critical_secs
    }

    fn add(&mut self, other: &DayStats) {
        self.clear_secs += other.clear_secs;
        self.strained_secs += other.strained_secs;
        self.critical_secs += other.critical_secs;
        self.transitions = self.transitions.saturating_add(other.transitions);
        self.critical_entries = self.critical_entries.saturating_add(other.critical_entries);
        self.agent_secs += other.agent_secs;
        self.free_secs += other.free_secs;
    }
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct PressureStats {
    /// Keyed by local date, `YYYY-MM-DD` (sorts chronologically).
    #[serde(default)]
    pub days: BTreeMap<String, DayStats>,
    #[serde(default)]
    incidents: BTreeSet<(String, chrono::NaiveDateTime)>,
}

fn incident(name: &str) -> Option<(&'static str, chrono::NaiveDateTime)> {
    let (kind, rest) = if let Some(rest) = name.strip_prefix("JetsamEvent-") {
        ("jetsam_events", rest.strip_suffix(".ips")?)
    } else {
        let rest = name
            .strip_prefix("panic-full-")
            .or_else(|| name.strip_prefix("Kernel-"))?;
        (
            "kernel_panics",
            rest.strip_suffix(".panic")
                .or_else(|| rest.strip_suffix(".ips"))?,
        )
    };
    let stamp = match rest.split_once('.') {
        Some((stamp, seq)) if !seq.is_empty() && seq.bytes().all(|b| b.is_ascii_digit()) => stamp,
        None => rest,
        _ => return None,
    };
    let when = chrono::NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d-%H%M%S").ok()?;
    (stamp.len() == 17).then_some((kind, when))
}

pub fn stats_path() -> std::path::PathBuf {
    crate::config::guardian_dir().join(STATS_JSON)
}

/// Today's key in the local time zone.
pub fn today_key() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

impl PressureStats {
    /// Missing or unreadable history is simply empty history.
    pub fn load() -> Self {
        fs::read_to_string(stats_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let dir = crate::config::guardian_dir();
        fs::create_dir_all(&dir)?;
        let json = serde_json::to_string(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        let tmp = dir.join(format!("{STATS_JSON}.tmp"));
        // Keep the last checkpoint intact until the replacement has reached disk.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        let result = file
            .write_all(json.as_bytes())
            .and_then(|()| file.sync_all())
            .and_then(|()| fs::rename(&tmp, stats_path()));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    pub(crate) fn record(&mut self, day: &str, level: PressureLevel, secs: f64) {
        if !secs.is_finite() || secs <= 0.0 {
            return;
        }
        let d = self.days.entry(day.to_string()).or_default();
        match level {
            PressureLevel::Clear => d.clear_secs += secs,
            PressureLevel::Strained => d.strained_secs += secs,
            PressureLevel::Critical => d.critical_secs += secs,
        }
    }

    pub(crate) fn record_agent_use(&mut self, day: &str, used: crate::work::Use, secs: f64) {
        if !secs.is_finite() || secs <= 0.0 {
            return;
        }
        let d = self.days.entry(day.to_string()).or_default();
        match used {
            crate::work::Use::Agent => d.agent_secs += secs,
            crate::work::Use::Free => d.free_secs += secs,
            crate::work::Use::Other => {}
        }
    }

    pub(crate) fn record_use(
        &mut self,
        day: &str,
        level: PressureLevel,
        cpu_percent: f64,
        secs: f64,
        idle_below: f64,
    ) {
        let d = self.days.entry(day.to_string()).or_default();
        d.usage.record(level, cpu_percent, secs, idle_below);
    }

    /// How the most recent `days` days were used (`guardian usage`).
    pub fn render_use(&self, days: usize) -> String {
        let mut recent: Vec<_> = self
            .days
            .iter()
            .rev()
            .take(days.max(1))
            .map(|(day, d)| (day.as_str(), d.usage))
            .collect();
        recent.reverse();
        crate::usage::render(&recent)
    }

    pub(crate) fn record_transition(&mut self, day: &str, to: PressureLevel) {
        let d = self.days.entry(day.to_string()).or_default();
        d.transitions = d.transitions.saturating_add(1);
        if to == PressureLevel::Critical {
            d.critical_entries = d.critical_entries.saturating_add(1);
        }
    }

    /// Keep only category and local timestamp, even after macOS rotates a report.
    /// Two 30-day windows are needed for guardian-report's longest comparison.
    pub(crate) fn collect_incidents(&mut self, root: &std::path::Path, now: chrono::NaiveDateTime) {
        let cutoff = now.date() - chrono::Duration::days(59);
        self.incidents
            .retain(|(_, t)| t.date() >= cutoff && *t <= now);
        for dir in [root.to_owned(), root.join("Retired")] {
            if dir.is_symlink() {
                continue;
            }
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some((kind, when)) = name.to_str().and_then(incident) else {
                    continue;
                };
                if when.date() >= cutoff
                    && when <= now
                    && entry.file_type().is_ok_and(|t| t.is_file())
                {
                    self.incidents.insert((kind.into(), when));
                }
            }
        }
    }

    /// Drop all but the most recent `keep` days.
    pub fn prune(&mut self, keep: usize) {
        while self.days.len() > keep {
            self.days.pop_first();
        }
    }

    /// Plain-text report of the most recent `days` days, oldest first, with a total line.
    pub fn render(&self, days: usize) -> String {
        let recent: Vec<(&String, &DayStats)> = {
            let mut v: Vec<_> = self.days.iter().rev().take(days.max(1)).collect();
            v.reverse();
            v
        };
        if recent.iter().all(|(_, d)| d.total_secs() <= 0.0) {
            return "No pressure history yet. guardiand (0.8+) records it as it samples; \
                    check back after it has run for a while.\n"
                .to_string();
        }

        let mut out = String::from(
            "Share of sampled time at each pressure level\n\
             date          clear  strained  critical   changes  to-critical   sampled\n",
        );
        let mut total = DayStats::default();
        for (day, d) in &recent {
            total.add(d);
            out.push_str(&row(day, d));
        }
        if recent.len() > 1 {
            out.push_str(&row("total", &total));
        }

        let critical_pct = percent(total.critical_secs, total.total_secs());
        out.push('\n');
        if critical_pct > CRITICAL_TARGET_PERCENT {
            out.push_str(&format!(
                "Critical {critical_pct:.1}% of sampled time, above the {CRITICAL_TARGET_PERCENT:.0}% target. \
                 Check `pressure_reasons` in ~/.guardian/state.json for what is driving it.\n"
            ));
        } else {
            out.push_str(&format!(
                "Critical {critical_pct:.1}% of sampled time, within the {CRITICAL_TARGET_PERCENT:.0}% target.\n"
            ));
        }
        out
    }
}

fn percent(part: f64, whole: f64) -> f64 {
    if whole <= 0.0 {
        0.0
    } else {
        part / whole * 100.0
    }
}

fn row(label: &str, d: &DayStats) -> String {
    let t = d.total_secs();
    format!(
        "{:<12} {:>5.0}%  {:>7.0}%  {:>7.0}%  {:>8}  {:>11}  {:>7.1}h\n",
        label,
        percent(d.clear_secs, t),
        percent(d.strained_secs, t),
        percent(d.critical_secs, t),
        d.transitions,
        d.critical_entries,
        t / 3600.0
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotated_incidents_survive_restart_but_expire_after_two_windows() {
        let dir = std::env::temp_dir().join(format!("guardian-incidents-{}", std::process::id()));
        fs::create_dir_all(dir.join("Retired")).unwrap();
        for name in [
            "panic-full-2026-12-19-085549.0002.panic",
            "Retired/Kernel-2026-12-19-085549.ips",
            "JetsamEvent-2026-12-18-110708.ips",
            "JetsamEvent-2026-12-20-110708.ips",
            "JetsamEvent-2026-12-18-110708.bad.ips",
            "App-2026-12-19-110708.ips",
        ] {
            fs::write(dir.join(name), "private").unwrap();
        }
        let mut stats: PressureStats = serde_json::from_str(r#"{"days":{}}"#).unwrap();
        let now = "2026-12-19T12:00:00".parse().unwrap();
        stats.collect_incidents(&dir, now);
        fs::remove_dir_all(&dir).unwrap();
        let saved = serde_json::to_string(&stats).unwrap();
        assert!(!saved.contains("private"));
        assert!(saved.contains("kernel_panics"));
        assert!(saved.contains("jetsam_events"));
        let mut restored: PressureStats = serde_json::from_str(&saved).unwrap();
        restored.collect_incidents(&dir, now);
        assert_eq!(restored.incidents.len(), 2);
        restored.collect_incidents(&dir, now + chrono::Duration::days(60));
        assert!(restored.incidents.is_empty());
    }

    #[test]
    fn records_time_against_the_right_level() {
        let mut s = PressureStats::default();
        s.record("2026-11-19", PressureLevel::Clear, 2.0);
        s.record("2026-11-19", PressureLevel::Strained, 4.0);
        s.record("2026-11-19", PressureLevel::Critical, 6.0);
        let d = &s.days["2026-11-19"];
        assert_eq!((d.clear_secs, d.strained_secs, d.critical_secs), (2.0, 4.0, 6.0));
        assert_eq!(d.total_secs(), 12.0);
    }

    #[test]
    fn ignores_nonsense_durations() {
        let mut s = PressureStats::default();
        s.record("d", PressureLevel::Clear, -1.0);
        s.record("d", PressureLevel::Clear, f64::NAN);
        s.record("d", PressureLevel::Clear, 0.0);
        assert!(s.days.is_empty());
    }

    #[test]
    fn counts_transitions_and_critical_entries() {
        let mut s = PressureStats::default();
        s.record_transition("d", PressureLevel::Strained);
        s.record_transition("d", PressureLevel::Critical);
        s.record_transition("d", PressureLevel::Strained);
        assert_eq!(s.days["d"].transitions, 3);
        assert_eq!(s.days["d"].critical_entries, 1);
    }

    #[test]
    fn prune_keeps_the_newest_days() {
        let mut s = PressureStats::default();
        for day in ["2026-11-17", "2026-11-18", "2026-11-19"] {
            s.record(day, PressureLevel::Clear, 1.0);
        }
        s.prune(2);
        assert_eq!(
            s.days.keys().cloned().collect::<Vec<_>>(),
            vec!["2026-11-18".to_string(), "2026-11-19".to_string()]
        );
    }

    #[test]
    fn empty_history_says_so() {
        assert!(PressureStats::default().render(7).starts_with("No pressure history"));
    }

    #[test]
    fn render_reports_shares_and_flags_a_missed_target() {
        let mut s = PressureStats::default();
        s.record("2026-11-18", PressureLevel::Clear, 3600.0);
        s.record("2026-11-19", PressureLevel::Strained, 1800.0);
        s.record("2026-11-19", PressureLevel::Critical, 1800.0);
        s.record_transition("2026-11-19", PressureLevel::Critical);
        let text = s.render(7);
        assert!(text.contains("2026-11-18"), "{text}");
        assert!(text.contains("total"), "{text}");
        // 1800 s critical of 7200 s sampled.
        assert!(text.contains("Critical 25.0% of sampled time, above the 5% target"), "{text}");
    }

    #[test]
    fn render_limits_to_the_requested_days() {
        let mut s = PressureStats::default();
        s.record("2026-11-18", PressureLevel::Critical, 3600.0);
        s.record("2026-11-19", PressureLevel::Clear, 3600.0);
        let text = s.render(1);
        assert!(!text.contains("2026-11-18"), "{text}");
        assert!(text.contains("within the 5% target"), "{text}");
    }

    #[test]
    fn round_trips_through_json_and_tolerates_missing_fields() {
        let mut s = PressureStats::default();
        s.record("d", PressureLevel::Strained, 5.0);
        let back: PressureStats = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        let sparse: PressureStats = serde_json::from_str(r#"{"days":{"d":{"clear_secs":1.0}}}"#).unwrap();
        assert_eq!(sparse.days["d"].clear_secs, 1.0);
        assert_eq!(sparse.days["d"].transitions, 0);
    }
}
