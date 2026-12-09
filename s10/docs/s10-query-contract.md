# s10-query HTTP contract (current shapes — Postgres-backed; analytics logic gated)

> All shipped query paths run against Postgres `raw_envelopes`. ClickHouse has been
> retired; the scale-out path is a Postgres scale-out (see `services/s10/GROWTH.md`).

> **Superseded:** the full, current contract is [`services/s10/openapi.query.yaml`](../services/s10/openapi.query.yaml). The table below is historical — funnel, retention and breakdown are live.

Source of truth for routes and handlers until OpenAPI is generated:

```46:57:services/s10/s10-query/src/main.rs
    let app = Router::new()
        .route("/health", get(handlers::health))
        .route("/v1/timeseries", get(handlers::timeseries))
        .route("/v1/funnel", get(handlers::funnel))
        .route("/v1/retention", get(handlers::retention))
        .route("/v1/breakdown", get(handlers::breakdown))
        .route("/v1/bugs", get(handlers::bugs))
        .route("/v2/releases", post(handlers::create_release))
        .route("/v2/releases/:release_id/files", post(handlers::upload_release_file))
```

All `/v1/*` handlers except `/health` require `Authorization: Bearer <tenant query key>` (resolved tenant injected server-side).

## Implemented vs stubbed

| Method | Path | Status |
|--------|------|--------|
| GET | `/health` | JSON `{ status, db }` |
| GET | `/v1/timeseries` | **Live** — `from_ms`, `to_ms`, optional `event` query params |
| GET | `/v1/bugs` | **Live** — last 50 `kind = bug` envelopes |
| GET | `/v1/funnel` | **501** — `{ error: "not implemented", plan: ... }` |
| GET | `/v1/retention` | **501** |
| GET | `/v1/breakdown` | **501** |
| POST | `/v2/releases` | **Stub** — always returns `201 Created` (no side effects yet) |
| POST | `/v2/releases/:release_id/files` | **Stub** — always returns `201 Created` |

## Timeseries (implemented)

- **Params**: `from_ms` (optional epoch ms, default 24h ago), `to_ms` (optional, default now), `event` (optional JSON envelope field filter).
- **Response**: `{ interval: "hour", from_ms, to_ms, points: [{ t, count }] }` where `t` is hourly bucket start in epoch ms.

## Bugs (implemented)

- **Response**: `{ bugs: [{ signal_id, ingested_at_ms, envelope }] }` with parsed envelope JSON when serde succeeds.

## Funnel / retention / breakdown (contract placeholder — not yet implemented)

These endpoints **must** keep stable paths and auth semantics when implemented:

1. **Funnel** — multi-step conversion counts over a window; params will include step definitions + `from_ms` / `to_ms` (exact encoding TBD; prefer JSON POST body if steps exceed comfortable query-string limits).
2. **Retention** — cohort retention grid; params likely include cohort anchor event + return intervals + window.
3. **Breakdown** — cardinality-safe dimensional splits against envelope attributes / normalized dimensions — constrained by platform cardinality policy (`plans/s10-dd-dag.md`).

Implementation wires Postgres queries against `raw_envelopes` (the same store that backs every live endpoint). **This doc describes routing only** until that milestone merges.

## Release stubs

Reserved for Sentry-compatible release + artifact flows (`handlers::create_release`, `handlers::upload_release_file`). Current handlers do not persist artifacts — callers must treat `201` as non-functional placeholder.

## AI operation traces

Send `kind: "span"` and use the same opaque `attributes["ai.operation_id"]`
on each span belonging to a logical operation. Keep the existing
`trace_context.trace_id`, `span_id`, and `parent_span_id` relationships. Use
`ai.generation` for provider attempts, `ai.queue` for a recorded queue span,
and `ai.tool` for a recorded tool execution. When a tool belongs to an
attempt, use that generation's span ID as the tool's parent.

On a generation, record `ai.attempt` starting at 1,
`ai.provider_request_id` when supplied by the provider, and `ai.outcome`
as `retry`, `success`, or `failure`. Use the failure contract's
`ai.failure.reason` and `ai.failure.http_status` when available. Use
numeric `queue_wait_ms`, `provider_latency_ms`, `first_output_ms`, and
`tool_ms` measurements only when observed. Measure first output relative
to the start of the provider request. Queue and tool spans can carry
`span.start_time` and `span.end_time` in epoch milliseconds. A root
`ai.operation` span can report the final `ai.outcome` explicitly. Otherwise
the read uses the last recorded generation's terminal outcome when present.

Generation detail includes the metadata-only timeline. Call
`GET /v1/llm/operations?operation_id=...` for an exact operation lookup or
`GET /v1/llm/operations?provider_request_id=...` to also get the matching
generation's signal ID. Operators include `tenant`; scoped keys use their
own tenant. These identifiers are lookup keys for spans and should stay out
of metric dimensions.
