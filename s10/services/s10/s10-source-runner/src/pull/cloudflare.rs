//! Cloudflare: which hostnames it serves, what stands behind them, whether it
//! is up, and what changed.
//!
//! It only reads. Every request is a GET. Make a token with these permissions
//! and no others, limited to the zones you want to see:
//!
//! - **Zone, Zone, Read** and **Zone, DNS, Read**: required.
//! - **Account, Audit Logs, Read**: only to see changes. Leave it out and the
//!   answer says that changes are not known.
//!
//! What we keep is less than what Cloudflare sends:
//!
//! - An origin's IP address stays here. The snapshot says that an origin
//!   exists and which hostnames share it, never where it is.
//! - TXT records and comments are never kept. They hold keys and notes.
//! - The audit log's actor (name, email, IP address) is never kept.
//!
//! Env:
//!   S10_CLOUDFLARE_TOKEN     the token above
//!   S10_CLOUDFLARE_ACCOUNT   account id, to read its audit log (optional)
//!   S10_CLOUDFLARE_ZONES     comma-separated zone names to keep (optional)

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

use anyhow::Context;
use chrono::Utc;
use s10_core::architecture::{
    link, node, provider_of, Change, Evidence, Health, NodeKind, Snapshot, State, SNAPSHOT_NAME,
};
use s10_schema::envelope::{SignalEnvelope, SignalKind};
use serde_json::Value;

const API: &str = "https://api.cloudflare.com/client/v4";
const STATUS: &str = "https://www.cloudflarestatus.com/api/v2/status.json";
const CHANGES_BACK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// The most pages read for one list. Past it, the snapshot says it is not whole.
const MAX_PAGES: usize = 20;
/// The most hostnames in one snapshot.
const MAX_HOSTS: usize = 2000;

pub async fn run(tenant: &str, ingest_url: &str, ingest_key: &str) -> anyhow::Result<()> {
    let token = std::env::var("S10_CLOUDFLARE_TOKEN").context("S10_CLOUDFLARE_TOKEN required")?;
    let optional = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    let source = Cloudflare {
        api: API.to_string(),
        status: STATUS.to_string(),
        token,
        account: optional("S10_CLOUDFLARE_ACCOUNT"),
        zones: optional("S10_CLOUDFLARE_ZONES")
            .map(|z| z.split(',').map(|n| n.trim().to_lowercase()).collect()),
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            // A redirect could carry the token somewhere else.
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
    };
    let snapshot = source.snapshot(Utc::now().timestamp_millis()).await?;
    tracing::info!(
        nodes = snapshot.nodes.len(),
        links = snapshot.links.len(),
        changes = snapshot.changes.len(),
        gaps = ?snapshot.gaps,
        "cloudflare read"
    );
    super::post_envelopes(&[envelope(&snapshot, tenant)?], ingest_url, ingest_key).await
}

fn envelope(snapshot: &Snapshot, tenant: &str) -> anyhow::Result<SignalEnvelope> {
    let mut env: SignalEnvelope = serde_json::from_value(serde_json::json!({
        "signal_id": s10_schema::ulid::Ulid::generate(),
        "occurred_at": chrono::DateTime::from_timestamp_millis(snapshot.captured_ms),
        "kind": "raw",
    }))?;
    env.kind = SignalKind::Raw;
    env.name = Some(SNAPSHOT_NAME.to_string());
    env.source = snapshot.provider.clone();
    env.source_event_id = Some(format!("snapshot:{}", snapshot.captured_ms));
    env.received_via = "pull".to_string();
    env.body = Some(serde_json::to_value(snapshot)?);
    env.inject_server_fields(tenant);
    Ok(env)
}

struct Cloudflare {
    api: String,
    status: String,
    token: String,
    account: Option<String>,
    zones: Option<BTreeSet<String>>,
    http: reqwest::Client,
}

/// What Cloudflare sent, before we decide what to keep.
#[derive(Default)]
struct Read {
    /// Each zone with its DNS records.
    zones: Vec<(Value, Vec<Value>)>,
    audit: Vec<Value>,
    status: Option<Value>,
    gaps: Vec<String>,
}

