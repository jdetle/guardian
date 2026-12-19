# @jdetle/s10-node

Server-side client for **S10 v2** ingest (`POST /v2/envelopes`). Mirrors the batching and NDJSON wire shape of `@jdetle/s10-web` without browser APIs (`localStorage`, `CompressionStream`, navigation observers).

## Install

Same GitHub Packages pattern as `@jdetle/s10-web` — see [`packages/s10-web/README.md`](../s10-web/README.md) for `.npmrc` and PAT setup.

Use an alias if you want imports under `@s10/node`:

```json
{
  "dependencies": {
    "@s10/node": "npm:@jdetle/s10-node@2.0.0-alpha.4"
  }
}
```

## Usage

```typescript
import { createS10Node } from "@s10/node";

const s10 = createS10Node({
  ingestUrl: process.env.SINGULARITY_INGEST_URL!,
  key: process.env.SINGULARITY_INGEST_KEY!,
});

s10.event("checkout_completed", { plan: "pro" });
await s10.flush();
s10.destroy();
```

## Publish

Bump version if needed, then tag (see `.github/workflows/publish-s10-web.yml` pattern — add sibling workflow when publishing node regularly).

### AI generation attempts

Call `generation()` once per provider attempt. Supply application-defined labels,
an opaque operation ID shared across retries, and the attempt's start/end epoch
milliseconds. A retryable failed attempt uses `outcome: "retry"`; use `"failure"`
for terminal failures and `"success"` for a completed operation. Set
`resource.service_version` on the client to identify the deployed release.
The helper inspects the error locally and only emits bounded diagnostic fields.
Do not put prompts, user identifiers, or tool arguments in labels.

Direct producers can send the equivalent envelope to `POST /v2/envelopes` as NDJSON:

```json
{"schema_version":"s10/2","signal_id":"01J3AB00000000000000000001","occurred_at":"2026-12-07T00:00:00.000Z","kind":"span","name":"ai.generation","resource":{"service_name":"planner","service_version":"r42"},"trace_context":{"trace_id":"00000000000000000000000000000001","span_id":"0000000000000001"},"span":{"kind":"client","status":"error","start_time":1796601599900,"end_time":1796601600000},"attributes":{"ai.provider":"example","ai.model":"example-model","ai.operation":"planner","ai.operation_id":"op-7","ai.provider_request_id":"req-123","ai.attempt":1,"ai.outcome":"failure","ai.failure.reason":"invalid_tool_schema","ai.failure.stage":"request","ai.failure.http_status":400,"ai.failure.provider_type":"invalid_request_error","ai.failure.disposition":"fail"}}
```

Omit unobserved measurements. Optional measurements include `queue_wait_ms`,
`first_output_ms` (elapsed from provider request start), `provider_latency_ms`, `tool_ms`, `input_tokens`,
`output_tokens` and `cost_usd`. Unknown rejection causes are reported as
`unknown`. The generation list and detail API expose these failure diagnostics
under `failure` when present. Existing generation envelopes remain valid.

## Growth tracking

A server handles many people at once, so say who each event is about. `identify()` sets one identity for the whole client and is only right for single-user processes.

```ts
// Payment webhook: money is recorded here, not in the browser.
s10.vital(
  "payment.succeeded",
  { value: 19, currency: "USD", mrr: 19, plan: "pro" },
  { distinctId: user.id, attribution: user.signupAttribution, experiments: user.experiments },
);

// Server-side experiment: same variant as the browser SDK for the same id.
const variant = s10.experiment("hero_copy", ["control", "benefit"], anonymousIdFromCookie);

// Daily ad spend, keyed like your utm_* links, for cost per lead and CAC.
s10.adSpend({ source: "facebook", campaign: "launch", content: "reel_a", day: "2026-12-14", amount: 42.5, currency: "USD", clicks: 310 });
```

`attribution` is what `s10.attribution()` returned in the browser at signup. Vitals, their fixed attribute set and the experiment rules are described in the `@jdetle/s10-web` README. Report a day of ad spend once, after the platform has finished restating it: ingest keeps the first report for a (source, campaign, content, day) row.

Each client sends one batch at a time. Before a short-lived script exits, call
`await s10.flush()` to wait for an active request and send the queued events,
including a final partial batch. Concurrent flush calls share the same work.

A network error, 408, 429 or 5xx stops the flush. Failed events can be retried
up to `maxRetries` times (default 3). Automatic sends back off for up to 30 seconds.
An explicit flush bypasses that delay. If you disable the timer, call flush again
after recovery. The in-memory queue holds 5,000 events or one configured batch,
whichever is larger. Prolonged outages or sustained bursts can drop events.
