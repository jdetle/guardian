#!/bin/bash
# Codex / Claude Code UserPromptSubmit — same policy as Cursor beforeSubmitPrompt; emits the
# shared Codex / Claude Code hook JSON. (hooks/claude/user-prompt-submit.sh reuses this.)
# stdin: hook JSON (prompt, session_id, cwd, …)
set -euo pipefail
export GUARDIAN_HOOK_FORMAT="${GUARDIAN_HOOK_FORMAT:-codex}"

# Installed to ~/.codex/hooks/guardian/codex/ — shared assets live in parent directory.
SCRIPT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
source "$SCRIPT_DIR/lib.sh"
source "$SCRIPT_DIR/prompt-gate-common.sh"

input=$(read_hook_input)
if ! printf '%s' "$input" | jq empty 2>/dev/null; then
    input="{}"
fi

guardian_prompt_gate_eval "$input"

codex_emit_allow() {
    jq -n '{continue: true}'
}

codex_emit_allow_advisory() {
    local text="$1" visible="" sid
    # Keep guidance available to the agent, but limit repeat UI warnings.
    if [ -n "$PG_WARNING_LEVEL" ]; then
        source "$SCRIPT_DIR/tool-gate-common.sh"
        sid=$(printf '%s' "$input" | jq -r '.session_id // ""' 2>/dev/null || true)
        if guardian_advise_due "prompt-${GUARDIAN_HOOK_FORMAT}-$sid" "$PG_WARNING_LEVEL"; then
            visible="$text"
        fi
    fi
    jq -n \
        --arg ctx "$text" --arg visible "$visible" \
        '{
            continue: true,
            hookSpecificOutput: {
                hookEventName: "UserPromptSubmit",
                additionalContext: $ctx
            }
        } + (if $visible == "" then {} else {systemMessage: $visible} end)'
}

codex_emit_block() {
    local reason="$1"
    jq -n --arg r "$reason" '{decision: "block", reason: $r}'
}

case "$PG_OUTCOME" in
    block)
        json_output "$(codex_emit_block "$PG_MESSAGE")"
        ;;
esac

# The prompt is going to the agent: its session is working until Stop says the turn is over.
guardian_record_prompt "$input"
guardian_budget_prompt "$input"

case "$PG_OUTCOME" in
    pass_msg)
        json_output "$(codex_emit_allow_advisory "$PG_MESSAGE")"
        ;;
    pass)
        json_output "$(codex_emit_allow)"
        ;;
    *)
        json_output "$(codex_emit_allow)"
        ;;
esac
