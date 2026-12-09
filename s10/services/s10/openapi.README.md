# s10 OpenAPI

`openapi.yaml` is the hand-curated OpenAPI 3.1 spec for the s10 ingest +
query surfaces. It is the source of truth that downstream tooling
generates from — never hand-edit a generated client; edit the YAML.

## What's covered

| Service | Routes |
|---|---|
| s10-ingest | `/health`, `/ready`, `/v2/envelopes`, `/v1/track`, `/v1/identify`, `/v1/bugs`, `/api/{project_id}/envelope/`, `/v1/traces`, `/v1/metrics`, `/v1/logs`, `/v2/sources/{source}/webhook` |
| s10-query  | `/v1/timeseries`, `/v1/funnel`, `/v1/retention`, `/v1/breakdown`, `/v1/bugs`, `/v2/releases`, `/v2/releases/{release_id}/files` |

## Validate locally

```bash
# Quick syntax check (the trailing-slash rule is disabled because the
# Sentry SDK DSN endpoint REQUIRES /api/{project_id}/envelope/ ).
npx --yes @redocly/cli@latest lint services/s10/openapi.yaml \
  --skip-rule no-path-trailing-slash

# Render an HTML preview
npx --yes @redocly/cli@latest preview-docs services/s10/openapi.yaml
```

## Keep it in sync

When you add or change a route in `services/s10/s10-ingest/src/server.rs`
or `services/s10/s10-query/src/main.rs`:

1. Update `services/s10/openapi.yaml`
2. Regenerate any clients that consume it (none yet; future `@s10/client`
   package will be generated)
3. Bump `info.version` if the change is breaking

## Contract

- The path set MUST match the `Router::new().route(...)` calls in the two
  services. CI gate to enforce this is a future task.
- Bearer `securitySchemes` is global except for `/health` and `/ready`.
- `SignalEnvelope` schema is the canonical write shape — keep it in sync
  with `services/s10/s10-schema/src/envelope.rs`.
