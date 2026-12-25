//! What the system depends on: the `architecture/1` model and answer.
//!
//! One model for every provider. A provider's source sends a [`Snapshot`]: the
//! things it knows about, the links between them and what changed lately. The
//! answer puts the newest snapshot from each provider together, and adds the
//! calls s10 saw our own services make.
//!
//! Two rules hold everywhere. Each link says how we know it: a provider's
//! settings **declare** it, a call we recorded **observes** it, and a name we
//! recognized only lets us **infer** it. And nothing is healthy by default: a
//! provider that nobody connected, or that stopped reporting, is `unknown`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// The envelope name a snapshot travels under. It is `kind = raw`, so product
/// analytics never counts one.
pub const SNAPSHOT_NAME: &str = "architecture.snapshot";
/// A snapshot older than this says nothing about now.
pub const STALE_MS: i64 = 26 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ok,
    Degraded,
    Down,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    #[serde(default)]
    pub state: State,
    /// Why, in a few words.
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    /// A company we rely on.
    Provider,
    /// One of our own services.
    Service,
    Domain,
    Hostname,
    /// The server behind a hostname. We never keep its address.
    Origin,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    /// `kind:name`, the same in every snapshot.
    pub id: String,
    pub kind: NodeKind,
    pub name: String,
    #[serde(default)]
    pub health: Health,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    Observed,
    Declared,
    Inferred,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    /// The node that depends.
    pub from: String,
    /// The node it depends on.
    pub to: String,
    /// What the dependency is, such as `proxied_by`.
    pub relation: String,
    pub evidence: Evidence,
    /// Calls and failed calls in the window, for an observed link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calls: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub errors: Option<i64>,
}

/// Something that changed at a provider. It never says who did it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub at_ms: i64,
    /// What was done, such as `dns_records update`.
    pub what: String,
    /// The node it was done to, when we know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

/// Everything one provider said at one moment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub provider: String,
    pub captured_ms: i64,
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub links: Vec<Link>,
    #[serde(default)]
    pub changes: Vec<Change>,
    /// What we could not read, in plain words. Empty means we read it all.
    #[serde(default)]
    pub gaps: Vec<String>,
}

