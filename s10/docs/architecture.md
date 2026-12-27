# What the system depends on

`GET /v1/architecture` answers one question: when something outside our code breaks or changes,
what of ours does it reach? Cloudflare is the first provider. This note says how the model works
and how to add the next one.

## The model

Every provider sends the same four things. The types are in
[`architecture.rs`](../services/s10/s10-core/src/architecture.rs).

- **Nodes:** a provider, one of our services, a domain, a hostname, or an origin.
- **Links:** what depends on what, and how we know. `observed` means we recorded a call.
  `declared` means a provider's settings say so. `inferred` means we recognized a name.
- **Health:** `ok`, `degraded`, `down` or `unknown`. Nothing starts as `ok`. A provider nobody
  connected is `unknown`. So is one that has not reported for 26 hours.
- **Changes:** what was done, when, and to what. Never who did it.

A snapshot also lists its **gaps**, the things it could not read. "Changes are not known" and "no
changes" are different answers.

One pull sends one snapshot as one envelope (`kind = raw`, name `architecture.snapshot`). The answer
uses the newest one from each provider, so there is no new table and no second copy to keep right.

## Turn on Cloudflare

1. Create an API token with **Zone Read** and **DNS Read**, limited to the zones you want. Add
   **Audit Logs Read** only if you want to see changes. Give it nothing else. S10 only reads.
2. Keep the token in your secret store, and give it to the source runner as
   `S10_CLOUDFLARE_TOKEN`.
3. Run the source runner about once an hour with `S10_PULL_SOURCE=cloudflare`. Set
   `S10_CLOUDFLARE_ACCOUNT` to read changes, and `S10_CLOUDFLARE_ZONES` to keep only some zones.

What stays out of S10: origin IP addresses, TXT records, comments, and the name, email and IP
address of whoever made a change.

## What it cannot tell you yet

- Whether one hostname is up. An active domain is set up, which is not the same as working.
- Workers, tunnels, load balancers and firewall rules. Each needs one more read permission.
- Calls our services make, unless they send client spans with `server.address`.
- Which service of ours stands behind a hostname. DNS does not say, and we do not guess.

## Does the model fit a second provider?

We checked it on paper against Azure Container Apps before settling it.

| In the model | Cloudflare | Azure Container Apps |
|---|---|---|
| Node | zone, hostname, origin | app, custom domain, registry |
| Declared link | DNS record, proxy setting | ingress target, image reference |
| Health | public status page | revision state, Service Health |
| Change | audit log | Activity Log |
| Left out | actor, origin address | caller, private addresses |

Nothing needed a new field. Azure would send `service` nodes, which Cloudflare cannot. That would
close the last gap above: its custom domains join our services to the hostnames that Cloudflare
serves. That makes it the best next provider.
