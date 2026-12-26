# Run independent checks when the Mac has room

A batch turns a reviewed JSON file into a foreground queue. It needs Python 3.9+ and a running Guardian daemon with resource budgets. Start in a trusted checkout with disposable local fixtures. A command has your account's access, environment and current working directory. Never run a plan or checkout supplied by an untrusted pull request. Jobs share files. Use read-only checks, independent output directories or a common lock. This command cannot sign a review on your behalf.

Save this example as checks.json in a repository with a tests folder.

```json
[
  {"id":"unit","argv":["python3","-m","unittest"],"shards":2,
   "items":["tests.test_checkout","tests.test_retry","tests.test_refund"],"memory_mb":128},
  {"id":"browser","argv":["npm","run","test:browser"],"heavy":true,
   "memory_mb":768,"lock":"browser","priority":80,"timeout":300},
  {"id":"verify","argv":["npm","run","smoke"],"memory_mb":128,"needs":["unit","browser"]}
]
```

```sh
guardian work batch checks.json
guardian work batch checks.json --run --out first --slots 4
guardian work batch checks.json --run --out second --slots 4 --history first/status.json
```

Preview prints the expanded plan without starting jobs. Guardian spreads unique items round-robin across shards. Depending on a group requires all its shards. Larger priorities (0–100) run first. Within each priority, a matching successful history moves longer checks forward. It compares command plans, so keep revision and machine differences in mind. A locked or oversized task leaves space for smaller independent work. Failures block descendants. Repeating a batch starts a fresh run.

Guardian reads the daemon sample before launches. Critical pressure, a legacy denial, missing or stale readings stop new admissions. Strained or recovering machines admit at most two jobs. Slots are a ceiling. Guardian reserves 768 MiB and subtracts declared memory for running tasks from current headroom. Heavy checks also share the sample's remaining heavy capacity. These are estimates, not enforced CPU or RAM quotas. This foreground runner does not acquire leases from other tools or change automatic agent settings. One batch runs per user. Active jobs finish on pressure changes. The default timeout is 120 seconds per job. Timeout stops its process group. Commands must not daemonize.

Read the private output directory's status.json during or after execution. It records the last transition, task timings and capacity changes. Logs may contain sensitive output. A nonzero exit means the batch did not fully pass. If no job can start and none is running, the default 120-second wait ends with deferred work. Adjust it with --wait-seconds. Ctrl-C cancels the foreground batch.

Run the scheduler tests with `python3 -B tests/batch_test.py`.
