# S10

S10 is a self-hosted telemetry platform. One service takes in product analytics, errors, logs, metrics, traces and LLM calls. The data lands in one Postgres table that you can query over HTTP, through a web console, or from an AI agent over MCP. At small scale it covers what teams usually buy PostHog, Sentry, Datadog and Langfuse for. Sentry SDKs and OpenTelemetry exporters can send to it unchanged.

## Tune AI spending alerts per customer

Add a rule like this to your existing Sentinel rules file (`S10_ALERT_RULES_PATH`).
Use a unique rule ID per tenant and operation. Replace the sample runbook with your own.

```yaml
  - id: shop-chat-cost
    title: Chat spending above the usual range
    tenant_id: shop
    runbook_url: https://example.org/runbooks/chat-cost
    source: { type: adaptive_llm_cost, operation: chat, floor_usd: 5, factor: 2 }
    window_minutes: 60
    comparison: gt
    threshold: 40
```

Each evaluation compares this tenant’s estimated spend for `ai.operation=chat`
in the last hour with twice the median of the three preceding hours.
The effective threshold stays between $5 and $40. It starts at $40 if
any historical window lacks observations. A silent current window leaves
alert state unchanged. Check pricing coverage and use a separate absence rule
for missing telemetry. Alerts do not enforce billing limits.

## What S10 can do

**Collect from almost anything**

- Browser and Node.js SDKs ([`@s10/web`](packages/s10-web/), [`@s10/node`](packages/s10-node/)) send events, page views, identities, errors with breadcrumbs and a DOM snapshot, Core Web Vitals, logs, spans and metrics.
- A Sentry-compatible DSN endpoint, so existing Sentry SDKs work by changing one URL.
- OTLP/HTTP endpoints for traces, metrics and logs. Traces become queryable spans. Metrics and logs remain encoded.
- Vendor adapters for PostHog, GA4, Segment, Mixpanel, Plausible, Meta, Stripe, GitHub, Sentry, Lighthouse and axe. Data arrives through signed webhooks or scheduled pulls with resumable cursors.
- `@s10/web` can mirror each call to PostHog, GA4 or the Meta pixel, so you call one API and every destination gets the event.

**SDK delivery under pressure**

The browser and Node SDKs share one in-flight batch per client and back off after transient failures. In runtimes with `AbortSignal.timeout`, batch requests time out after 15 seconds. Cyclic attributes and BigInts are omitted before recording breadcrumbs so the remaining crash details can still be sent. Client queues live in memory and can be lost on process exit. Page-hide delivery is best effort.

**Keep the data safe**

- Every write goes to a write-ahead log before Postgres, so accepted data survives a database outage and is replayed afterwards.
- Bug reports, logs and LLM generation bodies are scrubbed at ingest for secrets and emails (API keys, auth headers, cookies, tokens, JWTs, private keys) using [`scrub-rules.yaml`](services/s10/scrub-rules.yaml). The service records which rule fired, never the value. Other envelope kinds are not scrubbed, so don't put PII in event attributes.
- A per-tenant cardinality guard rejects label explosions before they reach storage.
- Multi-tenant RBAC with three roles. Operators see every tenant. Tenant admins see one. Viewers see their own data in full and their coworkers' data anonymized, and never see prompt or completion text.

**Answer questions** ([query API](services/s10/openapi.query.yaml))

| Area | What you get |
|---|---|
| Product analytics | Ordered funnels, cohort retention, stickiness, breakdowns by any allowlisted dimension, unique visitors, top pages and referrers |
| Errors | Errors grouped into issues by fingerprint, affected users, stack trace, breadcrumbs, DOM snapshot, correlated logs. Resolve, ignore or reopen, with regression detection. |
| Performance | Web Vitals and span latency (count, errors, average, sum) by route or time bucket |
| Tracing | Trace trees, plus "everything around this trace or user" correlation across page views, logs, spans and errors |
| LLM usage | Cost and tokens by model, provider or operation. Measured or estimated cost from [`pricing.yaml`](services/s10/pricing.yaml). Per-call generation log. AI operation reliability (success, retries, latency, failure reasons) and lookup by provider request ID. |
| Operations | Alert rules as code with runbook links, uptime checks, application log search, container log lookup around a signal, ingest rejections and scrub audit |

**Act on it**