impl Cloudflare {
    async fn snapshot(&self, now_ms: i64) -> anyhow::Result<Snapshot> {
        let mut read = Read::default();

        // Without the zones there is nothing to say, so this one fails the run.
        let (zones, whole) = self
            .pages("/zones", &[("per_page", "50".into())])
            .await
            .context("list zones (needs Zone Read)")?;
        if !whole {
            read.gaps.push("some zones were not read".into());
        }
        for zone in zones {
            let name = text(&zone, "name").to_lowercase();
            let id = text(&zone, "id").to_string();
            if self
                .zones
                .as_ref()
                .is_some_and(|keep| !keep.contains(&name))
                || !is_id(&id)
            {
                continue;
            }
            let path = format!("/zones/{id}/dns_records");
            let records = match self.pages(&path, &[("per_page", "1000".into())]).await {
                Ok((records, whole)) => {
                    if !whole {
                        read.gaps
                            .push(format!("some DNS records of {name} were not read"));
                    }
                    records
                }
                Err(e) => {
                    tracing::warn!(zone = %name, error = %e, "cloudflare DNS read failed");
                    read.gaps
                        .push(format!("the DNS records of {name} could not be read"));
                    Vec::new()
                }
            };
            read.zones.push((zone, records));
        }

        match self.account.as_deref() {
            None => read
                .gaps
                .push("changes are not known: no account to read".into()),
            Some(account) if !is_id(account) => {
                anyhow::bail!("S10_CLOUDFLARE_ACCOUNT is not an account id")
            }
            Some(account) => {
                let time = |ms| {
                    chrono::DateTime::<Utc>::from_timestamp_millis(ms)
                        .unwrap_or_default()
                        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                };
                let window = [
                    ("since", time(now_ms - CHANGES_BACK_MS)),
                    ("before", time(now_ms)),
                    ("limit", "1000".into()),
                ];
                let path = format!("/accounts/{account}/logs/audit");
                match self.pages(&path, &window).await {
                    Ok((audit, whole)) => {
                        read.audit = audit;
                        if !whole {
                            read.gaps.push("some changes were not read".into());
                        }
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "cloudflare audit log read failed");
                        read.gaps
                            .push("changes are not known: the audit log could not be read".into());
                    }
                }
            }
        }

