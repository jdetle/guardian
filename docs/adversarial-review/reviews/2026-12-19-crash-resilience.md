---
date: 2026-12-19
slug: crash-resilience
mode: diff-audit
status: proceed
scope: multi-file
diff_base: origin/main
veto_fired: false
follow_up_open: true
caught_real_issue: pending
---

# Adversarial review — Guardian reliability and S10 delivery

**Date:** 2026-12-19
**Branch:** `codex/crash-resilience`
**Scope:** Reviewed the report from #44, resource hooks and reservations, and S10 SDK delivery. This audit covers implementation 040b4f7 against e4862ef. The branch has no PR.

```text
$ git diff origin/main...HEAD --stat
 README.md                                          | 10 ++-
 hooks/lib.sh                                       |  5 +-
 hooks/prompt-gate-common.sh                        | 20 ++++-
 hooks/session-start.sh                             |  6 +-
 hooks/tool-gate-common.sh                          | 10 +--
 s10/README.md                                      |  4 +
 s10/packages/s10-node/src/__tests__/growth.test.ts | 14 +++
 s10/packages/s10-node/src/index.ts                 |  2 +
 s10/packages/s10-schema/src/index.ts               | 20 +++++
 s10/packages/s10-web/src/__tests__/growth.test.ts  | 27 ++++++
 s10/packages/s10-web/src/__tests__/mirror.test.ts  |  3 +-
 s10/packages/s10-web/src/__tests__/sdk.test.ts     |  3 +-
 s10/packages/s10-web/src/__tests__/vitals.test.ts  |  2 +-
 s10/packages/s10-web/src/index.ts                  | 45 ++++++++--
 scripts/guardian-report.py                         | 99 +++++++++++++++++++---
 src/budget.rs                                      | 64 ++++++++++----
 src/lib.rs                                         | 15 +++-
 src/stats.rs                                       | 98 ++++++++++++++++++++-
 tests/guardian-report-test.py                      | 44 +++++++++-
 tests/stress/blocking-opt-in-test.sh               |  3 +-
 tests/stress/resource-budget.py                    | 22 +++++
 21 files changed, 450 insertions(+), 66 deletions(-)
```

## Offense

- A panic can interrupt the 30-sample save interval in `src/lib.rs:584-599`. After reboot, launch a paired job with one slot, skip its completion callback and restart with a new boot identity. The old ledger could reserve that slot for 30 minutes.
- Three agents simultaneously requesting a single slot produced two admissions in one run of `tests/stress/resource-budget.py`. The ledger fails open after lock contention. The observed result is consistent with that deadline, though the specific cause was not instrumented.
- With a balanced budget, “Explain the latest commit” matched the old substring check for “test”. A quiet machine could receive load guidance for an ordinary question.
- One panic appearing in both active and retired reports can inflate `incidents.current.kernel_panics`. Counting `incidents.current.jetsam_events` as laptop crashes would also misclassify per-app memory limits. A missing directory could look like a perfect week.
- Enqueue a cyclic attribute, then record a bug and flush. The old breadcrumb preserved the cycle and JSON serialization failed before the network handler. With browser batch size one, a burst could start one compression and request per event before any failure established backoff.

## Defense

- Guardian now checkpoints on entry to critical pressure and synchronizes the stats file before rename. Boot identity changes clear leases and stale advice. A daemon-only restart keeps reservations. The 40 ms lock deadline remains bounded. Three consecutive runs of the concurrent admission test passed after the change.
- The budget prompt uses the existing explicit local workload rules, skips overlapping messages and honors snooze. Blocking remains opt-in. The adapter tests cover ordinary questions, CI, constrained work, snooze, and all three clients.
- Local timestamps and categories survive rotation for 60 days. The report compares the same elapsed portion of adjacent periods, merges duplicates, and flags unavailable or partial diagnostics. Fixtures cover time boundaries, malformed entries and unreadable sources.
- S10 drops unserializable attributes before recording breadcrumbs. Browser sends share one drain, preserve retry order and have a deadline where supported. Node and browser tests exercise crash context, mutation and transient failures.
- Compared all listed files with the fetched default branch. No upstream reversions, package changes, installer changes or unrelated feature edits surfaced. The three existing web test import fixes enable the package type check.

## Synthesis

**Decision:** Proceed with the tested branch. Keep diagnostic data local. Treat fewer panic and memory reports under comparable use as encouraging evidence. Pressure duration and warning totals provide context.

**Unresolved risk:** OS retention can hide incidents and same-second reports can merge. Sudden power loss can leave no panic file. A busy ledger can still fail open. S10 queues are volatile until delivery. Runtime tests simulated a boot change and transport failure without inducing a real crash.

**Follow-up:** Guardian maintainer — after two comparable weeks of collection, compare both incident counts and sampled workload. Check coverage before interpreting a decrease.

**Rollback:** If a normal reboot is counted as a panic, a hook blocks without opt-in, or delivery duplicates a successful batch, revert 040b4f7 and rebuild the affected components. Preserve local history for diagnosis.
