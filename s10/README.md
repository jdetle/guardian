# S10

S10 is a self-hosted telemetry platform for product analytics, errors, logs, metrics, traces, and LLM usage. Ingest writes envelopes to a write-ahead log and to Postgres. The console and MCP server read data through the query service.

- [Rust services](services/s10/) include ingest, query, alert evaluation, source ingestion, and MCP.
- [Console](services/s10-console/) is the Next.js web UI.
- [SDK packages](packages/) cover browser and Node.js instrumentation, the signal schema, and OpenFeature.
- [Query API contract](docs/s10-query-contract.md) documents the HTTP interface.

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

The S10 SDKs retain the license declarations in their package manifests.
