#!/bin/bash
# The gates record what they decided in ~/.guardian/gate_events.jsonl, one JSON line per
# decision, so `guardian-report` can show what Guardian did. This checks that a hold, a
# refusal and both kinds of warning are each recorded once, with the agent and the pressure,
# that nothing about the prompt or the tool call is kept, and that a log that cannot be
# written never changes what a hook answers.
#
# Safe to run anywhere: it makes a scratch HOME of its own.
#
#   bash tests/stress/gate-events-test.sh
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
if [ -z "${HOOKS_DIR:-}" ] || [ ! -f "${HOOKS_DIR:-}/prompt-gate-common.sh" ]; then
    HOOKS_DIR="$(cd "$HERE/../../hooks" 2>/dev/null && pwd)"
fi
if [ ! -f "$HOOKS_DIR/prompt-gate-common.sh" ] || ! command -v jq >/dev/null 2>&1; then
    echo "gate-events-test: hooks or jq not found (HOOKS_DIR=$HOOKS_DIR)" >&2
    exit 2
fi

SCRATCH="$(mktemp -d)"
if [ -z "$SCRATCH" ] || [ ! -d "$SCRATCH" ]; then
    echo "could not make a scratch directory" >&2
    exit 2
fi
trap 'rm -rf "$SCRATCH"' EXIT
export HOME="$SCRATCH"
unset GUARDIAN_HOOK_FORMAT CLAUDE_CONFIG_DIR CODEX_HOME GUARDIAN_ADVISE_INTERVAL_SECS
G="$HOME/.guardian"
LOG="$G/gate_events.jsonl"

PASSED=0
FAILED=0
pass() { PASSED=$((PASSED + 1)); echo "  PASS: $1"; }
fail() { FAILED=$((FAILED + 1)); echo "  FAIL: $1"; }
check() {
    if [ "$2" = "$3" ]; then pass "$1"; else fail "$1 (expected [$2], got [$3])"; fi
}

STRICT='.prompt_gate.mode = "strict" | .prompt_gate.block_on = "strained" | .tool_gate.deny_subagents_on = "strained"'
SECRET='run the full test suite for zebra-quartz-91'
setup() {
    rm -rf "$G"
    mkdir -p "$G"
    jq "$STRICT" "$HOOKS_DIR/hook_policy.default.json" > "$G/hook_policy.json"
    local stamp
    stamp=$(date -u +%Y-%m-%dT%H:%M:%S)
    printf '{"pressure":"critical","pressure_reasons":["test"],"memory_pressure_level":"critical","thermal_state":"nominal","cpu_percent":97,"memory_available_gb":0.3,"swap_used_percent":90,"cursor":{"resident_memory_megabytes":9000},"sampled_at":"%s.000000+00:00"}\n' \
        "$stamp" > "$G/state.json"
}
hook() { printf '%s' "$2" | bash "$HOOKS_DIR/$1" 2>/dev/null; }
count() {
    if [ -f "$LOG" ]; then
        grep -c "\"client\":\"$2\",\"kind\":\"$1\"" "$LOG" 2>/dev/null || true
    else
        echo 0
    fi
}

echo "=== Blocking off: warnings are recorded ==="
setup
hook claude/user-prompt-submit.sh "{\"session_id\":\"a\",\"prompt\":\"$SECRET\"}" >/dev/null
hook claude/pre-tool-use.sh '{"session_id":"a","tool_name":"Agent","tool_input":{"prompt":"zebra-quartz-91"}}' >/dev/null
hook claude/pre-tool-use.sh '{"session_id":"a","tool_name":"Bash"}' >/dev/null
check "a prompt that would have been held is recorded as warned" "1" "$(count prompt_warned claude)"
check "a subagent that would have been refused is recorded as warned" "1" "$(count subagent_warned claude)"
check "an ordinary tool call records nothing" "2" "$(wc -l < "$LOG" | tr -d ' ')"

echo "=== Blocking on: holds and refusals are recorded ==="
setup
: > "$G/blocking_on"
hook codex/user-prompt-submit.sh "{\"session_id\":\"b\",\"prompt\":\"$SECRET\"}" >/dev/null
hook codex/pre-tool-use.sh '{"session_id":"b","tool_name":"spawn_agent"}' >/dev/null
hook before-submit-prompt.sh "{\"conversation_id\":\"c\",\"prompt\":\"$SECRET\"}" >/dev/null
check "a held Codex prompt is recorded" "1" "$(count prompt_held codex)"
check "a refused Codex subagent is recorded" "1" "$(count subagent_denied codex)"
check "a held Cursor prompt is recorded under cursor" "1" "$(count prompt_held cursor)"
check "every line is one JSON object with only the five fields" "t,client,kind,pressure,reason" \
    "$(jq -rs 'map(keys_unsorted | join(",")) | unique | join(" ")' "$LOG")"
check "the pressure at the time is kept" "critical" "$(jq -rs 'map(.pressure) | unique | join(",")' "$LOG")"
case "$(cat "$LOG")" in
    *zebra-quartz-91*) fail "prompt or tool input text reached the log" ;;
    *) pass "no prompt or tool input text is kept" ;;
esac

echo "=== A log that cannot be written changes nothing ==="
setup
: > "$G/blocking_on"
ln -s /dev/null "$LOG"
out=$(hook claude/user-prompt-submit.sh "{\"session_id\":\"d\",\"prompt\":\"$SECRET\"}")
check "the prompt is still held when the log is a symlink" "block" "$(printf '%s' "$out" | jq -r '.decision // "none"')"
if [ -L "$LOG" ]; then pass "the symlink is left alone, not written through"; else fail "the symlink was replaced"; fi

echo "=== The log stays small ==="
setup
: > "$G/blocking_on"
head -c 600000 /dev/zero | tr '\0' 'x' > "$LOG"
printf '\n' >> "$LOG"
hook claude/user-prompt-submit.sh "{\"session_id\":\"e\",\"prompt\":\"$SECRET\"}" >/dev/null
size=$(wc -c < "$LOG" | tr -d ' ')
if [ "$size" -lt 300000 ]; then pass "an oversized log is trimmed ($size bytes)"; else fail "log not trimmed ($size bytes)"; fi
check "the new decision is still appended after trimming" "1" "$(count prompt_held claude)"

echo ""
echo "gate-events-test: $PASSED passed, $FAILED failed"
[ "$FAILED" -eq 0 ]
