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
