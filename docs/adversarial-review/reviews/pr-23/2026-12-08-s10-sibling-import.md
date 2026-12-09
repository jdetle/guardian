---
date: 2026-12-08
slug: s10-sibling-import
mode: diff-audit
status: proceed
scope: s10/** (297 files), .github/workflows/s10-rust-ci.yml, .github/workflows/s10-sdk-ci.yml, README.md
diff_base: origin/main
veto_fired: false
follow_up_open: true
caught_real_issue: pending
---

# Adversarial review — Add S10 as a sibling project (PR #23)

**Date:** 2026-12-08
**Branch:** `codex/s10-public`
**Scope:** `300 files changed, 55922 insertions(+)` — all additions. 297 under `s10/`, two new workflows, two lines in the root `README.md`. Snapshot of Platform `main` at `1a15a4b`.

Tier: **architecture / new system** (a second product lands in a public repo). No accidental reversions are possible because nothing outside `s10/` changes except two new workflow files and two README lines.

## Offense

1. **A live deployment hostname is now public.** `s10/services/s10/alerts/uptime.yaml:20` and `:34` contain the production Container Apps environment FQDN (`ca-s10-{ingest,console}.purplewave-fe0ae338.eastus2.azurecontainerapps.io`). The repo is `PUBLIC`. The file is compiled into `s10-sentinel` (`uptime.rs:10`, `include_str!`), so it is the live check config, not an example. The ingest endpoint is now a known target for unauthenticated load. Bearer auth limits what that load can do, but the 8 MiB decompressed body limit is per request, and nothing in this diff rate-limits at the edge.
2. **A personal email address appears in mock data.** `s10/services/s10-console/e2e/mock/server.ts:785` has `caller: "<personal address>@live.com"` in an Activity Log fixture. Every other fixture uses `example.com`.
3. **Tenant and owner names are hard-coded.** `services/s10-sources/registry.yaml` (`tenant_id: rust-blog`, `owner: jdetle`) and test fixtures in `rbac.rs`, `bug_sms.rs`, `uptime.rs:164` (a test asserts the `jdetle-com` check exists). These are public anyway (jdetle.com). But the uptime test means stripping deployment details from `uptime.yaml` also breaks a test. Config and code are coupled.
4. **The console has no CI.** `s10-rust-ci.yml` watches `s10/services/s10/**` and `s10-sdk-ci.yml` watches `s10/packages/**`. Nothing watches `s10/services/s10-console/**`, which is 120+ files and the largest surface in the PR. Its 155 unit tests pass locally (`bun test lib app`) and its Playwright suite exists, but neither runs on a PR. A broken console would merge green.
5. **The OpenAPI spec was wrong.** `s10/services/s10/openapi.yaml` documented 7 query routes, but `s10-query/src/lib.rs:44-83` routes 30. The parameters it did document did not exist. `/v1/timeseries` was documented with `metric/from/to/bucket`, but the code reads `from_ms/to_ms/event/granularity` (`handlers.rs:49-60`). `/v1/funnel` was documented with `from/to/window`, but the code reads `from_ms/to_ms/window_hours`. The spec also described `/health` as "text/plain, does not touch WAL", but `s10-ingest/src/handlers.rs:17-27` pings both and returns JSON. It said "cross-tenant reads are not possible" while operator keys read every tenant by design. A client generated from it would fail on every call.
6. **The contract doc is stale.** `s10/docs/s10-query-contract.md` still lists funnel, retention and breakdown as `501`. They are live and tested (`e2e/walkthrough.spec.ts:68-120`).
7. **The import is missing an explanation.** The PR body is one sentence, and `s10/README.md` said only "a self-hosted telemetry platform". Someone browsing guardian, a resource monitor, finds 56k lines of telemetry platform with no account of what it does or why it lives here.
8. **Edge runtime warnings.** `next dev` logs "Node.js module loaded ('node:crypto')… not supported in the Edge Runtime" for `lib/ingest.ts` via `instrumentation.ts`. It is harmless in Node, but every e2e run surfaces it, and it would break if instrumentation ever runs on the edge.
9. **Small UX bug (seen in the recorded tour).** The sidebar shows both live **Funnel** and **Retention** entries and greyed "soon" duplicates of the same two items (`ConsoleShell.tsx` nav list).

## Defense

- **Secrets scan is clean.** No real keys, tokens, connection strings or subscription GUIDs. Every key-shaped string is a scrubber test vector (`scrub.rs:190-203`, `scrub-rules.yaml`) or an obvious placeholder (`sk-ant-test-xxxx…`, `playwright-e2e-session-secret-not-a-real-secret`). The UUIDs are the RFC 4122 examples.
- **The hostname is already discoverable.** It appears in TLS certificate transparency logs and DNS. Bearer auth gates every write, and the query service is internal-only (`http://ca-s10-query`). The added risk is small. It is a hygiene issue, not a breach.
- **CI is real.** The `rust` job (fmt, clippy `-D warnings`, check, test against a Postgres 16 service) and the SDK `test` job both passed on this PR. SDK tests pass locally too (84/84, matching the PR body).
- **The import is verbatim and self-contained.** Nothing outside `s10/` depends on it, so guardian's own build and hooks are unaffected (the `Hooks` and `Rust (macOS)` checks pass).
- **Licensing is handled.** The PR keeps the SDK license declarations, and the root repo is MIT.

## Fixes made during this review (local, not pushed)

- **OpenAPI.** Replaced `openapi.yaml` with `openapi.ingest.yaml` (11 operations) and `openapi.query.yaml` (30 operations), written from the handler code: real parameter names, the three auth schemes, role scoping, `X-S10-Act-As`, the shared `{shape, meta, data}` result envelope, and per-route errors. The release endpoints are marked as deprecated stubs. Both specs pass `redocly lint`, apart from style warnings on unauthenticated health and stub routes.
- **Drift guard.** Added `scripts/check-openapi-routes.py`, which diffs each router's `.route(...)` calls against its spec. It passes on the new specs and fails with 30+ mismatches against the old `openapi.yaml`.
- **Explainer.** Added a "What S10 can do" section to `s10/README.md`. It covers collection, safety (WAL, scrubbing, cardinality, RBAC), each query area, actions (sentinel, console Ask, MCP, flags, reverse ETL) and an honest "not there yet" list.
- **Video tour.** Added `services/s10-console/playwright.tour.config.ts` and `e2e/tour/tour.spec.ts`, which record one 1440×900 video per capability against the mock backend. All nine pass. Output goes to `tour-results/` (gitignored).
- Marked `docs/s10-query-contract.md` as superseded by the query spec.

## Synthesis

**Decision:** Proceed after offense items 1 and 2. They take minutes and cannot be undone once merged to `main` of a public repo. Since the branch is already public, a fixup commit plus squash-merge keeps them out of `main`, though the PR's own commit history will still show them.

**Unresolved risk:** the console ships without CI (item 4), so regressions in the largest part of the import will merge green.

**Follow-up:**
- [x] author — completed 2026-12-08: replaced production FQDNs with internal app names; ~~replace production FQDNs in `alerts/uptime.yaml` with placeholders or an env override (`S10_UPTIME_CHECKS_PATH` already exists), update `uptime.rs:164`, and swap the mock email for `example.com`.~~ (uptime test unaffected — `jdetle-com` check kept)
- [ ] author — add an `s10-console-ci.yml` (paths `s10/services/s10-console/**`) running `bun test lib app` + `npx playwright test`; wire `python3 scripts/check-openapi-routes.py` into `s10-rust-ci.yml`.
- [ ] author — remove the duplicate "soon" Funnel/Retention nav items; move `instrumentation.ts`'s ingest import behind a `NEXT_RUNTIME === 'nodejs'` guard.
