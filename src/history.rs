//! The last hour of samples, thinned to one point every ten seconds
//! (`~/.guardian/history.json`).
//!
//! `state.json` holds only the latest sample, so anything that draws a trend had to collect
//! its own and started empty. The daemon keeps this short history instead and saves it about
//! once a minute; it survives a daemon restart.

use crate::classifier::PressureLevel;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

const HISTORY_JSON: &str = "history.json";
/// Seconds of samples averaged into one point.
pub const BUCKET_SECS: i64 = 10;
/// How far back the history reaches.
pub const WINDOW_SECS: i64 = 3600;

/// One point: the mean of the samples in a ten-second bucket.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct HistoryPoint {
    /// Unix time (seconds) of the bucket's last sample.
    pub t: i64,
    pub cpu_percent: f64,
    pub memory_available_gb: f64,
    pub swap_used_percent: f64,
    /// The highest level published during the bucket: clear | strained | critical.
    pub pressure: String,
}

/// One sample as the daemon measured it.
#[derive(Clone, Copy, Debug)]
pub struct HistorySample {
    pub cpu_percent: f64,
    pub memory_available_gb: f64,
    pub swap_used_percent: f64,
    pub pressure: PressureLevel,
}

#[derive(Clone, Debug)]
struct Bucket {
    started: i64,
    samples: u32,
    cpu_sum: f64,
    memory_sum: f64,
    swap_sum: f64,
    pressure: PressureLevel,
}

#[derive(Serialize, Deserialize, Default)]
struct HistoryFile {
    #[serde(default)]
    bucket_secs: i64,
    #[serde(default)]
    points: Vec<HistoryPoint>,
}

#[derive(Clone, Debug, Default)]
pub struct History {
    points: VecDeque<HistoryPoint>,
    bucket: Option<Bucket>,
    last_sample: Option<i64>,
}

