## Available capabilities

- Query product funnels, retention, stickiness and breakdowns in Postgres.
- Inspect trace trees, correlated logs, grouped issues and release impact.
- Compare model costs, retries, operation latency and evaluation counts.
- Query S10 through the optional MCP service.

## Integration limits

- Release file uploads and source map resolution are unavailable. Retain build artifacts separately.
- OTLP metrics, logs and whole trace exports are stored in encoded form. Browser replay has no built-in player.
- Signal coverage checks ingestion time. A quiet day alone cannot establish an outage.
