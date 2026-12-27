# S10 repair queue on macOS

Azure evaluates the discovery rule every five minutes, independently of the signed-in Mac. Run the platform discovery deployment with an operator action group. Use the same discovery.kql in both repositories. Azure handles notification delivery. Guardian scans the last 24 hours every 15 minutes while logged in. It needs Azure CLI Log Analytics read access, GitHub CLI access to jdetle/jacquard and the local prerequisites in README.md. Install with Python 3.11+.

```sh
python3 -B install-repair.py install sub-platform "$WORKSPACE_ID"
python3 -I ~/.guardian/repairs/worker/repair.py status
touch ~/.guardian/repairs/paused
rm ~/.guardian/repairs/paused
python3 -B install-repair.py remove
```

The workspace value is the Log Analytics customer ID. Removal leaves evidence in ~/.guardian/repairs. Pause before reinstalling and wait for a running trial to finish. The dependency worker pause also stops this worker. The scan command only refreshes local state. The run command requests a foreground check with publication, skipping the idle requirement. Guardian batch still enforces resource admission. Scheduled starts require a fresh Guardian sample, five idle minutes, power, capacity and 7 GB of free space. A dependency trial owns the same slot. Only one repair pair starts per wake.

## What can produce a draft

* Only the Jacquard gateway can produce a patch. An unsupported Next.js action can propose a middleware rejection when no Server Actions are declared. A public GET returning a 5xx on /about, /goals or /privacy can propose restoring a recent isolated page edit. Review the diff for lost functionality. The previous page must come from the direct parent of a single-file change of at most 60 lines in the last week.
* Other signatures stay visible as needs reproducer. No raw log line becomes a prompt, shell command, file path or URL. The scanner emits identifiers, category, a bounded public route, counts and timestamps. It never repeats a production request. A signature is a grouping heuristic, not proof of cause.
* A failing baseline probe and a passing candidate are mandatory. Both run the production build, type checks, Bun tests, disposable PostgreSQL, and the same Playwright tour with local services. The observation harness records the baseline fault. The draft includes the equivalent recovery assertion. Before and after contract outcomes must agree, unit pass counts must match and both videos must be valid. Compare timings as single samples.
* Only the page or middleware and the regression tour go in the draft. Videos and metrics live on a separate commit with the repository's visibility. Raw logs stay local. No automatic merge or deployment. A network failure is retried for about two hours. If main moves before anything is pushed, the repair is measured again. A failed check or interrupted trial holds publication. Inspect the run folder and queue.json before retrying. Draft signatures stay deduplicated even after review. The queue is local to this Mac. Worker logs and recordings need periodic disk review.

Both Container Apps console logs and Azure system events are scanned. The status command lists the last successful scan in UTC, matched lines over 24 hours, and retained queue records ordered by latest occurrence. Multiple lines can belong to one incident. System event reason codes guide investigation but never select automatic patches. Check ~/.guardian/repairs/worker.log and launchctl print gui/$(id -u)/com.guardian.s10-repairs if the scan time stops advancing.

### Investigating ordinary activity

The installed worker scans the last 24 hours of Container Apps console and system logs every 15 minutes. Run `python3 -I ~/.guardian/repairs/worker/repair.py status` and then use the same command with `context SIGNATURE` in place of `status`. Inspect five-minute buckets around the latest observation, including activity that triggered no rule. Shared correlation hashes can link other workloads. Timing alone does not establish causation.

The rolling timeline.json stores aggregates, up to eight pattern hashes and up to 64 hashed correlation keys per bucket per workload and component. It omits raw messages and identifiers, so links can be incomplete. Behavioral findings require a reproducer before automated repair. Keep stream.kql and behavior.kql synchronized with Platform infra/alerts.
