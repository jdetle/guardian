# Guardian dependency trials

This optional macOS worker uses Guardian 0.21 foreground batches. It never enables automatic Claude jobs, signs reviews, merges or deploys. The reviewed repositories and supported update groups live in runner.py.

| Repository | Direct update groups | Runtime checks |
| --- | --- | --- |
| jdetle/guardian, S10 console | Next.js, React with React DOM, Semiotic | Production builds, Bun tests, Chromium login, handoff, Machines and Guardian feed tests against a mock service |
| jdetle/jacquard, web | pg, React with React DOM, Three.js | Production builds, type checks, Bun tests, disposable PostgreSQL JSONB and rollback, local Rust service with test GitHub OAuth, practice signing, stale readings, import and checkpoint restoration |

## Operating the worker

Use a logged-in Mac with Guardian and its daemon, Python 3.11+, Homebrew Git, authenticated GitHub CLI, Node, Bun, PostgreSQL tools, FFmpeg, the Playwright Chromium build matching the lockfile, and the pinned Jacquard Rust toolchain with cached crates. The login needs permission to fetch both repositories, add branches and open pull requests. The worker needs at least 8 GB free for a new pair. Use a trusted checkout.

```sh
python3 -B scripts/patrol/test_runner.py
python3 -B scripts/patrol/install.py install
launchctl print gui/$(id -u)/com.guardian.dependency-trials
cat ~/.guardian/dependency-trials/{guardian,jacquard}.json
```

The LaunchAgent wakes at login and every 30 minutes. Each repository is normally due once a day. It waits for AC power, five minutes of input inactivity, a fresh daemon sample, low CPU use and no reported active agent. Guardian admits one heavy step at a time. An active step can finish when you return. Launching a new step checks for spare capacity again. Stale state, pressure, failures and missing evidence hold publication. Read history.jsonl and scheduler.log in the same directory for the reason. Failed work retries after six hours. Use the following commands separately to pause, resume or uninstall.

```sh
touch ~/.guardian/dependency-trials/paused
rm ~/.guardian/dependency-trials/paused
python3 scripts/patrol/install.py remove
```

## When an update breaks something

The worker blames an update only when main passed and the candidate failed in the same run. It then moves on to the next update within the hour. After two failures it leaves that version alone until the app's code on main changes. The reasons are in guardian-failed.json and jacquard-failed.json.

Releases younger than three days are not resolved, including security fixes. Apply an urgent one by hand.

If the app has a `generate` script, the worker runs it on the candidate inside the trial sandbox. Changed lib/*.generated.ts files go into the draft. S10 uses this for the chart theme that it copies from Semiotic.

Other failures can go to Claude. This is off until you create the file below. It needs a signed-in `claude` command and can spend up to $2 of usage per failed trial.

```sh
touch ~/.guardian/dependency-trials/ai-repair
rm ~/.guardian/dependency-trials/ai-repair
```

Claude gets the failure log and a clean copy of the candidate. It has file tools confined to that copy, with no commands, web access, connectors or personal settings. fixes.py accepts at most six .ts, .tsx or .css files and 160 changed lines. It refuses edits to tests, packages, configuration, sign-in, sessions or permissions, and edits that silence an error. The full trial then runs again in the sandbox. A fix that passes becomes a draft that names each edited file. A person still decides whether to merge.

Installation copies a reviewed snapshot. Reinstall after changing this worker. The scan command resolves candidates without publishing and refreshes the daily timer. Each idle wake rechecks open dependency PRs. When the current review closes, the worker refreshes the queue against main immediately, even before the next daily scan. Capacity deferrals retry after 30 minutes.

## Trust and evidence

Only trusted upstream main branches are tested. Never point this at third-party pull requests. The worker resolves compatible stable versions inside the existing manifest ranges. It prioritizes reductions in package/advisory pairs. It skips new findings, compares test names and browser outcomes, checks recordings, and rechecks the base before creating a draft. Timing differences are descriptive single measurements. The production services and customer accounts are outside the trial. These checks cover the listed journeys, not every code path in an upgraded package.

Installs disable lifecycle scripts. The worker passes a limited environment to tests. The macOS trial profile limits filesystem writes and outbound connections during builds and test execution. It does not provide VM isolation. Dependency metadata and package downloads require network access. The worker uses a local GitHub login outside the test process. The manifest, the lockfile and any code change described above go into the update branch. The two WebM files and metrics live on a separate evidence branch with the same repository visibility. Do not delete that branch while reviewers need the links. The S10 clips run at half speed. Raw service logs and fixture sessions are never attached.

A matching evidence or update ref suppresses duplicate submissions for a version. If publication is interrupted after a ref is created, inspect the remote refs before retrying. Close or merge drafts manually. A new repository needs its own reviewed recipe and assertions before inclusion.
