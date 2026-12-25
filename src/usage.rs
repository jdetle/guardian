//! How well this computer is used (`guardian usage`).
//!
//! Guardian aims for a machine that is busy and still comfortable. Every sampled second goes
//! into one of three groups:
//!
//! - **past redline**: pressure was `critical`. We judge this by pressure and never by a CPU
//!   number, because a build that runs every core flat out on a cool machine is good use.
//! - **idle**: pressure was `clear` and the CPU sat under `[usage] idle_cpu_percent`.
//! - **useful**: everything else.
//!
//! Time when the Mac slept or guardiand did not run is in none of them.

use crate::classifier::PressureLevel;
use serde::{Deserialize, Serialize};

/// Settings for `[usage]`.
#[derive(Deserialize, Serialize, Clone, Debug)]
pub struct UsageConfig {
    /// Below this CPU use, with no pressure, the machine counts as idle.
    #[serde(default = "default_idle_cpu_percent")]
    pub idle_cpu_percent: f64,
}

impl Default for UsageConfig {
    fn default() -> Self {
        Self {
            idle_cpu_percent: default_idle_cpu_percent(),
        }
    }
}

fn default_idle_cpu_percent() -> f64 {
    10.0
}

/// Seconds in each group.
#[derive(Serialize, Deserialize, Default, Clone, Copy, Debug, PartialEq)]
pub struct Use {
    #[serde(default)]
    pub idle_secs: f64,
    #[serde(default)]
    pub useful_secs: f64,
    #[serde(default)]
    pub past_redline_secs: f64,
}

impl Use {
    pub fn record(&mut self, level: PressureLevel, cpu_percent: f64, secs: f64, idle_below: f64) {
        if !secs.is_finite() || secs <= 0.0 || !cpu_percent.is_finite() {
            return;
        }
        match level {
            PressureLevel::Critical => self.past_redline_secs += secs,
            PressureLevel::Clear if cpu_percent < idle_below => self.idle_secs += secs,
            _ => self.useful_secs += secs,
        }
    }

    pub fn total_secs(&self) -> f64 {
        self.idle_secs + self.useful_secs + self.past_redline_secs
    }

    fn add(&mut self, other: &Use) {
        self.idle_secs += other.idle_secs;
        self.useful_secs += other.useful_secs;
        self.past_redline_secs += other.past_redline_secs;
    }

    fn share(&self, part: f64) -> f64 {
        let whole = self.total_secs();
        if whole <= 0.0 {
            0.0
        } else {
            part / whole * 100.0
        }
    }

    fn row(&self, label: &str) -> String {
        format!(
            "{label:<12} {:>4.0}%  {:>5.0}%  {:>11.0}%  {:>7.1}h\n",
            self.share(self.idle_secs),
            self.share(self.useful_secs),
            self.share(self.past_redline_secs),
            self.total_secs() / 3600.0
        )
    }
}

/// The report for `days`, oldest first.
pub fn render(days: &[(&str, Use)]) -> String {
    let days: Vec<_> = days.iter().filter(|(_, u)| u.total_secs() > 0.0).collect();
    if days.is_empty() {
        return "No usage history yet. guardiand (0.20+) records it as it samples; \
                check back after it has run for a while.\n"
            .to_string();
    }
    let mut out = String::from("How this computer spent its time\ndate          idle  useful  past redline  sampled\n");
    let mut total = Use::default();
    for (day, day_use) in &days {
        total.add(day_use);
        out.push_str(&day_use.row(day));
    }
    if days.len() > 1 {
        out.push_str(&total.row("total"));
    }
    out.push('\n');
    out.push_str(&advice(&total));
    out
}

/// One sentence about what to do. Too much pressure comes first, because it costs work.
fn advice(total: &Use) -> String {
    let past = total.share(total.past_redline_secs);
    let idle = total.share(total.idle_secs);
    if past > crate::stats::CRITICAL_TARGET_PERCENT {
        format!(
            "Past redline {past:.1}% of the time. Run fewer agents at once, or move some work \
             to another machine.\n"
        )
    } else if idle > 50.0 {
        format!("Idle {idle:.0}% of the time. There is room for more work on this machine.\n")
    } else {
        "Well used: busy most of the time, and rarely past redline.\n".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressure_and_not_cpu_decides_the_redline() {
        let mut u = Use::default();
        u.record(PressureLevel::Clear, 100.0, 5.0, 10.0);
        assert_eq!((u.useful_secs, u.past_redline_secs), (5.0, 0.0), "flat out and cool is useful");
        u.record(PressureLevel::Critical, 2.0, 3.0, 10.0);
        assert_eq!(u.past_redline_secs, 3.0, "a quiet CPU does not excuse critical memory");
        u.record(PressureLevel::Clear, 9.9, 7.0, 10.0);
        u.record(PressureLevel::Strained, 1.0, 1.0, 10.0);
        assert_eq!((u.idle_secs, u.useful_secs), (7.0, 6.0));
    }

    #[test]
    fn nonsense_is_ignored() {
        let mut u = Use::default();
        for (cpu, secs) in [(f64::NAN, 1.0), (5.0, f64::NAN), (5.0, -1.0), (5.0, 0.0)] {
            u.record(PressureLevel::Clear, cpu, secs, 10.0);
        }
        assert_eq!(u, Use::default());
    }

    #[test]
    fn the_report_adds_up_and_says_what_to_do() {
        let day = |idle_secs, useful_secs, past_redline_secs| Use {
            idle_secs,
            useful_secs,
            past_redline_secs,
        };
        let hour = 3600.0;
        let text = render(&[("2026-12-22", day(hour, 0.0, 0.0)), ("2026-12-23", day(0.0, 3.0 * hour, 0.0))]);
        assert!(text.contains("total          25%     75%            0%      4.0h"), "{text}");
        assert!(text.contains("Well used"), "{text}");
        assert!(render(&[("d", day(8.0, 2.0, 0.0))]).contains("room for more work"));
        assert!(render(&[("d", day(8.0, 1.0, 1.0))]).contains("Run fewer agents"));
        assert!(render(&[]).starts_with("No usage history"));
        assert!(render(&[("old", Use::default())]).starts_with("No usage history"));
    }
}