        // The status page is public. The token does not go there.
        match self.http.get(&self.status).send().await {
            Ok(res) if res.status().is_success() => read.status = res.json().await.ok(),
            _ => {}
        }
        if read.status.is_none() {
            read.gaps.push("the status page could not be read".into());
        }
        Ok(to_snapshot(read, now_ms))
    }

    /// Every item of a list, and whether that is all of them.
    async fn pages(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> anyhow::Result<(Vec<Value>, bool)> {
        let mut items = Vec::new();
        let mut query: Vec<(String, String)> = query
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.clone()))
            .collect();
        let asked = query.len();
        for page in 1..=MAX_PAGES {
            let body = self.get(path, &query).await?;
            let found = body["result"].as_array().cloned().unwrap_or_default();
            let empty = found.is_empty();
            items.extend(found);
            // Some lists give a cursor, the others count pages.
            let info = &body["result_info"];
            query.truncate(asked);
            match info["cursor"].as_str().filter(|c| !c.is_empty()) {
                Some(cursor) if !empty => query.push(("cursor".into(), cursor.into())),
                _ if info["total_pages"].as_u64().unwrap_or(0) > page as u64 => {
                    query.push(("page".into(), (page + 1).to_string()));
                }
                _ => return Ok((items, true)),
            }
        }
        Ok((items, false))
    }

    /// One GET. It tries again when Cloudflare says to slow down.
    async fn get(&self, path: &str, query: &[(String, String)]) -> anyhow::Result<Value> {
        let mut attempt = 0;
        loop {
            let res = self
                .http
                .get(format!("{}{path}", self.api))
                .bearer_auth(&self.token)
                .query(query)
                .send()
                .await?;
            let status = res.status();
            if (status.as_u16() == 429 || status.is_server_error()) && attempt < 3 {
                let asked = res
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
                match asked {
                    Some(secs) => tokio::time::sleep(Duration::from_secs(secs.min(300))).await,
                    None => super::backoff_sleep(attempt).await,
                }
                attempt += 1;
                continue;
            }
            let body: Value = res.json().await.unwrap_or_default();
            if !status.is_success() || body["success"] != true {
                // Cloudflare's code is enough. Its message can repeat what we sent.
                anyhow::bail!(
                    "cloudflare answered {status}, code {}",
                    body["errors"][0]["code"]
                );
            }
            return Ok(body);
        }
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

/// Ids go into a path, so only what an id is made of may pass.
fn is_id(text: &str) -> bool {
    !text.is_empty() && text.len() <= 64 && text.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn host(name: &str) -> String {
    name.trim_end_matches('.').to_lowercase()
}

/// Keep the shape and drop the rest. No I/O.
fn to_snapshot(read: Read, now_ms: i64) -> Snapshot {
    let mut gaps = read.gaps;
    let mut provider = node(NodeKind::Provider, "cloudflare");
    provider.health = read
        .status
        .as_ref()
        .map_or_else(Health::default, |s| Health {
            state: match text(&s["status"], "indicator") {
                "none" => State::Ok,
                "minor" | "major" => State::Degraded,
                "critical" => State::Down,
                _ => State::Unknown,
            },
            detail: text(&s["status"], "description")
                .chars()
                .take(200)
                .collect(),
        });

    let mut nodes = BTreeMap::new();
    let mut links = Vec::new();
    // Hostnames by the address they point at. The address is a key here and
    // goes no further.
    let mut by_address: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut hosts = BTreeSet::new();
    let mut zone_ids = HashMap::new();

    for (zone, records) in &read.zones {
        let mut domain = node(NodeKind::Domain, &host(text(zone, "name")));
        // An active zone is set up. That does not mean the site is up.
        domain.health.detail = if zone["paused"] == true {
            "Cloudflare is paused for this domain".into()
        } else {
            format!("domain setup: {}", text(zone, "status"))
        };
        links.push(link(&domain, &provider, "dns_by", Evidence::Declared));
        zone_ids.insert(text(zone, "id").to_string(), domain.id.clone());

        for record in records {
            let kind = text(record, "type");
            if !matches!(kind, "A" | "AAAA" | "CNAME" | "MX") {
                continue;
            }
            let name = host(text(record, "name"));
            if !hosts.contains(&name) && hosts.len() == MAX_HOSTS {
                if !gaps.iter().any(|g| g.starts_with("only the first")) {
                    gaps.push(format!("only the first {MAX_HOSTS} hostnames are here"));
                }
                continue;
            }
            hosts.insert(name.clone());
            let from = node(NodeKind::Hostname, &name);
            links.push(link(&from, &domain, "part_of", Evidence::Declared));
            if record["proxied"] == true {
                links.push(link(&from, &provider, "proxied_by", Evidence::Declared));
            }
            if matches!(kind, "A" | "AAAA") {
                by_address
                    .entry(text(record, "content").to_string())
                    .or_default()
                    .insert(name);
            } else {
                let target = node(NodeKind::Hostname, &host(text(record, "content")));
                let relation = if kind == "MX" { "mail_by" } else { "points_to" };
                links.push(link(&from, &target, relation, Evidence::Declared));
                if let Some(company) = provider_of(&target.name) {
                    let company = node(NodeKind::Provider, company);
                    if company.id != provider.id {
                        links.push(link(&target, &company, "run_by", Evidence::Inferred));
                        nodes.insert(company.id.clone(), company);
                    }
                }
                nodes.insert(target.id.clone(), target);
            }
            nodes.insert(from.id.clone(), from);
        }
        nodes.insert(domain.id.clone(), domain);
    }

    // One origin per address, named after the first hostname that uses it.
    for names in by_address.into_values() {
        let Some(first) = names.first() else { continue };
        let origin = node(NodeKind::Origin, first);
        for name in &names {
            let from = node(NodeKind::Hostname, name);
            links.push(link(&from, &origin, "served_from", Evidence::Declared));
        }
        nodes.insert(origin.id.clone(), origin);
    }
    nodes.insert(provider.id.clone(), provider);
    links.sort_by(|a, b| (&a.from, &a.to, &a.relation).cmp(&(&b.from, &b.to, &b.relation)));
    links.dedup();

    let changes = read
        .audit
        .iter()
        .filter_map(|entry| {
            let at = chrono::DateTime::parse_from_rfc3339(text(&entry["action"], "time")).ok()?;
            let word = |v: &str| -> String {
                let safe = |c: &char| c.is_ascii_alphanumeric() || "_-. ".contains(*c);
                v.chars().filter(safe).take(60).collect()
            };
            // The type and the kind of thing. Descriptions can name people.
            let what = format!(
                "{} {}",
                word(text(&entry["resource"], "type")),
                word(text(&entry["action"], "type"))
            );
            Some(Change {
                at_ms: at.timestamp_millis(),
                what: what.trim().to_string(),
                node: zone_ids.get(text(&entry["zone"], "id")).cloned(),
                provider: None,
            })
        })
        .filter(|c| !c.what.is_empty())
        .collect();

    Snapshot {
        provider: "cloudflare".into(),
        captured_ms: now_ms,
        nodes: nodes.into_values().collect(),
        links,
        changes,
        gaps,
    }
}

#[cfg(test)]
mod tests {
    //! Every name and address here is made up.
    use super::*;
    use axum::extract::{Path, Query, State as Ax};
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::get;
    use axum::{Json, Router};
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    const TOKEN: &str = "made-up-token";
    const NOW: i64 = 1_800_000_000_000;

    #[derive(Clone, Default)]
    struct Fake {
        /// The path and whether the token came with it.
        seen: Arc<Mutex<Vec<(String, bool)>>>,
        audit_refused: bool,
    }

    impl Fake {
        fn note(&self, path: &str, headers: &HeaderMap) {
            let with_token = headers
                .get("authorization")
                .is_some_and(|v| v == "Bearer made-up-token");
            self.seen.lock().unwrap().push((path.into(), with_token));
        }
    }

    fn ok(result: Value, info: Value) -> Json<Value> {
        Json(json!({ "success": true, "errors": [], "result": result, "result_info": info }))
    }

    async fn start(fake: Fake) -> Cloudflare {
        type Q = Query<HashMap<String, String>>;
        let app = Router::new()
            .route("/zones", get(|Ax(f): Ax<Fake>, h: HeaderMap, Query(q): Q| async move {
                f.note("/zones", &h);
                match q.get("page").map(String::as_str) {
                    None => ok(json!([{ "id": "z1", "name": "shop.example", "status": "active", "paused": false }]), json!({ "page": 1, "total_pages": 2 })),
                    Some(_) => ok(json!([{ "id": "z2", "name": "other.example", "status": "pending", "paused": true }]), json!({ "page": 2, "total_pages": 2 })),
                }
            }))
            .route("/zones/:id/dns_records", get(|Ax(f): Ax<Fake>, h: HeaderMap, Path(id): Path<String>| async move {
                f.note(&format!("/zones/{id}/dns_records"), &h);
                if id == "z2" {
                    return (StatusCode::FORBIDDEN, Json(json!({ "success": false, "errors": [{ "code": 9109, "message": "made-up-token" }] })));
                }
                let r = |kind: &str, name: &str, content: &str, proxied: bool| json!({ "type": kind, "name": name, "content": content, "proxied": proxied, "comment": "call Ada" });
                (StatusCode::OK, ok(json!([
                    r("A", "shop.example", "203.0.113.7", true),
                    r("A", "api.shop.example", "203.0.113.7", false),
                    r("AAAA", "shop.example", "2001:db8::7", true),
                    r("CNAME", "docs.shop.example", "Shop.GitHub.io.", false),
                    r("MX", "shop.example", "aspmx.l.google.com", false),
                    r("TXT", "shop.example", "secret-verification=abc", false),
                ]), json!({ "count": 6 })))
            }))
            .route("/accounts/:id/logs/audit", get(|Ax(f): Ax<Fake>, h: HeaderMap, Query(q): Q| async move {
                f.note("/audit", &h);
                assert!(q["since"] < q["before"]);
                if f.audit_refused {
                    return (StatusCode::FORBIDDEN, Json(json!({ "success": false, "errors": [{ "code": 10000 }] })));
                }
                let entry = |time: &str| json!({
                    "id": "e", "action": { "time": time, "type": "update", "description": "Ada changed it", "result": "success" },
                    "resource": { "type": "dns_records", "id": "r" }, "zone": { "id": "z1", "name": "shop.example" },
                    "actor": { "email": "ada@corp.example", "ip_address": "198.51.100.9", "id": "u" },
                });
                (StatusCode::OK, if q.contains_key("cursor") {
                    ok(json!([]), json!({ "count": 0, "cursor": "again" }))
                } else {
                    ok(json!([entry("2027-01-14T10:00:00Z")]), json!({ "count": 1, "cursor": "next" }))
                })
            }))
            .route("/status", get(|Ax(f): Ax<Fake>, h: HeaderMap| async move {
                f.note("/status", &h);
                Json(json!({ "status": { "indicator": "minor", "description": "Minor Service Outage" } }))
            }))
            .with_state(fake);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Cloudflare {
            status: format!("{base}/status"),
            api: base,
            token: TOKEN.into(),
            account: Some("acc1".into()),
            zones: None,
            http: reqwest::Client::new(),
        }
    }

    #[tokio::test]
    async fn reads_the_shape_and_keeps_no_address_person_or_secret() {
        let fake = Fake::default();
        let source = start(fake.clone()).await;
        let snapshot = source.snapshot(NOW).await.unwrap();

        let has = |from: &str, relation: &str, to: &str| {
            assert!(
                snapshot.links.iter().any(|l| (
                    l.from.as_str(),
                    l.relation.as_str(),
                    l.to.as_str()
                ) == (from, relation, to)),
                "{from} {relation} {to} in {:#?}",
                snapshot.links
            );
        };
        has("host:shop.example", "proxied_by", "provider:cloudflare");
        has("host:docs.shop.example", "points_to", "host:shop.github.io");
        has("host:shop.github.io", "run_by", "provider:github");
        has("host:shop.example", "mail_by", "host:aspmx.l.google.com");
        // One server behind two names is one origin.
        has(
            "host:api.shop.example",
            "served_from",
            "origin:api.shop.example",
        );
        has(
            "host:shop.example",
            "served_from",
            "origin:api.shop.example",
        );
        let cloudflare = snapshot
            .nodes
            .iter()
            .find(|n| n.id == "provider:cloudflare")
            .unwrap();
        assert_eq!(cloudflare.health.state, State::Degraded);
        let domain = snapshot
            .nodes
            .iter()
            .find(|n| n.id == "domain:shop.example")
            .unwrap();
        assert_eq!(
            domain.health.state,
            State::Unknown,
            "set up is not the same as up"
        );
        assert_eq!(snapshot.changes.len(), 1);
        assert_eq!(snapshot.changes[0].what, "dns_records update");
        assert_eq!(
            snapshot.changes[0].node.as_deref(),
            Some("domain:shop.example")
        );
        assert_eq!(
            snapshot.gaps,
            ["the DNS records of other.example could not be read"]
        );

        let sent = serde_json::to_string(&envelope(&snapshot, "t").unwrap()).unwrap();
        for private in [
            "203.0.113",
            "2001:db8",
            "secret",
            "Ada",
            "ada@",
            "198.51.100",
            TOKEN,
        ] {
            assert!(!sent.contains(private), "{private} left this process");
        }
        for (path, with_token) in fake.seen.lock().unwrap().iter() {
            assert_eq!(*with_token, path != "/status", "{path}");
        }
    }

    #[tokio::test]
    async fn what_it_may_not_read_is_a_gap_and_not_a_quiet_week() {
        let mut source = start(Fake {
            audit_refused: true,
            ..Default::default()
        })
        .await;
        source.zones = Some(BTreeSet::from(["shop.example".to_string()]));
        let snapshot = source.snapshot(NOW).await.unwrap();
        assert!(
            !snapshot.nodes.iter().any(|n| n.name.contains("other")),
            "not asked for"
        );
        assert_eq!(
            snapshot.gaps,
            ["changes are not known: the audit log could not be read"]
        );

        source.account = None;
        source.status = "http://127.0.0.1:1/".into();
        let snapshot = source.snapshot(NOW).await.unwrap();
        assert_eq!(
            snapshot.gaps,
            [
                "changes are not known: no account to read",
                "the status page could not be read"
            ]
        );
        let cloudflare = snapshot
            .nodes
            .iter()
            .find(|n| n.id == "provider:cloudflare")
            .unwrap();
        assert_eq!(cloudflare.health.state, State::Unknown);
    }

    #[tokio::test]
    async fn a_refused_token_fails_the_run_and_stays_out_of_the_error() {
        let mut source = start(Fake::default()).await;
        source.api = format!("{}/zones/z2/dns_records?x=", source.api);
        let error = format!("{:#}", source.snapshot(NOW).await.unwrap_err());
        assert!(error.contains("9109"), "{error}");
        assert!(!error.contains(TOKEN), "{error}");
    }

    #[test]
    fn an_id_cannot_change_the_path() {
        for bad in ["", "../x", "a/b", "a?b", "a b"] {
            assert!(!is_id(bad), "{bad}");
        }
        assert!(is_id("023e105f4ecef8ad9ca31a8372d0c353"));
    }
}
