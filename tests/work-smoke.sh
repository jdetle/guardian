#!/bin/bash
# `guardian work` end to end, with a stand-in for `claude` and a home folder of its own.
# Usage: tests/work-smoke.sh [path to guardian]   (default: target/debug/guardian)
set -euo pipefail
cd "$(dirname "$0")/.."
GUARDIAN="$(cd "$(dirname "${1:-target/debug/guardian}")" && pwd)/guardian"
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
export HOME="$T/home"
mkdir -p "$HOME/.local/bin" "$HOME/.guardian" "$T/repo"
export PATH="$HOME/.local/bin:/usr/bin:/bin"
cat >"$HOME/.local/bin/claude" <<'C'
#!/bin/bash
if [ "$1" = auth ]; then [ ! -f "$HOME/signed_out" ]; exit; fi
printf '%s\n' "$PWD" "$@" >"$HOME/args"
[ -n "$GUARDIAN_SCRATCH" ] || exit 99
echo "$GUARDIAN_SCRATCH" >"$HOME/last-scratch"
echo disposable >"$GUARDIAN_SCRATCH/build.log"
prompt=$(cat)
printf '%s' "$prompt" >"$HOME/prompt"
case "$prompt" in *FAIL*) exit 7 ;; *SLOW*) sleep 30 ;; esac
git worktree add -q ".claude/worktrees/$3"
echo "all done"
C
chmod +x "$HOME/.local/bin/claude"
git -C "$T/repo" init -q
git -C "$T/repo" -c user.name=t -c user.email=t@example.invalid -c commit.gpgsign=false commit -q --allow-empty -m first

has_trust() { printf '{"projects":{"%s":{"hasTrustDialogAccepted":true}}}' "$(cd "$T/repo" && pwd -P)" >"$HOME/.claude.json"; }
ok() { echo "ok: $1"; }
die() { echo "FAIL: $1"; exit 1; }
has() { grep -qF -- "$2" <<<"$1" || die "$3 (got: $1)"; ok "$3"; }
g() { "$GUARDIAN" work "$@" 2>&1 || true; }

has "$(g)" "Off:" "off until asked"
has "$(g on </dev/null)" "for a person to decide" "no terminal, no permission"
[ ! -e "$HOME/.guardian/work_on" ] || die "it turned on anyway"
has "$(g on --yes)" "On:" "turns on"

has "$(g add --in "$T/repo" x)" "trust" "only in a folder the person trusts"
has_trust
has "$(cd "$T/repo" && printf -- '--help me "$(touch x)"\nmore' | "$GUARDIAN" work add)" "Queued" "adds from stdin"
touch "$HOME/signed_out"
has "$(g run-next)" "signed out" "a signed-out claude runs nothing"
has "$(g)" "paused" "and pauses"
has "$(g list)" "waiting" "and the job still waits"
rm "$HOME/signed_out"
has "$(g run-next)" "Finished" "runs the job"
[ ! -e "$(cat "$HOME/last-scratch")" ] || die "successful job left scratch behind"
has "$(cat "$HOME/prompt")" '--help me "$(touch x)"' "the prompt arrives as typed"
has "$(cat "$HOME/args")" "--worktree" "in a worktree"
has "$(cat "$HOME/args")" "acceptEdits" "with edits only"
if grep -qiE "skip-permissions|bypass" "$HOME/args"; then die "it skips permission checks"; fi
has "$(g list)" "No jobs" "a finished job leaves the queue"
has "$(g log)" "work: " "the log says where the work is"

g add --in "$T/repo" FAIL >/dev/null
has "$(g run-next)" "status 7" "a failure is reported"
[ -s "$(cat "$HOME/last-scratch")/build.log" ] || die "failed job lost its logs"
has "$(g run-next)" "no job is waiting" "and not repeated"
id=$(g list | head -1 | cut -c1-8)
g retry "$id" >/dev/null
has "$(g list)" "waiting" "until retried"
g remove "$id" >/dev/null

g add --in "$T/repo" SLOW >/dev/null
g run-next >"$T/slow" &
for _ in $(seq 50); do [ -s "$HOME/.guardian/work_run.pid" ] && break; sleep 0.1; done
has "$(g list)" "running" "shows the running job"
has "$(g remove "$(g list | head -1 | cut -c1-8)")" "stop it first" "will not remove a running job"
has "$(g run-next)" "another job is running" "one at a time"
has "$(g stop)" "Told the job to stop" "stops it"
wait
has "$(cat "$T/slow")" "it was stopped" "and says so"

g retry "$(g list | head -1 | cut -c1-8)" >/dev/null
g run-next >"$T/slow" &
for _ in $(seq 50); do [ -s "$HOME/.guardian/work_run.pid" ] && break; sleep 0.1; done
pid=$(head -1 "$HOME/.guardian/work_run.pid")
pkill -KILL -f "$GUARDIAN work run-next"
wait
kill -0 "$pid" 2>/dev/null || die "the job should outlive a killed runner"
g add --in "$T/repo" next >/dev/null
has "$(g run-next)" "Finished: next" "after a killed runner the next job runs"
sleep 0.5
if kill -0 "$pid" 2>/dev/null; then die "the orphan is still going"; fi
ok "and the orphan is ended"
has "$(g log)" "cut off" "and recorded"

echo '{"id":"aaaaaaaa-1","title":"note","body":"note","workspace_path":"/tmp"}' >>"$HOME/.guardian/agent_queue.jsonl"
g remove "$(g list | head -1 | cut -c1-8)" >/dev/null
has "$(g run-next)" "no job is waiting" "a saved note is never run"
g add --in "$T/repo" FAIL one >/dev/null
g add --in "$T/repo" FAIL two >/dev/null
g run-next >/dev/null; g run-next >/dev/null
has "$(g)" "two jobs in a row" "two quick failures pause it"
[ "$(grep -c note "$HOME/.guardian/agent_queue.jsonl")" = 1 ] || die "the note was lost"
# A hook can give us an explicit git directory, working tree and index.
(
  cd "$T/repo"
  echo changed > change.txt
  git add change.txt
  git -c user.name=t -c user.email=t@example.invalid -c commit.gpgsign=false commit -qm second
  echo staged > change.txt
  git add change.txt
  echo unstaged > change.txt
  count=$(git worktree list --porcelain | grep -c '^worktree ')
  report=$(GIT_DIR="$PWD/.git" GIT_WORK_TREE="$PWD" GIT_INDEX_FILE="$PWD/.git/index" \
    "$GUARDIAN" work compare --now --base HEAD^ --claim 'change.txt appears' -- \
    git grep -q changed HEAD -- change.txt)
  has "$report" '"before":"check exited with status 1"' 'base reads the isolated commit'
  has "$report" '"after":"passed"' 'head reads the isolated commit'
  test "$(git show :change.txt)" = staged || die "comparison changed the index"
  test "$(cat change.txt)" = unstaged || die "comparison changed the working tree"
  test "$count" = "$(git worktree list --porcelain | grep -c '^worktree ')"
)
echo "All good."
