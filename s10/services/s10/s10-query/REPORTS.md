# Reports and automatic events

`POST /v1/admin/query` and `POST /v1/admin/aggregate` accept `report_only: true`.
The filter applies before sorting and limiting. It removes only signals of kind
`event` whose name matches an entry in `AUTOMATIC_EVENTS` (case insensitive).
See `s10-core/src/store.rs` for the list. The default, `report_only: false`,
returns the original stream.

Three product queries always leave automatic events out, with no flag:

- `/v1/breakdown` for `kind=event`, except `dim=kind`, which counts every event
  because signal coverage measures delivery with it.
- `/v1/retention` when no `return_event` is given.
- `/v1/stickiness` when no `event` is given.

Ingestion, trace correlation, uptime and Web Vitals keep automatic events. A
tenant selection always scopes the query.

In this repository the console sends `report_only` only on the retention
page's event suggestions. Its overview and Signals page show the raw stream.

To reconcile charts, hold the same start, exclusive end, tenant and exclusions
fixed. Compare the sum of the groups for kind, category, tenant and hour with
a limit large enough to cover all buckets. Compare raw and filtered event
names separately. Filtered event counts are neither page views nor people.

Funnels, retention and unique visitor counts use a distinct ID when available
and an anonymous ID otherwise. The two ID spaces are separate. A visitor who
signs in may therefore appear under two identities. Retention period zero
counts the entire starting cohort.

## Provisioning report indexes

Run `s10-query --index-reports` once using the service's database configuration
after the ordinary migrations. The process builds the indexes in
`src/report_indexes.sql` one at a time outside migration transactions. Leave
the process running through completion. Allow for temporary disk usage and
extra read traffic. Avoid broad scans during the build.

Check progress with `pg_stat_progress_create_index`. Verify that both rows
below are present, ready and valid before running the full walkthrough.

```sql
SELECT indexrelid::regclass, indisready, indisvalid
FROM pg_index
WHERE indrelid = 'raw_envelopes'::regclass
  AND indexrelid IN (to_regclass('idx_re_recent'), to_regclass('idx_re_tenant_recent'));
```

The same command then fills `event_identities`, a narrow copy of each event's
name, time and identity, from the last 91 days of events. A trigger on
`raw_envelopes` records new events in it. `/v1/retention` reads this table once
the copy is complete, and the full envelopes before that, which can time out
for a busy tenant. The copy is complete when this returns a name:

```sql
SELECT to_regclass('idx_event_identities_tenant_ingested');
```

If the command is interrupted, run it again. To undo it, drop the trigger
`raw_envelopes_event_identity` and then the table.

An interrupted concurrent build can leave an invalid index. Have the database
operator check it before retrying. `IF NOT EXISTS` alone skips invalid indexes.
