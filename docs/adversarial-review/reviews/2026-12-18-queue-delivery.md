---
date: 2026-12-18
slug: queue-delivery
mode: diff-audit
status: proceed
scope: Guardian queue and S10 Node delivery
diff_base: origin/main
veto_fired: false
follow_up_open: false
caught_real_issue: yes
---

# Guardian queue and S10 delivery

## Scope

```
 CONTRIBUTING.md                                    |  24 ++
 Cargo.lock                                         |   2 +-
 Cargo.toml                                         |   2 +-
 README.md                                          |   2 +-
 s10/packages/s10-node/README.md                    |  10 +-
 s10/packages/s10-node/src/__tests__/client.test.ts |  32 +++
 s10/packages/s10-node/src/__tests__/growth.test.ts |  30 +++
 s10/packages/s10-node/src/index.ts                 |  46 +++-
 scripts/guardian-queue.sh                          | 248 +++++++++------------
 tests/stress/containerized-test.sh                 |  22 +-
 tests/stress/queue-test.py                         |  45 ++++
 11 files changed, 305 insertions(+), 158 deletions(-)
```

## Offense

- Pipe a large queue listing to a slow reader, then submit a blocked prompt. Holding the exclusive lock while printing would delay that hook.
- In s10/packages/s10-node/src/index.ts, passing an entire retry batch as individual arguments to unshift can exceed runtime argument limits. A failed large send could lose the batch.

## Defense

- The reader captures the file length and releases the lock before printing. Pops replace the file and appends start outside the snapshot.
- Retries concatenate arrays. Tests cover a 5,001-event retry and a burst while the first request stalls.
- The branch starts at 9a48a72. The Rust workspace under s10/services/s10 contains every Rust path in Platform at a7aead0. No backend changes were needed.

## Synthesis

Proceed. The in-memory SDK queue can still overflow during sustained outages. The SDK README describes that limit.
