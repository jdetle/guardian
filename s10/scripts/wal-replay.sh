#!/bin/bash
# Run against a read-only snapshot. See s10/README.md for required credentials.
set -euo pipefail
: "${TENANT:?set one TENANT}" "${WAL_PATH:?set WAL_PATH}"
[[ "$TENANT" =~ ^[a-zA-Z0-9_.-]+$ && "$TENANT" != . && "$TENANT" != .. ]] || exit 2
[[ -z "${TENANTS:-}" ]] || { echo "TENANTS retired. Select a single TENANT." >&2; exit 2; }
[[ "${DRY_RUN:-0}" == 0 || "${DRY_RUN:-0}" == 1 ]] || exit 2
[[ ! -L "$WAL_PATH" && ! -L "$WAL_PATH/s10-wal" ]] || exit 2
root="$WAL_PATH/s10-wal/$TENANT"
[[ -d "$root" && ! -L "$root" ]] || { echo "Missing tenant directory" >&2; exit 2; }
shopt -s nullglob
files=0
failed=0
for file in "$root"/dt=????-??-??/hr=??/*.ndjson; do
    hour=${file%/*}
    day=${hour%/*}
    date=${day##*/dt=}
    [[ "$date" < "${FROM_DATE:-0000-01-01}" || "$date" > "${TO_DATE:-9999-12-31}" ]] && continue
    [[ -f "$file" && ! -L "$file" && ! -L "$day" && ! -L "$hour" ]] || exit 2
    files=$((files + 1))
    echo "${file#"$root"/}"
    if [[ "${DRY_RUN:-0}" != 1 ]]; then
        "${S10_REPLAY_BIN:-s10-replay}" < "$file" || failed=$((failed + 1))
    fi
done
[[ "$files" -gt 0 ]] || { echo "No matching native segments" >&2; exit 2; }
[[ "$failed" -eq 0 ]] || { echo "$failed segments require review" >&2; exit 3; }
