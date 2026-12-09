# s10 dashboards (as code)

Every dashboard JSON file in this directory **MUST** carry, at the top
level:

| Field | Why |
|---|---|
| `title` | Display name |
| `version` | Bump when the panel set changes; aids review |
| `owner` | Team or alias paged when this dashboard is broken |
| `description` | One sentence on when to open this |
| `panels` | Array of `{ id, title, type, query }` |

Per-panel:

| Field | Required | Notes |
|---|---|---|
| `id` | yes | Stable, kebab-case; do not rename without a deprecation step |
| `title` | yes | Human label |
| `type` | yes | `timeseries`, `pie`, `stat`, `table` |
| `query` | yes | ClickHouse SQL — no semicolons, no DDL, no DELETE/UPDATE |
| `thresholds` | no | `{ warn_*, crit_* }` for `stat` panels |
| `y_axis` | no | Display hint for `timeseries` |

Reviewers check the JSON diff in the PR — never edit dashboards via a
UI. A UI-only dashboard is a draft.

## Files
- `service-overview.json` — first-look on page; open when paged
- `source-coverage.json` — third-party adapter health (PostHog, GA4, Meta, Stripe, …)

## Renderer
The dashboards are rendered by `services/s10-web/src/dashboards/` (lazy
client) against the `s10-query` API. Grafana/JSON parity is intentional
so a future migration to Grafana is a one-time port, not a rewrite.
