# s10 OpenAPI

Two hand-written OpenAPI 3.1 specs, one per service. They are separate because
the services share paths that mean different things (`/health`, `/v1/logs`,
`/v1/bugs`).

| File | Service | Operations |
|---|---|---|
| [`openapi.ingest.yaml`](openapi.ingest.yaml) | s10-ingest (write path) | 11: envelopes, legacy v1, Sentry DSN, OTLP, webhooks |
| [`openapi.query.yaml`](openapi.query.yaml) | s10-query (read path) | 30: product analytics, errors, telemetry, LLM, ops, explore |

## Check them

From `s10/`:

```sh
# Every routed operation is documented, and nothing else is.
python3 scripts/check-openapi-routes.py

# Schema lint. The Sentry DSN path needs its trailing slash.
npx --yes @redocly/cli@latest lint services/s10/openapi.*.yaml \
  --skip-rule no-path-trailing-slash --skip-rule no-server-example.com

# Browse the query API
npx --yes @redocly/cli@latest preview-docs services/s10/openapi.query.yaml
```

## Keep them in sync

When you add or change a route in `s10-ingest/src/server.rs` or
`s10-query/src/lib.rs`, update the matching spec in the same PR and run the
route check. Response shapes come from the handler's `json!` bodies in
`handlers.rs`. Bump `info.version` on a breaking change.

The `SignalEnvelope` schema in `openapi.ingest.yaml` must match
`s10-schema/src/envelope.rs`.
