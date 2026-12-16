#!/bin/bash
# Guardian preToolUse hook (Cursor).
# Allows by default and provides system load context so agents can be aware.
# Resource decisions require an active profile and blocking opt-in.
set -euo pipefail

SCRIPT_DIR="${BASH_SOURCE[0]%/*}"
[[ "$SCRIPT_DIR" != "${BASH_SOURCE[0]}" ]] || SCRIPT_DIR=.
# Skip loading the legacy jq helpers on the hot path.
input=""
IFS= read -r -d '' input || true
cli="$HOME/.guardian/guardian"
if [ -x "$cli" ] && "$cli" hook-eval "${GUARDIAN_HOOK_FORMAT:-cursor}" pre 2>/dev/null <<<"$input"; then
    exit 0
fi
source "$SCRIPT_DIR/lib.sh"
source "$SCRIPT_DIR/tool-gate-common.sh"
if ! printf '%s' "$input" | jq empty 2>/dev/null; then
    input="{}"
fi

guardian_tool_gate_eval "$input"

case "$TG_OUTCOME" in
    deny)
        json_output "$(jq -n --arg msg "$TG_MESSAGE" \
            '{permission: "deny", user_message: $msg, agent_message: $msg}')"
        ;;
    advise)
        json_output "$(jq -n --arg msg "$TG_MESSAGE" \
            '{permission: "allow", agent_message: $msg}')"
        ;;
    *)
        json_output "$(jq -n '{permission: "allow"}')"
        ;;
esac
