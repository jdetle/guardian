# s10 roadmap

s10 is the single queryable substrate for product, marketing, and ops data —
every signal lands as a `SignalEnvelope` and is WAL-first durable. This page is
the working roadmap. Edit `content/roadmap.md` to change it.

## Now

- **Console (this app).** Device-code login, a User view of recorded signals,
  and an Admin view of operational data (rejections, PII-scrub log, per-tenant
  counts, health).
- **Admin query API.** `/v1/admin/query`, `/v1/admin/aggregate`,
  `/v1/admin/tenants`, `/v1/admin/rejections`, `/v1/admin/scrub-events` —
  cross-tenant reads over Postgres `raw_envelopes`.

## Next

- **Query API depth.** `/v1/funnel`, `/v1/retention`, and `/v1/breakdown` are
  still `501` — stubbed, not blocked. At current scale they're implementable
  directly on Postgres `raw_envelopes`; ClickHouse primitives (`windowFunnel`,
  `uniqExact`, `JSONExtract`) are the efficiency path once volume grows, not a
  prerequisite for shipping them.
- **Releases + source maps.** `/v2/releases` and source-map upload are stubs;
  wiring them lets bug envelopes resolve to readable stack frames.
- **Source ingest dashboards.** Per-source `source.ingest_events_total`
  surfaced in the console so a silently broken transport is visible in minutes.

## Later

- **ClickHouse graduation (the scale seam).** Postgres `raw_envelopes` is the
  system of record and powers every shipped query path today. ClickHouse is the
  documented graduation seam — not deployed, and **not a blocker for any
  feature**. We are at low scale (thousands of rows); graduate only when
  sustained volume makes columnar aggregation, compression, and tiered
  hot/warm/archive retention worth a second stateful system. The migration path
  keeps the schema identical and adds a ClickHouse exporter — instrumentation is
  permanent, backends are swappable.
- **Reverse ETL.** Forward s10-resident signals back to vendors (Meta CAPI,
  Google Offline Conversions) — off by default, explicit opt-in per source.
- **MCP server.** Expose the admin query surface as an MCP server so an agent
  can answer questions over the substrate directly.

## Principles

- Instrumentation is permanent; backends are swappable.
- Always-on ingestion, scale-to-zero query.
- Retention is a dial (TTL), not a delete button.
- Every signal has an owner and an on-call path.
