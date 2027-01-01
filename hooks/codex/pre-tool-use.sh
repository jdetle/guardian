#!/bin/bash
# Claude Code / Codex PreToolUse — resource admission or legacy load advisory.
#
# NEVER emits permissionDecision "allow": that would skip the agent's own permission prompt.
# With no decision in the output, the normal permission flow is untouched.
# stdin: hook JSON (tool_name, tool_input, session_id, …)
set -euo pipefail
export GUARDIAN_HOOK_FORMAT="${GUARDIAN_HOOK_FORMAT:-codex}"

# Installed to <agent config>/hooks/guardian/codex/ — shared assets live in the parent directory.
SCRIPT_DIR="${BASH_SOURCE[0]%/*}"
[[ "$SCRIPT_DIR" != "${BASH_SOURCE[0]}" ]] || SCRIPT_DIR=.
SCRIPT_DIR="$SCRIPT_DIR/.."
# Skip loading the legacy jq helpers on the hot path.
input=""
IFS= read -r -d '' input || true
cli="$HOME/.guardian/guardian"
# A command that can raise the cloud bill is priced first. Only these words start python.
cloud_answer=""
case "$input" in
    *"az "*|*azd*|*terraform*|*tofu*|*pulumi*|*"gh pr create"*)
        if [ -x "$HOME/.guardian/guardian-cloud" ]; then
            cloud_answer=$("$HOME/.guardian/guardian-cloud" gate "$GUARDIAN_HOOK_FORMAT" 2>/dev/null <<<"$input" || true)
        fi
        ;;
esac
# A question or a refusal ends here. A note does not: the machine's own gate still has to look.
case "$cloud_answer" in
    *'"permissionDecision"'*)
        printf '%s\n' "$cloud_answer"
        exit 0
        ;;
esac
if [ -x "$cli" ] && local_answer=$("$cli" hook-eval "${GUARDIAN_HOOK_FORMAT:-cursor}" pre 2>/dev/null <<<"$input"); then
    case "$cloud_answer:$local_answer" in
        :*) [ -z "$local_answer" ] || printf '%s\n' "$local_answer" ;;
        *:) printf '%s\n' "$cloud_answer" ;;
        *) jq -cn --argjson a "$local_answer" --argjson b "$cloud_answer" \
            '$a | .hookSpecificOutput.additionalContext = ([$a.hookSpecificOutput.additionalContext, $b.hookSpecificOutput.additionalContext] | map(select(.)) | join(" "))' \
            2>/dev/null || printf '%s\n' "$local_answer" ;;
    esac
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
        json_output "$(jq -n --arg r "$TG_MESSAGE" \
            '{
                hookSpecificOutput: {
                    hookEventName: "PreToolUse",
                    permissionDecision: "deny",
                    permissionDecisionReason: $r
                }
            }')"
        ;;
    advise)
        session_id=$(printf '%s' "$input" | jq -r 'try (.session_id // "" | tostring) catch ""' 2>/dev/null || echo "")
        if guardian_advise_due "$session_id" "$TG_PRESSURE"; then
            json_output "$(jq -n --arg ctx "$TG_MESSAGE" \
                '{
                    systemMessage: $ctx,
                    hookSpecificOutput: {
                        hookEventName: "PreToolUse",
                        additionalContext: $ctx
                    }
                }')"
        fi
        ;;
esac

# Clear pressure (or a rate-limited advisory): no output, no decision.
exit 0
