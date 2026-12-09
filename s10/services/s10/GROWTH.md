# s10 Growth Guide: 1→100× Migration Paths

This document describes the **four approved paths** for scaling s10 when traffic exceeds single-node capacity. Any change outside these four paths requires a new design note in `plans/`.

## Path 1: Postgres single node → scale-out (replica → partition → shard)

s10 runs entirely on PostgreSQL; ClickHouse was never wired to ingest/query and has been retired. The graduation path is a Postgres scale-out, in increasing order of effort.

**Trigger:** > 10k events/s sustained, single-node disk/CPU > 80% for 1 week, or query p95 breaches SLO.

**Steps:**
1. **Read replica** — add an Azure Database for PostgreSQL Flexible Server read replica and route s10-query reads to it; ingest writes stay on the primary.
2. **Time partitioning** — partition `raw_envelopes` by month on `ingested_at_ms` (RANGE) so cold partitions detach/drop cheaply and per-partition indexes stay small.
3. **Shard with Citus** — when a single primary can't absorb writes, `create_distributed_table('raw_envelopes', 'tenant_id')`; `tenant_id` is the natural distribution key.
4. WAL replay through `/v2/envelopes` backfills any rebuilt node.

**Schema changes:** Partitioning is transparent to queries; Citus distribution requires `tenant_id` in every unique/primary-key constraint — verify the constraints in `migrations/postgres/`.

## Path 2: Add a durable buffer (Kafka / Event Hubs **or NATS JetStream**)

**Trigger:** Collector → s10-ingest write path is the bottleneck (CPU or latency), or you need replay/fan-out, **or** you want low-latency streaming pub/sub (live subscribers, token-by-token LLM telemetry, multi-consumer fan-out) ahead of the durable Postgres write path.

Pick **one** buffer technology per environment; the contract is always “telemetry → buffer → same WAL + `/v2/envelopes` write path”.

### Option A — Kafka / Azure Event Hubs (vendor-managed Kafka protocol)

**Steps:**
1. Create an Azure Event Hubs namespace, one hub per tenant (or one shared hub with `tenant_id` partition key).
2. In `otel-collector-config.yaml`: change `exporters.otlphttp/s10` to `exporters.kafka` pointing at Event Hubs Kafka endpoint.
3. Add a new `s10-ingest-consumer` Container App Job that reads from Event Hubs and calls the existing WAL write path.
4. The `/v2/envelopes` HTTP path remains for SDK direct-post (non-OTEL).

### Option B — NATS + JetStream (lightweight streaming, self-hosted on ACA)

**Why NATS here:** Core NATS gives fire-and-forget fan-out; **JetStream** adds persistence, replay, consumer lag metrics, and horizontal pull consumers — closer to “streaming” ergonomics than HTTP POST alone, with a smaller footprint than a managed Kafka tier at low traffic.

**OTLP wiring:** A first-class NATS exporter in `opentelemetry-collector-contrib` is still maturing; until it ships for your collector build, use one of:
- **Bridge:** keep `exporters.otlphttp` aimed at a tiny **`otel-nats-bridge`** sidecar (ACA sidecar or separate revision) that publishes OTLP payloads onto JetStream subjects, or
- **SDK → NATS:** services publish **NDJSON `SignalEnvelope` lines** (same schema as `/v2/envelopes`) to JetStream from Rust/TS via `async-nats`, and skip OTEL for those paths.

**Steps:**
1. Run **NATS Server with JetStream** on Azure (e.g. single **Container Apps** replica with a mounted volume for JetStream file store, or a small dedicated VM if you need predictable disk IO). Enable TLS + auth (NKey/JWT or user/pass via secrets).
2. Define streams (example subjects — tune per tenant cardinality policy):
   - `otel.spans.>` / `otel.metrics.>` / `otel.logs.>` — OTLP protobuf or JSON payloads from the bridge.
   - `s10.envelope.v2.>` — optional first-party NDJSON envelope mirror of `/v2/envelopes`.
3. Deploy **`s10-jetstream-consumer`** (Container App, scale 1–N): JetStream **pull** subscribers per stream → deserialize → call the **existing** s10-ingest WAL path (HTTP internal or shared library — same as Path 2 consumer).
4. Set retention (`max_age`, `max_msgs_per_subject`) and **max_ack_pending** per consumer so a slow Postgres write window cannot grow an unbounded backlog without alerting.
5. Leave **`/v2/envelopes`** and WAL semantics unchanged for clients that do not speak NATS.

**Streaming-heavy workloads:** Use **regular NATS** (no JetStream) for ephemeral fan-out (live debug taps, feature-flag push); use **JetStream** only where you need at-least-once and replay.

**Schema changes:** None. Application code unchanged if traffic stays on OTEL → bridge → NATS → consumer; optional native NATS publishers are additive.

**Cost note:** You trade managed Kafka billing for **operating** NATS (CPU, disk, upgrades). Cross-check Azure pricing vs Event Hubs at your expected MB/day before committing.

## Path 3: flagd → Unleash or GrowthBook

**Trigger:** > 30 flags, non-engineers need UI toggles, A/B experiments needed.

**Steps:**
1. Stand up Unleash (Node + Postgres) or GrowthBook (Docker + Mongo) in a new RG.
2. Import `services/s10-flags/flags/production.flags.json` as initial state.
3. In `packages/s10-openfeature/src/index.ts`: swap `FlagdHttpClient` for the Unleash or GrowthBook provider while keeping the `FlagClient` interface.
4. Application code is **untouched** — only the `getClient()` factory changes.
5. Run parity test: old flagd vs new provider returns same variants for 100 calls on test flags.

**Application code changes:** Zero. Provider swap is one import in `@s10/openfeature`.

## Path 4: GlitchTip → full self-hosted Sentry

**Trigger:** session replay needed, full distributed tracing at Sentry fidelity, Symbolicator for native crash dumps.

**Steps:**
1. Stand up Sentry self-hosted in a dedicated subscription (16 GB RAM min — do NOT upgrade GlitchTip in place).
2. DSNs are unchanged — `@sentry/browser` already points at `ca-s10-ingest/api/{project_id}/envelope/` which speaks the Sentry wire protocol.
3. Cut projects one at a time; verify error counts match for 24h before retiring GlitchTip for that project.
4. Retire GlitchTip Postgres only after 90 days parallel running.

**Application code changes:** Zero. DSN format is identical.

---

Any scale event outside these four paths (e.g. multi-region, ML-based identity stitching, real-time streaming to external BI) requires a new `plans/s10-scale-N.md` design note reviewed before implementation.
