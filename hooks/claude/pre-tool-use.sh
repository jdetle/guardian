#!/bin/bash
# Claude Code PreToolUse — resource admission or legacy advisory (never auto-allows).
# Claude Code and Codex share one hook protocol; the implementation lives in ../codex/.
set -euo pipefail
export GUARDIAN_HOOK_FORMAT=claude
SCRIPT_DIR="${BASH_SOURCE[0]%/*}"
[[ "$SCRIPT_DIR" != "${BASH_SOURCE[0]}" ]] || SCRIPT_DIR=.
SCRIPT_DIR="$SCRIPT_DIR/.."
source "$SCRIPT_DIR/codex/pre-tool-use.sh"
