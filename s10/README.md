# S10

S10 is a self-hosted telemetry platform. One service takes in product analytics, errors, logs, metrics, traces and LLM calls. The data lands in one Postgres table that you can query over HTTP, through a web console, or from an AI agent over MCP. At small scale it covers what teams usually buy PostHog, Sentry, Datadog and Langfuse for. Sentry SDKs and OpenTelemetry exporters can send to it unchanged.

## What S10 can do

**Collect from almost anything**

- Browser and Node.js SDKs ([`@s10/web`](packages/s10-web/), [`@s10/node`](packages/s10-node/)) send events, page views, identities, errors with breadcrumbs and a DOM snapshot, Core Web Vitals, logs, spans and metrics.
- A Sentry-compatible DSN endpoint, so existing Sentry SDKs work by changing one URL.
- OTLP/HTTP endpoints for traces, metrics and logs. Payloads are stored but not yet parsed.
- Vendor adapters for PostHog, GA4, Segment, Mixpanel, Plausible, Meta, Stripe, GitHub, Sentry, Lighthouse and axe. Data arrives through signed webhooks or scheduled pulls with resumable cursors.
- `@s10/web` can mirror each call to PostHog, GA4 or the Meta pixel, so you call one API and every destination gets the event.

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
- The [console](services/s10-console/) is a Next.js UI covering all of the above. It also serves a token-protected feed of live prod errors (`GET /api/guardian/prod-errors`) for Guardian's **Prod Errors** dashboard tab. The feed is off unless `S10_CONSOLE_GUARDIAN_TOKEN` is set; `S10_CONSOLE_PUBLIC_URL` sets the base of its deep links. It includes an **Ask** panel where Claude answers questions in plain English using read-only query tools and returns a chart you can pin to a board.
- `s10-mcp` gives coding agents the same read access (`query_signals`, `aggregate_signals`, `recent_bugs`, `get_bug_context`, `get_logs`, `list_tenants`). `switch_mode` lets an agent preview what a lower role can see.
- Feature flags use OpenFeature ([`@s10/openfeature`](packages/s10-openfeature/)). Flags are evaluated by flagd from versioned JSON, and a baked-in snapshot is used when flagd is unavailable.
- Reverse ETL can send conversions back to Meta's Conversions API. It is off by default.

**Not there yet:** OTLP payloads are stored but not parsed into spans. The Sentry release and source-map upload endpoints are stubs. Session replay is not supported.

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

The S10 SDKs retain the license declarations in their package manifests.

## Guardian alerts

Deploy the updated console with its existing Microsoft Entra and S10 Query settings. Guardian uses the console’s device-code sign-in and stores its own eight-hour alert session in the macOS login Keychain. The console keeps the S10 Query admin key on the server. Alerts appear after Sentinel writes its first rule states.