- `s10-sentinel` evaluates alert rules and uptime checks and sends notifications. It can text a digest of new or spiking issues, with an optional one-line guess from Claude at the user impact.
- The [console](services/s10-console/) is a Next.js UI covering all of the above. It also serves a token-protected feed of live prod errors (`GET /api/guardian/prod-errors`) for Guardian's **Prod Errors** dashboard tab. The feed is off unless `S10_CONSOLE_GUARDIAN_TOKEN` is set; `S10_CONSOLE_PUBLIC_URL` sets the base of its deep links. The Overview lists which kinds of data have arrived, what each one answers, and a command that sends an example of the missing ones. Set `S10_PUBLIC_INGEST_URL` to fill in the ingest address in those commands. It includes an **Ask** panel where Claude answers questions in plain English using read-only query tools and returns a chart you can pin to a board.
- **Cloud cost** (`/cost`) shows the hosting bill that [Guardian](../README.md#watch-the-cloud-bill-guardian-cloud) reads, with what to fix first. A bill over its ceiling shows above every screen until it is fixed. **Ask Claude** proposes a cheaper design. The console prices each change itself, and drops any that name an unknown resource or cannot work. Set `ANTHROPIC_API_KEY` to use it.
- `s10-mcp` gives coding agents the same read access (`query_signals`, `aggregate_signals`, `recent_bugs`, `get_bug_context`, `get_logs`, `list_tenants`). `switch_mode` lets an agent preview what a lower role can see.
- Feature flags use OpenFeature ([`@s10/openfeature`](packages/s10-openfeature/)). Flags are evaluated by flagd from versioned JSON, and a baked-in snapshot is used when flagd is unavailable.
- Reverse ETL can send conversions back to Meta's Conversions API. It is off by default.

## Integration status and setup check

| Integration | Available | Limit |
|---|---|---|
| Native envelopes | Ingest and read-back by signal ID | HTTP 202 may include individual rejections |
| OTLP/HTTP | JSON and protobuf traces | Traces are also stored whole. Metrics and logs are stored raw only |
| Sentry | Error envelopes and issue grouping | No source-map resolution, so a minified browser stack names a bundle and no source file |
| Browser replay | [Opt-in masked capture](packages/s10-web/README.md#session-replay) | No console player |

**Errors by source file.** `GET /v1/files/evidence?service=<name>` lists the
source files a service's errors passed through, and says how many errors it could
not place. It works for stacks that name source files: Node, Python, Rust, and
browser code that is not minified. To name commits too, have each deploy call
`POST /v2/releases` with `service`, `version` and `commit_sha`. If your service
sits in a folder of a monorepo, add `path_prefix`. The full shapes are in
[`openapi.query.yaml`](services/s10/openapi.query.yaml).

**Migration for release jobs.** `POST /v2/releases` stores a release and
returns 201. It returned 501 before. `/v2/releases/{release_id}/files` still
returns 501 and stores nothing, so keep your existing store for source maps.

From `s10/`, run `python3 scripts/setup-probe.py` with trusted `INGEST_URL`,
`QUERY_URL`, `TENANT`, `INGEST_KEY` and a tenant admin `QUERY_KEY` in the
environment. Use a test tenant. Each run stores one synthetic `s10.setup.probe`
event. A successful run prints its ID after reading it back from the expected
tenant. The default is ten polls spaced half a second apart. Set PROBE_POLLS
to a value between 1 and 120 to tune the wait. A nonzero exit identifies the failed stage. A read-back failure after
acceptance warrants checking query scope and database health before retrying.

## Layout
- [Rust services](services/s10/) include ingest, query, alert evaluation, source ingestion, and MCP.
- [Console](services/s10-console/) is the Next.js web UI.
- [SDK packages](packages/) cover browser and Node.js instrumentation, the signal schema, and OpenFeature.
- OpenAPI specs: [ingest](services/s10/openapi.ingest.yaml) and [query](services/s10/openapi.query.yaml) (see [openapi.README.md](services/s10/openapi.README.md)).

From this directory, install Bun dependencies and run the SDK tests:

```sh
bun install --frozen-lockfile
(cd packages/s10-schema && bun run build)
bun run test:all-ts
```

Run the Rust tests from this directory with a current stable Rust toolchain:

```sh
cargo test --locked --manifest-path services/s10/Cargo.toml --workspace
```

To explore the console with its mock query backend, run from this directory:

```sh
cd services/s10-console
bun install --frozen-lockfile
bun e2e/mock/server.ts  # leave running in this terminal
# In a second terminal, from s10/services/s10-console:
bun run dev:local
```

To record a video tour of every console page (one video per capability, written to `tour-results/`):

```sh
cd services/s10-console
npx playwright test -c playwright.tour.config.ts
```

## License

Free for hobbyists and one-person businesses, including commercial use.
Businesses with two or more people need a paid enterprise license, even
if only one person uses the software. These terms apply to Jacquard,
Guardian and S10 individually and together. See the [license](LICENSE)
or [request a quote](https://jacquard.automate-ethically.com/licensing).

## Guardian alerts

Deploy the updated console with its existing Microsoft Entra and S10 Query settings. Guardian uses the console’s device-code sign-in and stores its own eight-hour alert session in the macOS login Keychain. The console keeps the S10 Query admin key on the server. Alerts appear after Sentinel writes its first rule states.

## Restore native WAL segments

Use a trusted read-only snapshot of closed segments, after applying retention
and deletion policies. The recovery job now writes directly to migrated
PostgreSQL, preserving ingest time to millisecond precision. It never calls ingest or appends a second WAL.
Replace the previous HTTP job configuration before deploying this version.
Provide `WAL_PATH`, one `TENANT`, its `INGEST_KEY`, the server's independent
`SINGULARITY_INGEST_KEYS` mapping and a scoped `DATABASE_URL` through your secret
manager. Install `s10-replay` from the ingest image or run
`cargo build --manifest-path services/s10/Cargo.toml --bin s10-replay` and set
`S10_REPLAY_BIN=services/s10/target/debug/s10-replay`.

Run `DRY_RUN=1 bash scripts/wal-replay.sh` to list native files. Set optional
`FROM_DATE` and `TO_DATE` (inclusive UTC dates). Remove DRY_RUN to restore.
Only native per-tenant s10/2 records are supported. Vendor and raw OTLP trees
are outside this job. Each segment reports verified, rejected and unsupported
counts. Preserve failed segments and review their line numbers. On interruption
rerun the same snapshot. Matching IDs are verified against stored content,
excluding only the server receipt time. Retries retain the first receipt.

## Trace walkthrough

On local test servers with PostgreSQL, set INGEST_URL, QUERY_URL, INGEST_KEY
and QUERY_KEY as for the setup probe. Set INGEST_KEY_OTHER and QUERY_KEY_OTHER
for a second disposable tenant. Run `python3 scripts/trace-smoke.py` and open the
printed paths in the console as an operator. Each tenant gets its own checkout
and inventory spans, with a 50 ms child, even though their trace IDs match.
Repeated exports reuse the same signal IDs. The first stored span wins.

`POST /v1/traces` accepts OTLP/HTTP JSON and protobuf. Use a maximum of 4,096
spans per request. Each export is also stored whole and unscrubbed, in encoded
form, even when it cannot be decoded. It can hold prompt text, so remove
anything you do not want stored before you send it. The same export sent twice
is stored once. The queryable spans keep only service, version, environment,
trace and parent IDs, scrubbed span name, kind, status and millisecond timing.
Do not put sensitive text in names. The spans omit arbitrary attributes, links,
status text and events. Invalid spans are counted in OTLP partial success. Old
encoded trace blobs are not backfilled. See the [OTLP specification](https://opentelemetry.io/docs/specs/otlp/).

## Pilot task — investigate a recovered retry

In the console mock walkthrough, open LLM → generations for rust-blog and find
provider request `req-first/429`. Identify the failed attempt and final outcome.
Compare retries across v1 and v2 for the same service and operation, check the
trace log and open the permalink. The permalink includes the request ID, tenant,
role and fixed time range. Share it only with authorized teammates.

Review the synthetic retry case and download the JSON. Feed its two mocked
responses into your retry test and compare the resulting attempt count, outcome
and duplicate tool calls with the expected values. The example is a template
for 429 handling, not a replay of a production request.

On live data, comparison requires service name, service version and ai.operation
on generation spans. Operations are assigned to their last attempt. The table
shows associations within one window, not proof that a release caused an error.
Trace correlation reads up to 200 signals and displays up to ten log titles.
Run the mocked workflow with `bunx playwright test e2e/ai-operation.spec.ts --project=console`
in `services/s10-console` after installing its dependencies and Chromium.

## Single-operator local installation

From s10/ on a trusted machine with Python 3 and Docker Compose v2 or later, run:

```sh
python3 -B scripts/local-init.py
docker pull postgres:16-alpine
docker compose --env-file .env.s10-local build
docker compose --env-file .env.s10-local up -d --wait --pull never --no-build
python3 -B scripts/local-probe.py
```

Pull postgres:16-alpine before startup if it is absent. Building needs the internet. Once built, keep all three images locally for disconnected startup. The database stays on an internal network. The other services also use a bridge for loopback port publishing. Their runtime does not require internet access. Use a host firewall if you need enforced egress restrictions. The local console omits third-party fonts, self-reporting and Entra sign-in. External integrations and hosted Ask are unconfigured.

Open http://127.0.0.1:13000 and enter LOCAL_LOGIN_TOKEN from .env.s10-local. The one local account has operator permissions for the entire installation. Keep this development stack on loopback. Never publish the ports, configuration or rendered Compose output. Do not use a shared machine or proxy. Applications can send to http://127.0.0.1:18080/v2/envelopes using LOCAL_WRITE_KEY for tenant local. Query uses port 18081. Treat LOCAL_ADMIN_KEY as privileged. Deployments without S10_AUTH_MODE=local retain Entra.

For browser verification, install console dependencies and Playwright Chromium first, then run node scripts/local-smoke.mjs. Shutdown with docker compose --env-file .env.s10-local down. Database and WAL volumes persist across restarts. Save the private configuration with your secure backups. To revoke operator sessions, rotate both LOCAL_LOGIN_TOKEN and LOCAL_SESSION_SECRET with fresh independent 32-byte hex values and recreate the console. Do not rotate the database secret by editing the file alone. Local development images use unoptimized Rust binaries and are not a production sizing benchmark.
