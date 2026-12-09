//! Text new bug issues to a phone through Azure Communication Services SMS.
//!
//! Every sentinel run does this for each tenant in `S10_BUG_SMS_TENANTS`:
//! 1. read the channel cursor (`sms-bugs:<tenant>`), which is the ingest time
//!    we've already texted up to;
//! 2. list the tenant's issues over the last 30 days;
//! 3. pick the ones that need a text: new issues (first seen at or after the
//!    cursor) and regressions (resolved issues seen again since they were
//!    resolved and since the cursor). Ignored issues and titles on the ignore
//!    list are skipped;
//!    Also spikes: open issues we've already texted about (or that predate
//!    the cursor) that are suddenly firing far above their usual rate. Each
//!    issue's spike text has a 6-hour cooldown;
//! 4. send one digest SMS per tenant and move the cursor forward only if ACS
//!    accepted it for at least one recipient. A failed send is retried on the
//!    next run.
//!
//! On the very first run a channel only sets its cursor to "now", so turning
//! this on doesn't text you the whole backlog.
//!
//! To mute an issue, mark it `ignored` in the console. Marking it `resolved`
//! means you'll get a text if it comes back.
//!
//! Env (the feature is off unless all of the first four are set):
//!   S10_BUG_SMS_TENANTS          comma list, e.g. `rust-blog`
//!   S10_ACS_CONNECTION_STRING    `endpoint=…;accesskey=…` (Key Vault reference)
//!   S10_SMS_FROM                 the ACS phone number, E.164 (`+18005550100`)
//!   S10_SMS_TO                   comma list of E.164 recipients (Key Vault reference)
//!   S10_BUG_SMS_IGNORE           optional comma list of title substrings to
//!                                skip (case-insensitive). Defaults to the
//!                                known noise: `s10 canary,Script error.`
//!   S10_BUG_SMS_MAX_ISSUES       optional, issues listed per text (default 3)
//!   S10_CONSOLE_URL              optional, added as a link at the end of the text
//!   S10_BUG_SMS_SKIP_ENVIRONMENTS optional comma list; issues whose latest
//!                                event has `resource.environment` in it are not
//!                                texted. Default `development,dev,local,test`.
//!                                Set to `none` to text every environment.
//!   S10_BUG_SMS_SPIKE_MIN        optional, events since the last run before an
//!                                already-known open issue counts as spiking
//!                                (default 20; 0 turns spike texts off)
//!   S10_BUG_SMS_SPIKE_FACTOR     optional, how many times its usual rate the
//!                                issue must be firing at (default 10)
//!   S10_BUG_SMS_QUIET_HOURS      optional `start-end` in local hours, e.g. `22-7`.
//!                                Nothing is texted then; everything waits for one
//!                                digest at the first run after quiet hours end
//!   S10_BUG_SMS_TZ               optional IANA zone for quiet hours, e.g.
//!                                `America/Los_Angeles` (default UTC)
//!   S10_ANTHROPIC_API_KEY        optional; adds a one-line impact guess under each
//!                                issue (see impact.rs)

use s10_core::store::{IssueRow, RawStore};

use crate::acs::{self, AcsCredentials};
use crate::impact::{self, ImpactConfig};

const LOOKBACK_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const ISSUE_LIMIT: i64 = 500;
const DEFAULT_IGNORE: &str = "s10 canary,Script error.";
const DEFAULT_SKIP_ENVIRONMENTS: &str = "development,dev,local,test";
/// Most envelopes fetched per run (to check environment and feed the impact
/// guess). Picks past this are kept without a check.
const ENVELOPE_LOOKUPS: usize = 20;
const SPIKE_COOLDOWN_MS: i64 = 6 * 60 * 60 * 1000;
/// Floor for the recent window, so a run moments after the last one can't
/// turn two events into an enormous rate.
const MIN_WINDOW_MS: i64 = 5 * 60 * 1000;
/// Floor for the baseline span, so an issue first seen an hour ago isn't
/// compared against a rate computed over a few minutes.
const MIN_BASELINE_MS: i64 = 60 * 60 * 1000;
const TITLE_MAX_CHARS: usize = 70;