/// Calls one of our services made to a host, from client spans.
#[derive(Debug, Clone, PartialEq)]
pub struct OutboundCalls {
    pub service: String,
    pub host: String,
    pub calls: i64,
    pub errors: i64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct ProviderStatus {
    pub name: String,
    /// `connected`, `stale` or `not_connected`.
    pub state: &'static str,
    pub captured_ms: Option<i64>,
    pub gaps: Vec<String>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Architecture {
    pub contract: &'static str,
    pub from_ms: i64,
    pub to_ms: i64,
    pub providers: Vec<ProviderStatus>,
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    /// Newest first.
    pub changes: Vec<Change>,
}

/// The company behind a hostname, when its ending says so.
pub fn provider_of(host: &str) -> Option<&'static str> {
    const ENDINGS: &[(&str, &str)] = &[
        ("amazonaws.com", "aws"),
        ("cloudfront.net", "aws"),
        ("api.anthropic.com", "anthropic"),
        ("api.openai.com", "openai"),
        ("api.stripe.com", "stripe"),
        ("azure.com", "azure"),
        ("azurecontainerapps.io", "azure"),
        ("azureedge.net", "azure"),
        ("azurefd.net", "azure"),
        ("azurewebsites.net", "azure"),
        ("windows.net", "azure"),
        ("cloudflare.com", "cloudflare"),
        ("pages.dev", "cloudflare"),
        ("workers.dev", "cloudflare"),
        ("fly.dev", "fly"),
        ("github.com", "github"),
        ("github.io", "github"),
        ("google.com", "google"),
        ("googleapis.com", "google"),
        ("googlehosted.com", "google"),
        ("mail.protection.outlook.com", "microsoft"),
        ("netlify.app", "netlify"),
        ("vercel-dns.com", "vercel"),
        ("vercel.app", "vercel"),
    ];
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    ENDINGS
        .iter()
        .find(|(ending, _)| {
            host.strip_suffix(ending)
                .is_some_and(|front| front.is_empty() || front.ends_with('.'))
        })
        .map(|(_, provider)| *provider)
}

/// A node with nothing known about its health.
pub fn node(kind: NodeKind, name: &str) -> Node {
    let prefix = match kind {
        NodeKind::Provider => "provider",
        NodeKind::Service => "service",
        NodeKind::Domain => "domain",
        NodeKind::Hostname => "host",
        NodeKind::Origin => "origin",
        NodeKind::Other => "other",
    };
    Node {
        id: format!("{prefix}:{name}"),
        kind,
        name: name.to_string(),
        health: Health::default(),
    }
}

/// A link with no call counts.
pub fn link(from: &Node, to: &Node, relation: &str, evidence: Evidence) -> Link {
    Link {
        from: from.id.clone(),
        to: to.id.clone(),
        relation: relation.to_string(),
        evidence,
        calls: None,
        errors: None,
    }
}

/// Put the newest snapshot of each provider and our own calls together.
pub fn build(
    snapshots: Vec<Snapshot>,
    outbound: &[OutboundCalls],
    from_ms: i64,
    to_ms: i64,
    now_ms: i64,
) -> Architecture {
    let mut nodes: BTreeMap<String, Node> = BTreeMap::new();
    let mut links: Vec<Link> = Vec::new();
    let mut changes: Vec<Change> = Vec::new();
    let mut providers: BTreeMap<String, ProviderStatus> = BTreeMap::new();

    let mut add = |node: Node| {
        let known = nodes.entry(node.id.clone()).or_insert_with(|| node.clone());
        // Somebody who knows beats somebody who does not.
        if known.health.state == State::Unknown {
            known.health = node.health;
        }
    };

    for snapshot in snapshots {
        let stale = now_ms - snapshot.captured_ms > STALE_MS;
        for mut node in snapshot.nodes {
            if stale {
                node.health = Health {
                    state: State::Unknown,
                    detail: format!("{} stopped reporting", snapshot.provider),
                };
            }
            add(node);
        }
        links.extend(snapshot.links);
        changes.extend(
            snapshot
                .changes
                .into_iter()
                .filter(|c| (from_ms..to_ms).contains(&c.at_ms))
                .map(|c| Change {
                    provider: Some(snapshot.provider.clone()),
                    ..c
                }),
        );
        providers.insert(
            snapshot.provider.clone(),
            ProviderStatus {
                name: snapshot.provider,
                state: if stale { "stale" } else { "connected" },
                captured_ms: Some(snapshot.captured_ms),
                gaps: snapshot.gaps,
            },
        );
    }

    for seen in outbound {
        let service = node(NodeKind::Service, &seen.service);
        let host = node(NodeKind::Hostname, &seen.host.to_ascii_lowercase());
        links.push(Link {
            calls: Some(seen.calls),
            errors: Some(seen.errors),
            ..link(&service, &host, "calls", Evidence::Observed)
        });
        if let Some(name) = provider_of(&seen.host) {
            let provider = node(NodeKind::Provider, name);
            links.push(link(&host, &provider, "run_by", Evidence::Inferred));
            add(provider);
        }
        add(service);
        add(host);
    }

    // The best evidence for a link comes first, and the rest are the same link.
    links.sort_by(|a, b| {
        (&a.from, &a.to, &a.relation, a.evidence).cmp(&(&b.from, &b.to, &b.relation, b.evidence))
    });
    links.dedup_by(|b, a| (&a.from, &a.to, &a.relation) == (&b.from, &b.to, &b.relation));
    // A link to something nobody described would point at nothing.
    let known: BTreeSet<&String> = nodes.keys().collect();
    links.retain(|l| known.contains(&l.from) && known.contains(&l.to));

    for node in nodes.values_mut() {
        if node.kind == NodeKind::Provider && !providers.contains_key(&node.name) {
            if node.health.state == State::Unknown && node.health.detail.is_empty() {
                node.health.detail = "not connected".to_string();
            }
            providers.insert(
                node.name.clone(),
                ProviderStatus {
                    name: node.name.clone(),
                    state: "not_connected",
                    captured_ms: None,
                    gaps: Vec::new(),
                },
            );
        }
    }
    changes.sort_by(|a, b| b.at_ms.cmp(&a.at_ms).then_with(|| a.what.cmp(&b.what)));

    Architecture {
        contract: "architecture/1",
        from_ms,
        to_ms,
        providers: providers.into_values().collect(),
        nodes: nodes.into_values().collect(),
        links,
        changes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(captured_ms: i64) -> Snapshot {
        let mut provider = node(NodeKind::Provider, "cloudflare");
        provider.health = Health {
            state: State::Ok,
            detail: "All Systems Operational".into(),
        };
        let host = node(NodeKind::Hostname, "shop.example");
        Snapshot {
            provider: "cloudflare".into(),
            captured_ms,
            links: vec![link(&host, &provider, "proxied_by", Evidence::Declared)],
            nodes: vec![provider, host],
            changes: vec![Change {
                at_ms: 5,
                what: "dns_records update".into(),
                node: None,
                provider: None,
            }],
            gaps: vec![],
        }
    }

    fn state(a: &Architecture, id: &str) -> State {
        a.nodes.iter().find(|n| n.id == id).unwrap().health.state
    }

    #[test]
    fn a_provider_that_stopped_reporting_is_not_healthy() {
        let fresh = build(vec![snapshot(100)], &[], 0, 10, 100 + STALE_MS);
        assert_eq!(state(&fresh, "provider:cloudflare"), State::Ok);
        assert_eq!(fresh.changes.len(), 1);
        let old = build(vec![snapshot(100)], &[], 0, 10, 101 + STALE_MS);
        assert_eq!(state(&old, "provider:cloudflare"), State::Unknown);
        assert_eq!(old.providers[0].state, "stale");
    }

    #[test]
    fn our_own_calls_find_providers_nobody_connected() {
        let calls = [OutboundCalls {
            service: "web".into(),
            host: "API.stripe.com".into(),
            calls: 9,
            errors: 2,
        }];
        let a = build(vec![snapshot(1)], &calls, 6, 10, 2);
        assert_eq!(state(&a, "provider:stripe"), State::Unknown);
        let stripe = a.providers.iter().find(|p| p.name == "stripe").unwrap();
        assert_eq!((stripe.state, stripe.captured_ms), ("not_connected", None));
        let call = a.links.iter().find(|l| l.relation == "calls").unwrap();
        assert_eq!((call.evidence, call.errors), (Evidence::Observed, Some(2)));
        assert!(a.changes.is_empty(), "outside the window");
    }

    #[test]
    fn a_link_keeps_its_best_evidence_and_never_dangles() {
        let mut s = snapshot(1);
        let mut guess = s.links[0].clone();
        guess.evidence = Evidence::Inferred;
        let mut lost = guess.clone();
        lost.to = "host:nowhere".into();
        s.links.splice(0..0, [guess, lost]);
        let a = build(vec![s], &[], 0, 10, 2);
        assert_eq!(a.links.len(), 1);
        assert_eq!(a.links[0].evidence, Evidence::Declared);
    }

    #[test]
    fn a_name_is_recognized_only_as_a_whole_ending() {
        assert_eq!(
            provider_of("x.eastus.azurecontainerapps.io."),
            Some("azure")
        );
        assert_eq!(provider_of("github.com"), Some("github"));
        assert_eq!(provider_of("notgithub.com"), None);
        assert_eq!(provider_of("github.com.evil.example"), None);
    }

    #[test]
    fn a_state_from_a_newer_source_is_unknown_here() {
        let h: Health = serde_json::from_str(r#"{"state":"on_fire"}"#).unwrap();
        assert_eq!(h.state, State::Unknown);
    }
}
