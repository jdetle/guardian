# Resource-aware agent hooks

Upgrade the CLI and daemon together using the repository installer, then run
`guardian hooks install --upgrade` to update existing integrations. Approve
changed Codex hooks in `/hooks` or Settings → Hooks and open fresh sessions.
Use `guardian hooks status` to check installation and recent tool events.
An event confirms that the adapter ran. It cannot verify a client's response.

For warnings only, run `guardian blocking off` and `guardian budget --profile advisory`.
Claude Code and Codex show resource advice in the UI and pass it to the agent.
Repeated prompt warnings stay quiet for ten minutes per session unless pressure
worsens. Tool warnings have a separate cooldown. Normal permission checks and
the separate cloud spending guard still apply.

Run ordinary reads and targeted
tests in each client. Check `guardian budget` or the System tab for activity.
Select `guardian budget --profile balanced` for two shared heavy slots or
`guardian budget --profile responsive` for one slot and earlier intervention.
Blocking requires the existing `guardian blocking on` opt-in, which also
applies to prompt policy. Advisory only changes the resource gate.
`guardian snooze 15` pauses restrictions. The one-shot prompt override
does not bypass tool admission. Return to the original tool gate with
`guardian budget --profile legacy`. Changes take effect on the next sample.
The CLI and app store the selection in ~/.guardian/budget-profile.json,
which takes precedence over config.toml. Remove that override to follow TOML.

Optional config.toml defaults, exported by the daemon to hook_policy.json:

```toml
[resource_budget]
profile = "legacy"
cpu_percent = [70, 85]
memory_gb = [2, 1]
disk_gb = [15, 5]
paging_mb_s = [1, 10]
```

The pairs are constrained and critical thresholds. RAM reserves scale with
physical memory from 8 to 32 GB. Responsive multiplies CPU thresholds by
0.85 and RAM and disk reserves by 1.5. CPU and paging need three samples.
Paging alone can constrain work. Critical paging also requires memory
pressure. Thermal and RAM emergencies apply immediately. Recovery requires
10 stable seconds. Disk uses free space on the home volume. Disable storage
checks with the existing disk.enabled switch.

Constrained compute allows one heavy operation, requests serial workers
where supported and defers new subagents. Critical compute defers recognized
heavy starts. Constrained disk serializes builds, installations and image
downloads. Critical disk defers those starts independently. Reads, cleanup
and unknown commands continue. Command recognition covers common direct
invocations only. Scripts, shell pipelines, remote execution, background
processes and tools without hook events cannot be reliably governed.
Guardian never rewrites commands, deletes data, retries jobs or kills workers.

Reservations in ~/.guardian/reservations.json use hashed session and call
identifiers. Matched completions, Claude failures and stop/end events
release them. Missing callbacks expire after 30 minutes. Unpaired and
background starts reserve 12 seconds for burst control. The ledger keeps
16 recent decisions without command text. A lock timeout, missing telemetry,
future timestamp or sample older than 30 seconds leaves tools available.

Run `cargo test -j1`, `swift test --package-path app -j 1` and
`python3 tests/stress/resource-budget.py target/debug/guardian` after
building the CLI. The adapter test runs in a temporary home and reports
wall-clock latency including shell startup. Compare a release binary on
an idle machine against 15 ms median and 50 ms p95. For live validation,
check each client's hook approval and observe denials with a harmless test
fixture before relying on enforcement.