#[derive(Debug)]
pub struct Config {
    pub tenants: Vec<String>,
    pub creds: AcsCredentials,
    pub from: String,
    pub to: Vec<String>,
    pub ignore: Vec<String>,
    /// Lowercased environments whose bugs aren't texted.
    pub skip_environments: Vec<String>,
    pub max_issues: usize,
    pub spike: SpikeRule,
    pub quiet: Option<QuietHours>,
    pub console_url: Option<String>,
    pub impact: Option<ImpactConfig>,
}

fn csv(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

impl Config {
    /// `Ok(None)` means the feature is turned off (no tenants configured).
    /// `Err` means it's half configured, which the caller logs loudly.
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let Some(tenants) = var("S10_BUG_SMS_TENANTS").map(|s| csv(&s)) else {
            return Ok(None);
        };
        if tenants.is_empty() {
            return Ok(None);
        }
        let conn = var("S10_ACS_CONNECTION_STRING").ok_or_else(|| {
            anyhow::anyhow!("S10_BUG_SMS_TENANTS set but S10_ACS_CONNECTION_STRING is not")
        })?;
        let from = var("S10_SMS_FROM")
            .ok_or_else(|| anyhow::anyhow!("S10_BUG_SMS_TENANTS set but S10_SMS_FROM is not"))?;
        let to = csv(&var("S10_SMS_TO").unwrap_or_default());
        if to.is_empty() {
            anyhow::bail!("S10_BUG_SMS_TENANTS set but S10_SMS_TO is empty");
        }
        for n in to.iter().chain(std::iter::once(&from)) {
            if !is_e164(n) {
                // Don't echo the number: recipients are personal data.
                anyhow::bail!("an SMS phone number is not in E.164 form (+<country><number>)");
            }
        }
        Ok(Some(Self {
            tenants,
            creds: AcsCredentials::parse(&conn)?,
            from,
            to,
            ignore: csv(&var("S10_BUG_SMS_IGNORE").unwrap_or_else(|| DEFAULT_IGNORE.to_string())),
            skip_environments: skip_environments(var("S10_BUG_SMS_SKIP_ENVIRONMENTS").as_deref()),
            max_issues: var("S10_BUG_SMS_MAX_ISSUES")
                .and_then(|v| v.parse().ok())
                .filter(|n: &usize| *n > 0)
                .unwrap_or(3),
            console_url: var("S10_CONSOLE_URL").map(|u| u.trim_end_matches('/').to_string()),
            impact: ImpactConfig::from_env(),
            quiet: QuietHours::parse(
                var("S10_BUG_SMS_QUIET_HOURS").as_deref(),
                var("S10_BUG_SMS_TZ").as_deref(),
            )?,
            spike: SpikeRule {
                min_events: var("S10_BUG_SMS_SPIKE_MIN")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(SpikeRule::default().min_events),
                factor: var("S10_BUG_SMS_SPIKE_FACTOR")
                    .and_then(|v| v.parse().ok())
                    .filter(|f: &f64| *f >= 1.0)
                    .unwrap_or(SpikeRule::default().factor),
            },
        }))
    }
}

/// Local hours when nothing is texted. `start` is inclusive and `end`
/// exclusive, and the range may wrap midnight (`22-7`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QuietHours {
    pub start: u32,
    pub end: u32,
    pub tz: chrono_tz::Tz,
}