pub fn history_path() -> PathBuf {
    crate::config::guardian_dir().join(HISTORY_JSON)
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

impl History {
    /// Read the saved history, keeping only points inside the window that ends at `now`.
    /// A missing or unreadable file is simply no history.
    pub fn load(path: &Path, now: i64) -> Self {
        let file: HistoryFile = fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let mut points: Vec<HistoryPoint> = file
            .points
            .into_iter()
            // A point from the future means the clock was changed; it would never age out.
            .filter(|p| p.t <= now && now - p.t <= WINDOW_SECS)
            .filter(|p| {
                p.cpu_percent.is_finite()
                    && p.memory_available_gb.is_finite()
                    && p.swap_used_percent.is_finite()
            })
            .collect();
        points.sort_by_key(|p| p.t);
        Self {
            points: points.into(),
            bucket: None,
            last_sample: None,
        }
    }

    /// Add one sample taken at `now` (Unix seconds). A point is emitted once a bucket has
    /// covered [`BUCKET_SECS`].
    #[cfg(test)]
    pub fn record(&mut self, now: i64, sample: HistorySample) {
        self.record_with_interval(now, sample, 2);
    }

    pub fn record_with_interval(&mut self, now: i64, sample: HistorySample, interval: u64) {
        if !(sample.cpu_percent.is_finite()
            && sample.memory_available_gb.is_finite()
            && sample.swap_used_percent.is_finite())
        {
            return;
        }
        let max_gap = (interval as i64).saturating_mul(3).max(2 * BUCKET_SECS);
        if self.last_sample.is_some_and(|last| now < last || now - last > max_gap) {
            self.bucket = None;
            self.points.retain(|point| point.t < now);
        }
        self.last_sample = Some(now);
        let bucket = self.bucket.get_or_insert(Bucket {
            started: now,
            samples: 0,
            cpu_sum: 0.0,
            memory_sum: 0.0,
            swap_sum: 0.0,
            pressure: PressureLevel::Clear,
        });
        bucket.samples += 1;
        bucket.cpu_sum += sample.cpu_percent;
        bucket.memory_sum += sample.memory_available_gb;
        bucket.swap_sum += sample.swap_used_percent;
        bucket.pressure = bucket.pressure.max(sample.pressure);

        if now - bucket.started >= BUCKET_SECS {
            let n = bucket.samples as f64;
            let point = HistoryPoint {
                t: now,
                cpu_percent: round1(bucket.cpu_sum / n),
                memory_available_gb: round2(bucket.memory_sum / n),
                swap_used_percent: round1(bucket.swap_sum / n),
                pressure: bucket.pressure.to_string(),
            };
            // The next bucket covers the samples after this one.
            self.bucket = Some(Bucket {
                started: now,
                samples: 0,
                cpu_sum: 0.0,
                memory_sum: 0.0,
                swap_sum: 0.0,
                pressure: PressureLevel::Clear,
            });
            if self.points.back().is_some_and(|last| last.t >= now) {
                // Clock moved back across saved points: drop what is now in the future.
                self.points.retain(|p| p.t < now);
            }
            self.points.push_back(point);
        }
        while self.points.front().is_some_and(|p| now - p.t > WINDOW_SECS) {
            self.points.pop_front();
        }
    }

    pub fn points(&self) -> impl Iterator<Item = &HistoryPoint> {
        self.points.iter()
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Write the history atomically (temporary file, then rename).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let file = HistoryFile {
            bucket_secs: BUCKET_SECS,
            points: self.points.iter().cloned().collect(),
        };
        let json = serde_json::to_string(&file)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        let tmp = path.with_extension("json.tmp");
        let result = fs::write(&tmp, json).and_then(|()| fs::rename(&tmp, path));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(cpu: f64, pressure: PressureLevel) -> HistorySample {
        HistorySample {
            cpu_percent: cpu,
            memory_available_gb: 2.0,
            swap_used_percent: 50.0,
            pressure,
        }
    }

    /// A scratch file that is removed when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("guardian-history-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir.join(HISTORY_JSON))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            if let Some(dir) = self.0.parent() {
                let _ = fs::remove_dir_all(dir);
            }
        }
    }

    #[test]
    fn does_not_average_samples_across_sleep() {
        let mut h = History::default();
        h.record(1000, sample(90.0, PressureLevel::Critical));
        for now in (4600..=4610).step_by(2) {
            h.record(now, sample(10.0, PressureLevel::Clear));
        }
        let point = h.points().next().unwrap();
        assert_eq!(point.t, 4610);
        assert_eq!(point.cpu_percent, 10.0);
        assert_eq!(point.pressure, "clear");
    }

    #[test]
    fn averages_a_bucket_and_keeps_its_highest_level() {
        let mut h = History::default();
        // Samples every 2 s: the first bucket closes ten seconds after its first sample.
        let levels = [
            PressureLevel::Clear,
            PressureLevel::Critical,
            PressureLevel::Strained,
            PressureLevel::Clear,
            PressureLevel::Clear,
            PressureLevel::Clear,
        ];
        for (i, level) in levels.iter().enumerate() {
            assert!(h.is_empty());
            h.record(1000 + 2 * i as i64, sample(10.0 * (i as f64 + 1.0), *level));
        }
        let points: Vec<_> = h.points().cloned().collect();
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].t, 1010);
        assert!((points[0].cpu_percent - 35.0).abs() < 1e-9);
        assert_eq!(points[0].pressure, "critical");

        // The next bucket holds only the samples after that point.
        for i in 1..=5 {
            h.record(1010 + 2 * i, sample(80.0, PressureLevel::Clear));
        }
        let points: Vec<_> = h.points().cloned().collect();
        assert_eq!(points.len(), 2);
        assert_eq!(points[1].t, 1020);
        assert!((points[1].cpu_percent - 80.0).abs() < 1e-9);
        assert_eq!(points[1].pressure, "clear");
    }

    #[test]
    fn a_slow_sample_interval_emits_one_point_per_sample() {
        let mut h = History::default();
        for i in 0..4 {
            h.record_with_interval(1000 + 30 * i, sample(5.0, PressureLevel::Clear), 30);
        }
        // The first sample only opens the first bucket.
        assert_eq!(h.len(), 3);
    }

    #[test]
    fn drops_points_older_than_the_window() {
        let mut h = History::default();
        let mut now = 0;
        while now <= WINDOW_SECS * 2 {
            h.record(now, sample(1.0, PressureLevel::Clear));
            now += 2;
        }
        let first = h.points().next().unwrap().t;
        let last = h.points().last().unwrap().t;
        assert!(last - first <= WINDOW_SECS);
        assert!(h.len() <= (WINDOW_SECS / BUCKET_SECS) as usize + 1);
        assert!(h.len() >= (WINDOW_SECS / BUCKET_SECS) as usize - 1);
    }

    #[test]
    fn ignores_samples_that_are_not_numbers() {
        let mut h = History::default();
        for i in 0..10 {
            h.record(1000 + 2 * i, sample(f64::NAN, PressureLevel::Clear));
        }
        assert!(h.is_empty());
    }

    #[test]
    fn a_clock_set_back_does_not_leave_points_out_of_order() {
        let mut h = History::default();
        for i in 0..50 {
            h.record(10_000 + 2 * i, sample(1.0, PressureLevel::Clear));
        }
        for i in 0..50 {
            h.record(10_040 + 2 * i, sample(1.0, PressureLevel::Clear));
        }
        let times: Vec<i64> = h.points().map(|p| p.t).collect();
        assert!(times.windows(2).all(|w| w[0] < w[1]), "{times:?}");
    }

    #[test]
    fn saves_and_loads_what_is_still_inside_the_window() {
        let scratch = Scratch::new("roundtrip");
        let mut h = History::default();
        for i in 0..100 {
            h.record(5000 + 2 * i, sample(42.0, PressureLevel::Strained));
        }
        h.save(&scratch.0).unwrap();

        let reloaded = History::load(&scratch.0, 5200);
        assert_eq!(
            reloaded.points().cloned().collect::<Vec<_>>(),
            h.points().cloned().collect::<Vec<_>>()
        );
        // An hour and a bit later every saved point has aged out.
        assert!(History::load(&scratch.0, 5200 + WINDOW_SECS + 1).is_empty());
        // Points dated after "now" are not trusted.
        assert!(History::load(&scratch.0, 4000).is_empty());
    }

    #[test]
    fn a_missing_or_broken_file_is_empty_history() {
        let scratch = Scratch::new("broken");
        assert!(History::load(&scratch.0, 100).is_empty());
        fs::write(&scratch.0, "{ not json").unwrap();
        assert!(History::load(&scratch.0, 100).is_empty());
    }
}
