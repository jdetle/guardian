#!/usr/bin/env bash
# wal-replay.sh — re-POST every envelope in the WAL share through s10-ingest.
#
# Designed to run inside `caj-s10-wal-replay` (Azure Container Apps Job) with the
# `s10-wal` Azure Files share mounted read-only at WAL_PATH. Each NDJSON line in
# the share gets re-posted to s10-ingest's /v2/envelopes. Idempotent: the
# database deduplicates on (tenant_id, signal_id) so re-posting an envelope
# already in the DB is a no-op.
#
# Required env:
#   WAL_PATH         path where the WAL share is mounted (default /wal)
#   INGEST_URL       https URL of s10-ingest
#   INGEST_KEY       bearer key for s10-ingest
#
# Optional env (filter the replay window):
#   TENANTS          comma-sep list of tenant_ids (default: all on the share)
#   FROM_DATE        YYYY-MM-DD lower bound (default: oldest on the share)
#   TO_DATE          YYYY-MM-DD upper bound (default: today)
#   BATCH_LINES      lines per HTTP POST (default 500; keep <2 MiB total body)
#   DRY_RUN          if "1", count + print but do not post
#
# Local replay (laptop with the share mounted via SMB at $HOME/s10-wal):
#   WAL_PATH=$HOME/s10-wal INGEST_URL=https://... INGEST_KEY=... ./wal-replay.sh
#
# Exit codes:
#   0  success — printed totals line at the end
#   1  configuration error
#   2  s10-ingest unreachable
#   3  one or more POSTs rejected at HTTP level (printed per-batch)

set -euo pipefail

WAL_PATH="${WAL_PATH:-/wal}"
INGEST_URL="${INGEST_URL:?INGEST_URL is required}"
INGEST_KEY="${INGEST_KEY:?INGEST_KEY is required}"
BATCH_LINES="${BATCH_LINES:-500}"
DRY_RUN="${DRY_RUN:-0}"
FROM_DATE="${FROM_DATE:-0000-01-01}"
TO_DATE="${TO_DATE:-9999-12-31}"

if [[ ! -d "$WAL_PATH" ]]; then
  echo "✘ WAL_PATH=$WAL_PATH does not exist or is not a directory" >&2
  exit 1
fi

ROOT="$WAL_PATH/s10-wal"
if [[ ! -d "$ROOT" ]]; then
  echo "✘ expected $ROOT — is the share mounted correctly?" >&2
  exit 1
fi

echo "==> health check $INGEST_URL/health"
if ! curl -fsS --max-time 15 "$INGEST_URL/health" >/dev/null; then
  echo "✘ s10-ingest /health did not return 200" >&2
  exit 2
fi

# Filter tenants — empty TENANTS means all.
tenant_dirs=()
if [[ -n "${TENANTS:-}" ]]; then
  IFS=',' read -ra requested <<< "$TENANTS"
  for t in "${requested[@]}"; do
    if [[ -d "$ROOT/$t" ]]; then
      tenant_dirs+=("$ROOT/$t")
    else
      echo "  (skipping unknown tenant: $t)"
    fi
  done
else
  while IFS= read -r d; do tenant_dirs+=("$d"); done < <(find "$ROOT" -mindepth 1 -maxdepth 1 -type d | sort)
fi

if [[ ${#tenant_dirs[@]} -eq 0 ]]; then
  echo "(no tenants to replay)"
  exit 0
fi

total_lines=0
total_files=0
failed_batches=0

for tdir in "${tenant_dirs[@]}"; do
  tenant=$(basename "$tdir")
  echo "==> tenant: $tenant"

  # WAL paths are dt=YYYY-MM-DD/hr=HH/*.ndjson — date-filter at the dt= level.
  while IFS= read -r f; do
    rel="${f#$ROOT/}"
    # extract the date from dt=YYYY-MM-DD
    date=$(echo "$rel" | sed -nE 's|^[^/]+/dt=([0-9-]+)/.*|\1|p')
    if [[ -z "$date" ]]; then
      echo "  (skipping un-partitioned file: $rel)" >&2
      continue
    fi
    if [[ "$date" < "$FROM_DATE" || "$date" > "$TO_DATE" ]]; then
      continue
    fi

    lines=$(wc -l < "$f" | tr -d ' ')
    total_lines=$((total_lines + lines))
    total_files=$((total_files + 1))
    echo "  $rel  ($lines lines)"

    if [[ "$DRY_RUN" == "1" ]]; then
      continue
    fi

    # Re-post in batches. The DB dedups on (tenant_id, signal_id); already-seen
    # envelopes are no-ops, so re-running this is safe.
    split -l "$BATCH_LINES" "$f" /tmp/wal-batch-
    for batch in /tmp/wal-batch-*; do
      http=$(curl -s -o /tmp/wal-resp -w '%{http_code}' \
        -X POST \
        -H "Authorization: Bearer $INGEST_KEY" \
        -H "Content-Type: application/x-ndjson" \
        --max-time 60 \
        --data-binary "@$batch" \
        "$INGEST_URL/v2/envelopes" || true)
      if [[ "$http" != "202" && "$http" != "200" ]]; then
        echo "  ✘ batch $batch HTTP $http: $(head -c 200 /tmp/wal-resp)" >&2
        failed_batches=$((failed_batches + 1))
      fi
    done
    rm -f /tmp/wal-batch-*
  done < <(find "$tdir" -type f -name "*.ndjson" | sort)
done

echo ""
echo "==> done: $total_lines lines across $total_files files"
if [[ "$failed_batches" -gt 0 ]]; then
  echo "✘ $failed_batches batch(es) rejected at HTTP level — see stderr above" >&2
  exit 3
fi
echo "✔ all batches accepted"