impl QuietHours {
    /// `Ok(None)` when unset or empty-ranged (`7-7`); `Err` for a value that
    /// doesn't parse, so a typo is logged instead of silently texting at 3am.
    pub fn parse(hours: Option<&str>, tz: Option<&str>) -> anyhow::Result<Option<Self>> {
        let Some(hours) = hours.map(str::trim).filter(|h| !h.is_empty()) else {
            return Ok(None);
        };
        let (a, b) = hours
            .split_once('-')
            .ok_or_else(|| anyhow::anyhow!("S10_BUG_SMS_QUIET_HOURS must look like 22-7"))?;
        let hour = |v: &str| -> anyhow::Result<u32> {
            v.trim()
                .parse::<u32>()
                .ok()
                .filter(|h| *h < 24)
                .ok_or_else(|| anyhow::anyhow!("S10_BUG_SMS_QUIET_HOURS hours must be 0-23"))
        };
        let (start, end) = (hour(a)?, hour(b)?);
        let tz = match tz.map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) => t
                .parse::<chrono_tz::Tz>()
                .map_err(|_| anyhow::anyhow!("S10_BUG_SMS_TZ is not an IANA time zone: {t}"))?,
            None => chrono_tz::UTC,
        };
        Ok((start != end).then_some(Self { start, end, tz }))
    }

    pub fn contains(&self, now_ms: i64) -> bool {
        use chrono::{TimeZone, Timelike};
        let Some(local) = self.tz.timestamp_millis_opt(now_ms).single() else {
            return false;
        };
        let h = local.hour();
        if self.start < self.end {
            (self.start..self.end).contains(&h)
        } else {
            h >= self.start || h < self.end
        }
    }
}

fn skip_environments(raw: Option<&str>) -> Vec<String> {
    match raw.map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("none") => Vec::new(),
        Some(v) => csv(&v.to_lowercase()),
        None => csv(DEFAULT_SKIP_ENVIRONMENTS),
    }
}

/// `resource.environment` of an envelope, lowercased. Older envelopes put it
/// at the top level, so that's checked too.
pub fn environment_of(envelope: &serde_json::Value) -> Option<String> {
    envelope
        .pointer("/resource/environment")
        .or_else(|| envelope.get("environment"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
}

/// Drop picks whose latest event came from a skipped environment.
/// `envelopes[i]` is the latest envelope for `picks[i]` (`Null` if unknown);
/// unknown environments are kept, since a missed bug costs more than a text.
pub fn drop_skipped_environments<'a>(
    picks: Vec<(&'a IssueRow, Why)>,
    envelopes: Vec<serde_json::Value>,
    skip: &[String],
) -> (Vec<(&'a IssueRow, Why)>, Vec<serde_json::Value>) {
    let mut envelopes = envelopes.into_iter();
    picks
        .into_iter()
        .map(|p| (p, envelopes.next().unwrap_or(serde_json::Value::Null)))
        .filter(|(_, env)| match environment_of(env) {
            Some(e) => !skip.contains(&e),
            None => true,
        })
        .unzip()
}

fn is_e164(n: &str) -> bool {
    let digits = n.strip_prefix('+').unwrap_or("");
    (8..=15).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    New,
    Regression,
    /// An already-known open issue firing far above its usual rate:
    /// `recent` events in the last `minutes`.
    Spike {
        recent: i64,
        minutes: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpikeRule {
    /// Events since the last run needed before an issue can count as
    /// spiking. 0 turns spike texts off.
    pub min_events: i64,
    /// How many times its baseline rate the issue must be firing at.
    pub factor: f64,
}

impl Default for SpikeRule {
    fn default() -> Self {
        Self {
            min_events: 20,
            factor: 10.0,
        }
    }
}

/// Open issues that were already known before `cursor_ms` and are now firing
/// far above their usual rate. `recent` maps fingerprint to the event count
/// in `[cursor_ms, now_ms)`; `rows` covers the 30-day lookback ending at now.
pub fn spikes<'a>(
    rows: &'a [IssueRow],
    recent: &std::collections::HashMap<String, i64>,
    cursor_ms: i64,
    now_ms: i64,
    ignore: &[String],
    rule: SpikeRule,
) -> Vec<(&'a IssueRow, Why)> {
    if rule.min_events <= 0 {
        return Vec::new();
    }
    let ignore: Vec<String> = ignore.iter().map(|s| s.to_lowercase()).collect();
    let window_ms = (now_ms - cursor_ms).max(MIN_WINDOW_MS);
    let lookback_start = now_ms.saturating_sub(LOOKBACK_MS);
    rows.iter()
        .filter(|r| r.status == "open" && r.first_seen_ms < cursor_ms)
        .filter(|r| {
            let title = r.title.to_lowercase();
            !ignore.iter().any(|i| title.contains(i.as_str()))
        })
        .filter_map(|r| {
            let n = *recent.get(&r.fingerprint)?;
            if n < rule.min_events {
                return None;
            }
            let baseline = (r.count - n).max(0) as f64;
            let baseline_ms =
                (cursor_ms - r.first_seen_ms.max(lookback_start)).max(MIN_BASELINE_MS) as f64;
            let recent_rate = n as f64 / window_ms as f64;
            let baseline_rate = baseline / baseline_ms;
            (recent_rate >= rule.factor * baseline_rate).then_some((
                r,
                Why::Spike {
                    recent: n,
                    minutes: (window_ms + 59_999) / 60_000,
                },
            ))
        })
        .collect()
}

/// Which issues need a text, newest first.
pub fn select<'a>(
    rows: &'a [IssueRow],
    cursor_ms: i64,
    ignore: &[String],
) -> Vec<(&'a IssueRow, Why)> {
    let ignore: Vec<String> = ignore.iter().map(|s| s.to_lowercase()).collect();
    let mut picks: Vec<(&IssueRow, Why)> = rows
        .iter()
        .filter(|r| {
            let title = r.title.to_lowercase();
            !ignore.iter().any(|i| title.contains(i.as_str()))
        })
        .filter_map(|r| match r.status.as_str() {
            "open" if r.first_seen_ms >= cursor_ms => Some((r, Why::New)),
            "resolved" if r.last_seen_ms >= cursor_ms && r.last_seen_ms > r.status_updated_ms => {
                Some((r, Why::Regression))
            }
            _ => None,
        })
        .collect();
    picks.sort_by_key(|p| std::cmp::Reverse(p.0.last_seen_ms));
    picks
}

fn truncate(s: &str, max: usize) -> String {
    let one_line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= max {
        one_line
    } else {
        // "..." rather than "…": one non-GSM character turns every SMS
        // segment from 160 characters into 70.
        format!("{}...", one_line.chars().take(max - 3).collect::<String>())
    }
}

/// The digest text. Kept short: SMS bills per 160-character segment (70 when
/// the text has emoji or other non-GSM characters). `impacts[i]` is the
/// impact guess for `picks[i]`, if there is one.
pub fn render(
    tenant: &str,
    picks: &[(&IssueRow, Why)],
    impacts: &[Option<String>],
    max: usize,
    console_url: Option<&str>,
) -> String {
    let new = picks.iter().filter(|p| p.1 == Why::New).count();
    let reg = picks.iter().filter(|p| p.1 == Why::Regression).count();
    let spiking = picks.len() - new - reg;
    let mut head = Vec::new();
    if new > 0 {
        head.push(format!("{new} new"));
    }
    if reg > 0 {
        head.push(format!("{reg} regressed"));
    }
    if spiking > 0 {
        head.push(format!("{spiking} spiking"));
    }
    let mut out = format!(
        "s10 {tenant}: {} issue{}",
        head.join(", "),
        if picks.len() == 1 { "" } else { "s" }
    );
    for (i, (row, why)) in picks.iter().take(max).enumerate() {
        let tag = match why {
            Why::New => String::new(),
            Why::Regression => " [regressed]".to_string(),
            Why::Spike { recent, minutes } => format!(" [spike: {recent} in {minutes}m]"),
        };
        let users = if row.affected_users > 0 {
            format!(
                ", {} user{}",
                row.affected_users,
                if row.affected_users == 1 { "" } else { "s" }
            )
        } else {
            String::new()
        };
        out.push_str(&format!(
            "\n- {}{tag} (x{}{users})",
            truncate(&row.title, TITLE_MAX_CHARS),
            row.count
        ));
        if let Some(Some(guess)) = impacts.get(i) {
            out.push_str(&format!("\n  Impact (guess): {guess}"));
        }
    }
    if picks.len() > max {
        out.push_str(&format!("\n+{} more", picks.len() - max));
    }
    if let Some(url) = console_url {
        out.push_str(&format!("\n{url}/bug"));
    }
    out
}

/// One run for every configured tenant. Never returns an error: SMS is a side
/// channel and must not fail the sentinel's alert evaluation.
pub async fn run(store: &dyn RawStore, client: &reqwest::Client, cfg: &Config, now_ms: i64) {
    for tenant in &cfg.tenants {
        if let Err(e) = run_tenant(store, client, cfg, tenant, now_ms).await {
            tracing::warn!(tenant = %tenant, error = %e, "bug SMS run failed; will retry next cycle");
        }
    }
}

async fn run_tenant(
    store: &dyn RawStore,
    client: &reqwest::Client,
    cfg: &Config,
    tenant: &str,
    now_ms: i64,
) -> anyhow::Result<()> {
    let channel = format!("sms-bugs:{tenant}");
    let Some(cursor) = store.get_notify_cursor(&channel).await? else {
        store.set_notify_cursor(&channel, now_ms).await?;
        tracing::info!(tenant = %tenant, "bug SMS channel started; existing issues skipped");
        return Ok(());
    };
    if cfg.quiet.is_some_and(|q| q.contains(now_ms)) {
        // Leave the cursor alone: everything since the last text goes out in
        // one digest at the first run after quiet hours end.
        return Ok(());
    }
    let rows = store
        .issues(
            tenant,
            now_ms.saturating_sub(LOOKBACK_MS),
            now_ms,
            ISSUE_LIMIT,
        )
        .await?;
    let mut picks = select(&rows, cursor, &cfg.ignore);
    let mut spike_keys = Vec::new();
    if cfg.spike.min_events > 0 {
        let recent: std::collections::HashMap<String, i64> = store
            .issues(tenant, cursor, now_ms, ISSUE_LIMIT)
            .await?
            .into_iter()
            .map(|r| (r.fingerprint, r.count))
            .collect();
        for (row, why) in spikes(&rows, &recent, cursor, now_ms, &cfg.ignore, cfg.spike) {
            let key = format!("sms-spike:{tenant}:{}", row.fingerprint);
            let last = store.get_notify_cursor(&key).await?.unwrap_or(0);
            if now_ms - last >= SPIKE_COOLDOWN_MS {
                picks.push((row, why));
                spike_keys.push(key);
            }
        }
        picks.sort_by_key(|p| std::cmp::Reverse(p.0.last_seen_ms));
    }
    if picks.is_empty() {
        store.set_notify_cursor(&channel, now_ms).await?;
        return Ok(());
    }
    let envelopes = latest_envelopes(store, tenant, &picks).await;
    let (picks, envelopes) = drop_skipped_environments(picks, envelopes, &cfg.skip_environments);
    if picks.is_empty() {
        tracing::info!(tenant = %tenant, "bug SMS: only skipped-environment issues; nothing to text");
        store.set_notify_cursor(&channel, now_ms).await?;
        return Ok(());
    }
    let impacts = impacts(client, cfg, tenant, &picks, &envelopes).await;
    let text = render(
        tenant,
        &picks,
        &impacts,
        cfg.max_issues,
        cfg.console_url.as_deref(),
    );
    let accepted = acs::send_sms(client, &cfg.creds, &cfg.from, &cfg.to, &text).await?;
    tracing::info!(tenant = %tenant, issues = picks.len(), accepted, recipients = cfg.to.len(), "bug SMS sent");
    if accepted == 0 {
        anyhow::bail!("ACS accepted the request but no recipient was successful");
    }
    store.set_notify_cursor(&channel, now_ms).await?;
    // Start each texted spike's cooldown. A spike dropped by the environment
    // filter still gets one, which is fine: it wasn't worth a text either.
    for key in spike_keys {
        store.set_notify_cursor(&key, now_ms).await?;
    }
    Ok(())
}

/// The latest envelope for each pick (`Null` when missing or past the lookup
/// cap). Lookup errors are logged and treated as missing.
async fn latest_envelopes(
    store: &dyn RawStore,
    tenant: &str,
    picks: &[(&IssueRow, Why)],
) -> Vec<serde_json::Value> {
    let mut out = Vec::with_capacity(picks.len());
    for (i, (row, _)) in picks.iter().enumerate() {
        if i >= ENVELOPE_LOOKUPS {
            out.push(serde_json::Value::Null);
            continue;
        }
        out.push(
            match store
                .get_envelope(Some(tenant), &row.latest_signal_id)
                .await
            {
                Ok(Some(env)) => env,
                Ok(None) => serde_json::Value::Null,
                Err(e) => {
                    tracing::warn!(tenant = %tenant, error = %e, "bug SMS: envelope lookup failed");
                    serde_json::Value::Null
                }
            },
        );
    }
    out
}

/// Impact guesses for the issues that make it into the text. Each one is
/// best effort: a failed model call leaves that line off.
async fn impacts(
    client: &reqwest::Client,
    cfg: &Config,
    tenant: &str,
    picks: &[(&IssueRow, Why)],
    envelopes: &[serde_json::Value],
) -> Vec<Option<String>> {
    let Some(icfg) = &cfg.impact else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ((row, _), envelope) in picks.iter().zip(envelopes).take(cfg.max_issues) {
        match impact::guess(client, icfg, &row.title, envelope).await {
            Ok(g) => out.push(Some(g)),
            Err(e) => {
                tracing::warn!(tenant = %tenant, error = %e, "impact guess failed; texting without it");
                out.push(None);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(title: &str, status: &str, first: i64, last: i64, updated: i64) -> IssueRow {
        IssueRow {
            fingerprint: format!("fp-{title}"),
            title: title.to_string(),
            count: 4,
            first_seen_ms: first,
            last_seen_ms: last,
            affected_users: 2,
            latest_signal_id: "01J".into(),
            severity: "error".into(),
            status: status.to_string(),
            status_updated_ms: updated,
        }
    }

    fn ignore() -> Vec<String> {
        csv(DEFAULT_IGNORE)
    }

    #[test]
    fn picks_new_and_regressed_skips_old_ignored_and_noise() {
        let cursor = 1_000;
        let rows = vec![
            row("TypeError: x is undefined", "open", 1_500, 1_600, 0), // new
            row("old but still happening", "open", 500, 1_700, 0),     // already texted
            row("came back", "resolved", 100, 1_800, 900),             // regression
            row("stayed fixed", "resolved", 100, 800, 900),            // quiet
            row("seen before the fix only", "resolved", 100, 1_200, 1_300),
            row("muted", "ignored", 1_500, 1_900, 0),
            row("s10 canary — startup probe", "open", 1_500, 1_900, 0),
            row("Script error.", "open", 1_500, 1_900, 0),
        ];
        let picks = select(&rows, cursor, &ignore());
        let got: Vec<(&str, Why)> = picks.iter().map(|(r, w)| (r.title.as_str(), *w)).collect();
        assert_eq!(
            got,
            vec![
                ("came back", Why::Regression),
                ("TypeError: x is undefined", Why::New)
            ]
        );
    }

    #[test]
    fn first_seen_exactly_at_cursor_counts_as_new() {
        // The query window is [from, now), and the cursor is set to that run's
        // now, so an issue first seen at exactly the cursor wasn't in the
        // previous run's results.
        let rows = vec![row("edge", "open", 1_000, 1_000, 0)];
        assert_eq!(select(&rows, 1_000, &[]).len(), 1);
    }

    #[test]
    fn digest_is_short_and_caps_the_list() {
        let rows: Vec<IssueRow> = (0..5)
            .map(|i| row(&format!("Error number {i}"), "open", 10, 100 - i, 0))
            .collect();
        let picks = select(&rows, 0, &[]);
        let text = render("rust-blog", &picks, &[], 3, Some("https://console.example"));
        assert!(text.starts_with("s10 rust-blog: 5 new issues"));
        assert_eq!(text.matches("\n- ").count(), 3);
        assert!(text.contains("+2 more"));
        assert!(text.ends_with("https://console.example/bug"));
        assert!(text.contains("(x4, 2 users)"));
    }

    #[test]
    fn long_and_multiline_titles_are_flattened() {
        let long = format!("Boom\n  at {}", "x".repeat(200));
        let rows = vec![row(&long, "open", 10, 10, 0)];
        let text = render("t", &select(&rows, 0, &[]), &[], 3, None);
        let line = text.lines().nth(1).unwrap();
        assert!(line.starts_with("- Boom at x"));
        assert!(line.contains("..."));
        assert!(
            text.is_ascii(),
            "non-GSM characters would shrink SMS segments"
        );
        assert!(line.chars().count() < TITLE_MAX_CHARS + 25);
    }

    #[test]
    fn impact_lines_go_under_their_issue() {
        let rows = vec![
            row("First error", "open", 10, 20, 0),
            row("Second error", "open", 10, 10, 0),
        ];
        let picks = select(&rows, 0, &[]);
        let impacts = vec![
            None,
            Some("Likely the RSS feed route; feed readers get a 500.".into()),
        ];
        let text = render("t", &picks, &impacts, 3, None);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[1], "- First error (x4, 2 users)");
        assert_eq!(lines[2], "- Second error (x4, 2 users)");
        assert_eq!(
            lines[3],
            "  Impact (guess): Likely the RSS feed route; feed readers get a 500."
        );
    }

    #[test]
    fn dev_environment_bugs_are_dropped_unknown_ones_kept() {
        let rows = vec![
            row("prod bug", "open", 10, 40, 0),
            row("dev bug", "open", 10, 30, 0),
            row("legacy dev bug", "open", 10, 20, 0),
            row("no envelope", "open", 10, 10, 0),
        ];
        let picks = select(&rows, 0, &[]);
        let envs = vec![
            serde_json::json!({ "resource": { "environment": "production" } }),
            serde_json::json!({ "resource": { "environment": "Development" } }),
            serde_json::json!({ "environment": "dev" }),
            serde_json::Value::Null,
        ];
        let (kept, kept_envs) = drop_skipped_environments(picks, envs, &skip_environments(None));
        let titles: Vec<&str> = kept.iter().map(|p| p.0.title.as_str()).collect();
        assert_eq!(titles, vec!["prod bug", "no envelope"]);
        assert_eq!(kept_envs.len(), 2);
        assert_eq!(kept_envs[0]["resource"]["environment"], "production");
    }

    #[test]
    fn skip_environment_setting() {
        assert_eq!(skip_environments(Some("none")), Vec::<String>::new());
        assert_eq!(
            skip_environments(Some("Staging, QA")),
            vec!["staging", "qa"]
        );
        assert!(skip_environments(None).contains(&"development".to_string()));
    }

    fn rowfp(fp: &str, count: i64, first: i64) -> IssueRow {
        let mut r = row(fp, "open", first, 1_000_000_000, 0);
        r.fingerprint = fp.to_string();
        r.count = count;
        r
    }

    #[test]
    fn spikes_need_volume_and_a_rate_jump() {
        const MIN: i64 = 60_000;
        const DAY: i64 = 24 * 60 * MIN;
        let now = 40 * DAY;
        let cursor = now - 5 * MIN;
        let rows = vec![
            // ~10/day for 10 days, then 50 in 5 minutes: spike.
            rowfp("hot", 150, now - 10 * DAY),
            // 50 in 5 minutes, but it always runs ~14k/day: steady, no spike.
            rowfp("busy", 50 + 10 * 14_400, now - 10 * DAY),
            // A big jump in rate, but only 5 events: below the minimum.
            rowfp("small", 6, now - 10 * DAY),
            // New since the cursor: that's a "new" text, not a spike.
            rowfp("fresh", 60, now - MIN),
        ];
        let recent: std::collections::HashMap<String, i64> =
            [("hot", 50), ("busy", 50), ("small", 5), ("fresh", 60)]
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect();
        let got = spikes(&rows, &recent, cursor, now, &[], SpikeRule::default());
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0.fingerprint, "hot");
        assert_eq!(
            got[0].1,
            Why::Spike {
                recent: 50,
                minutes: 5
            }
        );

        let off = SpikeRule {
            min_events: 0,
            ..SpikeRule::default()
        };
        assert!(spikes(&rows, &recent, cursor, now, &[], off).is_empty());
    }

    #[test]
    fn spike_shows_in_the_digest() {
        let rows = [rowfp("ChunkLoadError", 300, 0)];
        let picks = vec![(
            &rows[0],
            Why::Spike {
                recent: 42,
                minutes: 5,
            },
        )];
        let text = render("rust-blog", &picks, &[], 3, None);
        assert!(text.starts_with("s10 rust-blog: 1 spiking issue"));
        assert!(text.contains("- ChunkLoadError [spike: 42 in 5m] (x300, 2 users)"));
    }

    #[test]
    fn quiet_hours_wrap_midnight_and_follow_the_time_zone() {
        use chrono::TimeZone;
        let q = QuietHours::parse(Some("22-7"), Some("America/Los_Angeles"))
            .unwrap()
            .unwrap();
        let at = |y, m, d, h| {
            chrono_tz::America::Los_Angeles
                .with_ymd_and_hms(y, m, d, h, 30, 0)
                .unwrap()
                .timestamp_millis()
        };
        assert!(q.contains(at(2026, 11, 29, 23)));
        assert!(q.contains(at(2026, 11, 30, 3)));
        assert!(!q.contains(at(2026, 11, 30, 7)));
        assert!(!q.contains(at(2026, 11, 30, 12)));
        assert!(!q.contains(at(2026, 7, 1, 21))); // summer time too

        let day = QuietHours::parse(Some("9-17"), None).unwrap().unwrap();
        assert_eq!(day.tz, chrono_tz::UTC);
        assert!(day.contains(
            chrono::Utc
                .with_ymd_and_hms(2026, 1, 1, 9, 0, 0)
                .unwrap()
                .timestamp_millis()
        ));
        assert!(!day.contains(
            chrono::Utc
                .with_ymd_and_hms(2026, 1, 1, 17, 0, 0)
                .unwrap()
                .timestamp_millis()
        ));
    }

    #[test]
    fn quiet_hours_parsing() {
        assert_eq!(QuietHours::parse(None, None).unwrap(), None);
        assert_eq!(QuietHours::parse(Some("7-7"), None).unwrap(), None);
        assert!(QuietHours::parse(Some("22"), None).is_err());
        assert!(QuietHours::parse(Some("22-24"), None).is_err());
        assert!(QuietHours::parse(Some("22-7"), Some("Mars/Olympus")).is_err());
    }

    #[test]
    fn e164_validation() {
        assert!(is_e164("+18005550100"));
        assert!(!is_e164("18005550100"));
        assert!(!is_e164("+1 800 555 0100"));
        assert!(!is_e164("+123"));
    }
}
