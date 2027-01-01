# Guardian

[**S10**](s10/README.md) is a sibling project in this repository. It collects and queries telemetry in Postgres.

In the Guardian dashboard, open **S10 Alerts**, enter your S10 console URL, and choose **Sign In with Microsoft**. After you complete the device-code sign-in, Guardian shows the current Sentinel rule states, with firing alerts first. It refreshes once a minute while the tab is open. Both the macOS app and the S10 console need the version that includes this integration.

**Agent resource monitor for AI coding agents** — **Cursor**, **OpenAI Codex**, and **Claude Code** are supported today.

**Keep agents useful—and keep your Mac from melting down.**

Guardian is a macOS stack that closes the loop between *what your machine is doing* and *what your agent tools are allowed to assume*. It samples CPU, memory, swap, disk, and per-agent memory (Cursor, Claude, Codex), writes shared state under `~/.guardian/`, and wires that into each editor through hooks. Agents get live pressure context in every session; the daemon enforces limits when things get hot. **Prompt-level gates** warn by default and, once you opt in (`guardian blocking on`), can pause sends when CPU/memory pressure or Cursor’s own memory use is too high, with **human-in-the-loop** resume paths.

---

## Why this exists

### Modest laptops and Cursor

Cursor on an **older MacBook, 8 GB RAM, a nearly full disk, or a thermally limited CPU** is a different product than Cursor on a desktop with headroom. The agent stack still wants to parallelize: terminals, subagents, Docker, indexers, and long chats all compete for the same small pool of RAM and disk bandwidth. When the machine is already strained, **swap spikes, the fan never stops, UI stutters, and completions time out**—not because the model is dumb, but because the host is out of air.

Guardian targets that gap: **it makes “how hard are we pushing this laptop?” explicit and actionable** instead of invisible. Hooks inject real metrics into agent context; the daemon can throttle Docker and clamp fork storms; optional gates stop prompt floods when memory or policy says you’re past safe operating limits. You still get work done—you’re just less likely to **lose a session to overload** by stacking heavy operations on a machine that’s already redlining.

### What it mitigates in practice

| Pain point | How Guardian helps |
|---|---|
| **No visibility** — agents don’t “feel” 90% CPU or 1 GB free RAM | **Session / subagent hooks** surface CPU, memory, swap, Cursor RSS, and **disk** pressure so the model (and you) see the same numbers. |
| **Death by parallel work** — shells + Docker + subagents at once on a weak machine | **Pressure levels** and advisories steer toward sequential work; optional **prompt gates** when things are critical or Cursor memory is huge. |
| **Docker and dev services eating the box** | Optional **Docker CPU throttling** for non-essential containers under strain. |
| **Runaway process trees** (builds, test runners) | **Fork guard** with optional kill for pathological spawns. |
| **Indexing and huge contexts on a full disk** | **Disk** sampling on the home volume + **cursorignore**-style warnings for paths that blow up context and disk. |
| **Sending prompts into a machine that’s already swapping hard** | **`beforeSubmitPrompt`** warns, and once you opt in (`guardian blocking on`) can block (with **resume** / snooze), so you don’t add load at the worst moment. |

**Core idea:** *Observable pressure + honest agent guidance + daemon-side enforcement + optional gates with resume—so Cursor, Codex, and Claude Code stay usable on hardware that isn’t a dev workstation.*

---

## What ships in this repo

| Piece | Location | Role |
|---|---|---|
| `guardiand` | `src/` | Rust daemon — samples CPU, memory, swap, thermal, Docker, per-agent RSS for Cursor / Claude / Codex (~`ps`), home-volume disk (`statvfs`), writes `state.json` + `hook_policy.json` |
| `guardian` | `src/bin/guardian.rs` | User CLI (installed to `~/.guardian/guardian`) — **snooze** / **once** / **zeno** (relax effective limits toward full usage), **`disk`**, and **`hooks`** (install the agent hooks it carries, and say where each agent stands) |
| Cursor | `hooks/`, `hooks/install-hooks.sh` | Shell + stdlib Python — `sessionStart`, `beforeSubmitPrompt`, `beforeReadFile`, `preToolUse`, `subagentStart`, `postToolUse`, `stop`, `sessionEnd` (`~/.cursor/hooks.json`) |
| Codex | `hooks/codex/`, `scripts/install-codex-hooks.sh` | OpenAI Codex CLI + app — `SessionStart`, `UserPromptSubmit`, `PreToolUse`, and session tracking: `PostToolUse`, `Stop`, `SessionEnd` (`~/.codex/hooks.json`; hooks must be **trusted** in Codex once). See [docs/codex.md](docs/codex.md). |
| Claude Code | `hooks/claude/`, `scripts/install-claude-hooks.sh` | CLI, desktop app, IDE extensions — `SessionStart`, `UserPromptSubmit`, `PreToolUse`, and session tracking: `PostToolUse`, `Stop`, `SessionEnd` (merged into `~/.claude/settings.json` → `hooks`). See [docs/claude-code.md](docs/claude-code.md). |
| Policy | `~/.guardian/config.toml` | Thresholds, `[prompt_gate]`, `[tool_gate]`, `[session_budget]`, `[disk]`, `[queue]`, `[cursorignore_policy]` |
| Agent work queue | `scripts/guardian-queue.sh`, `~/.guardian/agent_queue.jsonl` | CLI to add/list/pop deferred prompts; optional enqueue-on-block + clear-pressure notifier |
| Cloud bill | `hooks/guardian-cloud.py`, `~/.guardian/cloud.json` | Reads Azure costs, prices a command or a pull request before it ships, and says what to fix first |
| Weekly report | `scripts/guardian-report.py`, `~/.guardian/gate_events.jsonl` | Text, JSON or one self-contained HTML page: time at each level, work per agent, and what the gates held, refused or warned about |
| Guardian.app | `app/`, `scripts/install-app.sh` | SwiftUI **menu bar app** (optional, no Dock icon) — level and why, snooze / allow once, memory, swap, disk, per-agent RAM, today's time at each level, config problems, and **Find space to free**. See [Menu bar app](#menu-bar-app). |
| Stress tests | `tests/stress/` | **Containerized** hook validation (no bare-metal stress) |
| Resume + zeno | `~/.guardian/guardian`, `Guardian-*.command`, `/guardian-snooze` | CLI, macOS double-click helpers, Cursor slash commands (see `hooks/resources.md`) |

---

## How it works

1. **`guardiand`** classifies pressure as `clear`, `strained`, or `critical` (optional **memory headroom ratios** in config).
2. State is written atomically to `~/.guardian/state.json` (including **`disk`** usage on the home volume); **`hook_policy.json`** mirrors gate settings for shell hooks.
3. **`beforeSubmitPrompt`** warns by default; after `guardian blocking on` it may return `continue: false` when **`~/.guardian/hook_policy.json`** and live state say so (pressure and/or **Cursor RSS** above cap). Users can **`touch ~/.guardian/proceed_once`** or **snooze** (see below)—never a dead end.
4. **`beforeReadFile`** always **`allow`**s; it may add **advisory** text when a path matches the shipped **cursorignore checklist** and isn’t covered by `.cursorignore` or **`.guardian/cursorignore-allow`**.
5. **`preToolUse` / `subagentStart`** remain **allow** + advisory (by default). Opt in to **`[tool_gate] deny_subagents_on = "critical"`** to deny *new subagent spawns* under pressure — the one thing a prompt gate cannot stop mid-turn.
6. Under load, the **daemon** enforces Docker throttling, fork guard, etc.

Host readings run on the configured interval (two seconds by default). One background
worker polls Docker and handles optional CPU limits. A stalled request can hold up Docker
data, but the host sampler never waits for the socket or the CLI. Failed polls and readings
older than three intervals mark Docker metrics unavailable. The worker retries automatically
and skips CPU updates on a failed poll. After three failures Guardian backs off to one
poll per 30 seconds. The menu bar app reports persistent outages.

### Docker Desktop recovery on macOS

Set `auto_recover = true` under `[docker]` in `~/.guardian/config.toml` to opt in.
The default is warning only. Guardian checks for another container-list timeout and
requires the local Desktop socket, zero running and paused counts, a clean VM poweroff
record, no VM process, a closed Docker.raw disk, the Desktop backend owning the socket,
and 5 GB free on the data volume. Cached counts alone never authorize a restart.
An active VM, custom socket, missing evidence or changed policy prevents the stop.
Guardian tries a graceful Desktop stop, then starts Desktop. If the stop hangs, a
forced Desktop stop requires a second timeout and fresh proof for the same backend.
Guardian limits recovery checks to one per 30 minutes per daemon process and checks
subsequent polls for recovery. It never prunes Docker data.

The app warns at 15, 5 and 1 GB free in addition to the configured disk pressure
threshold. When disk monitoring is enabled Guardian defers new automatic queue jobs
below the resource budget's free-space target (15 GB by default). Active jobs continue.
Use `guardian disk --cached --top 10` to review space usage before a large build.

---

## Quick start

### Prerequisites

- macOS 14+ (Sonoma)
- Rust (`rustup`)
- `jq` and `sqlite3` (bundled on macOS)
- `python3` (for `hooks/cursorignore_check.py`; macOS/Xcode CLI usually provide it)

### Install

```bash
bash scripts/install.sh              # daemon + CLI (required)
~/.guardian/guardian hooks install   # hooks for every agent set up on this machine
~/.guardian/guardian hooks status    # where each agent stands
```

**The hooks ship inside the `guardian` binary**, so installing or updating them needs no copy of this repository. `guardian hooks install` sets up Cursor, Claude Code and Codex, whichever are on the machine (`--cursor`, `--claude`, `--codex` to name them; `--upgrade` to only bring existing installs up to date, which `install.sh` does for you). `guardian hooks status` says, per agent, whether Guardian's hooks are installed, whether any event is missing, and whether they are this version's; it exits non-zero when an agent has an older Guardian's hooks (an agent with none is listed, not failed on: you may have left it out on purpose). The menu bar app shows the same, with **Update hooks** for the first case and **Add hooks…**, which asks first, for the second. (The app is not started from your shell, so it looks in `~/.claude` and `~/.codex`; if you set `CLAUDE_CONFIG_DIR` or `CODEX_HOME`, use the command.) Cursor's installer also puts the `/guardian-*` slash commands in `~/.cursor/commands`, and the `Guardian-*.command` clickables, the queue script and a default `hook_policy.json` (if there is none) in `~/.guardian`.

All three read the same **`~/.guardian/`** state and policy. Installing merges into the agent's existing config: re-running is safe, hooks you added yourself are kept (including on the same events), and a config it cannot parse is left untouched. The per-agent scripts (`hooks/install-hooks.sh`, `scripts/install-claude-hooks.sh`, `scripts/install-codex-hooks.sh`) do the same from a checkout.

### Following agent sessions

Every agent's hooks record its sessions in **`~/.guardian/sessions.db`**: which agent, which folder, whether it is **working** (a prompt is being worked on), **idle** (waiting for the next one) or **ended**, when it last did anything, and its prompts, turns, tool calls and subagents. The menu bar panel has one line per agent with open sessions ("Claude Code: 1 working in guardian · 2 idle"); the dashboard's **Sessions** tab lists them with a filter per agent. A turn that has been quiet for half an hour is shown as idle whatever was recorded, since an agent that is closed mid-turn never reports that it stopped.

The recording hooks (`PostToolUse`, `Stop`, `SessionEnd`; Cursor's `postToolUse`, `stop`, `sessionEnd`) only record: they print nothing and never block, and in Claude Code the first two run in the background. Recording a prompt, a tool call or a session's end costs one `jq` and one `sqlite3`; the end of a turn also scores the session and costs about a tenth of a second. What is shown is what the hooks last heard: a turn you interrupt never reports that it stopped, so its session reads as working until it has been quiet for half an hour. Tool calls and pressure samples older than sixty days are cleared when a session starts.

`install.sh` copies **`guardiand`** to **`~/.guardian/guardiand`** and points the LaunchAgent there, so `cargo clean` or a disk-space sweep of `target/` no longer kills the daemon. It exits non-zero unless the new daemon is actually writing fresh `state.json`.

Install copies default **`~/.guardian/hook_policy.json`** if missing (tune gates without recompiling).

### Claude Code

```bash
bash scripts/install-claude-hooks.sh
```

Merges **`SessionStart`**, **`UserPromptSubmit`** (prompt gate), **`PreToolUse`** (`Bash|Agent|Task` advisory) and the session-tracking **`PostToolUse`**, **`Stop`** and **`SessionEnd`** into **`~/.claude/settings.json`**. Idempotent; other hooks and settings are preserved, and entries from earlier Guardian versions are replaced. Start a new session afterwards. Details: [docs/claude-code.md](docs/claude-code.md).

### OpenAI Codex

```bash
bash scripts/install-codex-hooks.sh
```

Merges the same six events into **`~/.codex/hooks.json`**. Hooks are on by default in current Codex, but **Codex skips new or changed hooks until you trust them** — run **`/hooks`** in the CLI or open **Settings > Hooks** in the app. Details: [docs/codex.md](docs/codex.md).

### Menu bar app

```bash
bash scripts/install-app.sh            # build, install to ~/Applications/Guardian.app, launch
bash scripts/install-app.sh --login    # also start it at every login
bash scripts/install-app.sh --no-login # stop starting it at login
```

A shield appears at the right of the menu bar; its shape follows the level (outline = clear, half-filled = strained, exclamation = critical, slashed = `guardiand` not reporting), and it adds `Disk NN%` when the disk is critical. Click it for:

- the level and **why**, in the daemon's own words
- **Snooze** (up to 2 hours) and **Allow once**, with what is currently switched off
- memory, swap, CPU, disk, the kernel's memory-pressure and thermal verdicts, per-agent RAM
- **Today**: share of time at each level and how often it changed
- any **config problem** the daemon reported
- **Find space to free**: the `guardian disk` scan of all your git repositories, with each item's age and worktree status, sized by what deleting it would free. The scan `guardiand` keeps fresh in the background is shown as soon as the panel opens; **Scan again** brings it up to date. Stale bundles come first, and every group lists what frees the most at the top; ticking one ticks everything in it that can go without a look. Every row can be ticked. Press **Delete selected** and each one is checked again as it is now; the dialog names what would be lost (uncommitted files, ignored files, Docker volumes, temp files still in use) and asks before deleting anything. What an ordinary delete keeps goes through `guardian disk delete --force`. **Tick old and safe** ticks every project bundle untouched for two weeks or more. Temp files, toolchains and other things to look at closely are listed last, each also with a button that copies its removal command. Every row can be shown in Finder.
- **Agent sessions**: one line per agent (Claude Code, Codex, Cursor) with sessions open, how many are working and where, and how many are idle; an **Update hooks** button when an agent's Guardian hooks are from an older version, and **Add hooks…** for an agent that has none
- **Open dashboard** for the larger System / Sessions / Prod Errors / Docker / Settings window

The dashboard's **Prod Errors** tab shows the errors happening in production right now, read from an [S10](s10/README.md) console: each open (or regressed) issue seen in the last 15 minutes, hour or day across your apps, with event and user counts, newest first. Double-click a row, or press **Open**, to go to that issue in the console. To connect it, set `S10_CONSOLE_GUARDIAN_TOKEN` on the console, then press the gear in the tab and enter the console URL and that token. Guardian keeps the token in your login Keychain, and polls once a minute only while the tab is open.

Deploy the bundled S10 query service before updating its console. The feed groups open and regressed issues with `resource.environment` set to `prod` or `production` (for Sentry events, the event's own `environment`), ignoring case and surrounding spaces. Untagged telemetry is outside this feed. Existing Guardian users may need to re-enter their feed token once so it can be stored for that console address.


It notifies you only when load becomes critical or the disk becomes critical. The app needs macOS 14 and the Swift toolchain to build; it reads `~/.guardian/` and calls `~/.guardian/guardian`, so install the daemon first.

### Tool gate (`[tool_gate]`)

Tool hooks are advisory by default. To hard-stop subagent fan-out when the machine is already in trouble:

```toml
[tool_gate]
deny_subagents_on = "critical"   # "never" (default) | "strained" | "critical"
```

Applies to Cursor (`Task`), Claude Code (`Agent` / `Task`), and Codex (`spawn_agent`). Shell commands are never denied; a snooze lifts the deny.

### Prompt gates and resume

**Guardian only warns until you opt in.** Out of the box no hook pauses a prompt or denies a tool call: when a gate would have, the prompt or tool call goes through and the agent (and, in Cursor, you) gets a warning saying why. To let Guardian actually stop things:

```bash
~/.guardian/guardian blocking on       # asks first; then the gates below may pause prompts and deny subagents
~/.guardian/guardian blocking status   # which it is, and what would be stopped with your settings
~/.guardian/guardian blocking off      # back to warnings only
```

The menu bar panel shows **Warnings only** with an **Allow pausing…** button until you do, and a way back afterwards. The opt-in is one file, `~/.guardian/blocking_on`; it takes effect on the next hook call and applies to Cursor, Claude Code and Codex alike. Everything below (`mode`, `block_on`, `deny_subagents_on`) says *when* Guardian would stop something; this switch says *whether* it may. An upgrade from a Guardian that blocked by default goes back to warning until you run the command.

When a heavy request triggers a warning, Guardian suggests a smaller first step such as running affected tests with one worker. The optional resource budget skips prompt advice for questions, CI requests and available capacity. After a reboot, Guardian discards reservations from the previous boot. Restarting just the daemon preserves live reservations.

The default `adaptive` mode pauses a prompt only when a fresh sample shows critical pressure with critical macOS memory pressure or serious thermal pressure, and the prompt explicitly requests heavy local work. Examples include “Run the full test suite” and “Rebuild all Docker containers.” Questions, ordinary edits, ambiguous requests, and low available RAM alone pass through. The estimate uses local text rules and can miss heavy work implied by prior context.

Set a default or override individual clients in `~/.guardian/config.toml`.

```toml
[prompt_gate]
mode = "adaptive"
block_on = "critical"

[prompt_gate.clients]
cursor = "adaptive"
claude = "advisory"
codex = "adaptive"
```

- **Adaptive** uses the default workload and system-pressure checks.
- **Advisory** lets prompts through and warns on explicit heavy work during critical pressure.
- **Strict** pauses prompts at the configured `block_on` pressure (`critical` or `strained`) and supports the optional Cursor RSS cap.
- Set `enabled = false` under `[prompt_gate]` to switch off prompt gating across clients. `block_on = "never"` disables pressure-based gating.

Existing configurations without a mode pick up the adaptive default when the hooks are updated. Set `mode = "strict"` for pressure-only blocking. Either way nothing is paused without `guardian blocking on`.

Use the **Guardian menu bar** to snooze for 5, 15, 30, or 60 minutes, see when snooze ends, or resume early. **Allow once** stays armed for 10 minutes or until a prompt would otherwise be paused, whichever comes first. A new session is told when a snooze or allow-once is in force. Snooze and Allow once are shared across Cursor, Claude Code, and Codex.

- `~/.guardian/guardian once` allows one paused prompt, within the next 10 minutes. Resend it afterward. An unused token expires instead of waiting for some later block.
- `~/.guardian/guardian snooze 15` snoozes hooks for 15 minutes (120 at most; hooks ignore a `snooze_until` further out than that). To switch a gate off for longer, set it in `config.toml`, where it stays visible.
- `~/.guardian/guardian clear-snooze` resumes hooks immediately.
- `~/.guardian/guardian stats` shows the share of time spent at each pressure level per day.

**What zeno can and cannot relax:** `zeno bump` loosens Guardian's own numeric thresholds (CPU, available RAM, swap, disk, Cursor RSS). It does not override macOS's verdicts — kernel memory pressure and thermal pressure still escalate at any zeno step. When a block's `Why:` names one of those, use **snooze** or **once**.

### Session budget (Cursor memory)

**`[session_budget]`** uses aggregate **Cursor RSS** in megabytes (`state.json` → `cursor.resident_memory_megabytes`, summed from `Cursor*` processes via `ps`). **`warn_cursor_rss_megabytes`** drives an advisory in **`sessionStart`**.

**Strict-mode prompt blocking** from RSS is controlled by **`[prompt_gate].block_on_session_budget`** (default **off** in new installs). When enabled, **`beforeSubmitPrompt`** only blocks for RSS when **pressure is not `clear`** *and* RSS is above **`max_cursor_rss_megabytes`**—so a healthy machine (clear CPU/memory/swap) is not blocked just because Cursor is using a few GB. Set **`max_cursor_rss_megabytes = 0`** to disable RSS-based blocking entirely.

If you still see messages about **“Parallel workspace load”** and **`~/.cursor/projects` count**, your **`~/.cursor/hooks/guardian/`** scripts are outdated; run **`bash hooks/install-hooks.sh`** from this repo and restart **`guardiand`** so **`~/.guardian/hook_policy.json`** matches **`config.toml`**.

`cursor.active_sessions` still counts **directories under `~/.cursor/projects`** for diagnostics only (that count can stay high from stale folders).

### Disk (`[disk]`)

**`[disk]`** (`enabled`, `warn_used_percent`, `critical_used_percent`, `background_scan_minutes`) samples the volume containing your home directory and sets `state.json` → **`disk.level`** to `clear`, `warn`, or `critical` from **`warn_used_percent`** / **`critical_used_percent`** (defaults **85** / **93**). **`sessionStart`** and **`subagentStart`** add short advisories when space is tight; see **`hooks/resources.md`** for cleanup ideas (worktrees, Docker images, caches).

### Agent storage workflow

[AGENTS.md](AGENTS.md) describes what agents should keep and what to remove at handoff.
Claude Code also gets a [project rule](.claude/rules/guardian-storage.md) pointing to it.
When the disk is tight, SessionStart reminds the agent to reuse shared caches and inspect
the saved scan. PostToolUse, Stop and SessionEnd release resource reservations. They do
not remove project files or package caches.

### Disposable agent output

Guardian creates a private `$GUARDIAN_SCRATCH` for queued jobs. For a one-off check,
wrap the whole noninteractive workflow, including its last consumer.

```sh
guardian disk scratch -- sh -ec 'git diff --stat > "$GUARDIAN_SCRATCH/stat.txt"; cat "$GUARDIAN_SCRATCH/stat.txt"'
```

A successful run removes only its own directory under `~/.guardian/scratch/`. Use
single quotes so the child shell expands the variable. Standard input is disabled.
Guardian leaves the working directory, TMPDIR and package caches unchanged.
Keep deliverables and work outside scratch. To retain diagnostics, create
`$GUARDIAN_SCRATCH/.keep` before the command exits. Failed runs, a busy process
group, open files, changed directory identity, links, recognized source files,
repositories, databases, credentials and cache markers cause retention.
The guard list cannot recognize every file format. Guardian never sweeps old
folders based on age or guesses that a chat turn ended the workflow.

The System dashboard's Disk tile ranks candidates by estimated space recovered.
Use the [read-only browser preview](demos/dashboard/README.md) to inspect the native layout.

### Finding space to free (`guardian disk`)

```bash
~/.guardian/guardian disk                  # list the biggest targets (read-only)
~/.guardian/guardian disk --cached         # the last saved scan, at once, without scanning
~/.guardian/guardian disk --fresh          # measure everything again, reusing nothing
~/.guardian/guardian disk --older-than 14  # only projects and worktrees untouched for 2+ weeks
~/.guardian/guardian disk clean            # list, then choose what to delete
~/.guardian/guardian disk delete ~/code/app/target   # delete specific targets
~/.guardian/guardian disk save --delete ~/code/app-wt   # commit and push a worktree's unsaved work, then remove it
```

The scan walks your home folder for **every git repository** (skipping `Library`, media folders, and `Desktop` / `Documents` / `Downloads`, which macOS guards with a permission prompt; add one with `--root`) and reports:

- **Build output and dependencies** inside projects: `target/`, `node_modules/`, `.next/`, `.build/`, `Pods/`, virtual environments, and similar.
- **Linked git worktrees**, each checked for unsaved work: uncommitted or untracked files, commits on a detached HEAD that exist nowhere else, a lock, and ignored files git keeps no copy of (`.env` files, local databases, notes) anywhere in the worktree.
- **Tool caches**: Cargo, npm, pnpm, Bun, pip, uv, Homebrew, Go, Gradle, Maven, Xcode and Simulator data, Playwright browsers, Docker's disk image, model caches and the Trash.
- **What is left in the temp folders** (`$TMPDIR` and `/private/tmp`): test runs and tools leave folders there that are never cleaned up while the machine stays on. Your own entries at the top level are listed by name with the random ending removed (`tm-e2e-db-AbC123` and eighty like it become one line, `tm-e2e-db-*`), with how many there are and the newest and oldest modification time among them. That is each entry's own time: a folder's does not move when a file deeper inside it is written. A name is listed when its entries add up to the size floor, and a git checkout among them is pointed out. Something still running may own them, so an ordinary delete keeps them, `clean` never offers them, and they are totalled apart from the space deleting would free. They go only when you pick them (`guardian disk delete --force`, or ticking the row), which deletes every entry the name stands for and warns first about git checkouts and anything changed in the last day. The command shown beside a group is more careful: it leaves git checkouts and any entry holding something modified in the last day.
- **What has not been used lately**: things no tool made, which only you can judge. Guardian lists them apart, leaves them out of what it says deleting would free, and **never deletes them**, even with `--force`. Each row carries a command that moves it to the Trash or shows it in Finder. The Trash takes space until you empty it.
  - **Apps** with no sign of use for 30 days, in `/Applications` and `~/Applications`. Guardian goes by the most recent of several signs: when Spotlight saw the app opened, when it was installed, when its program file was last read (macOS does not record every read), when its settings, saved windows or data last changed, and whether it is running. If Spotlight has no record of any app being opened, no app is listed; if it has none for one app, the row says so. Settings of sandboxed apps, which macOS keeps elsewhere, are not looked at. When `git`, `cc` and `swift` run from inside Xcode, the row says so and gives the command that sets up or switches to the stand-alone tools instead.
  - **The data an unused app keeps** in `~/Library/Application Support`, when the folder is named exactly like the app. This can be larger than the app, and it stays on the list after you remove the app, unless something writes to it again. A folder that another app in use shares is not listed.
  - **Large files** with no sign of use for 90 days, and **installers** left in `Downloads` for 14. Files in projects, hidden folders, app libraries the Music and TV folders, and packages such as a Photos library are left out, and so are files whose content is only in iCloud, which take no space here. A file downloaded from iCloud Drive can be cleared with Finder's **Remove Download** and stays in iCloud. For any other file, the row says to copy it somewhere first.

  Files are found by asking Spotlight, so `Desktop`, `Documents` and `Downloads` are covered without being walked. What Spotlight does not index is not found. "No sign of use" is an inference: reading a file from a script, for example, may leave no trace.

Under the first line it also says two things that fill a disk without being in any folder it lists:

- **Swap.** `Swap takes 7.0 GB of this disk.` The swap files come out of the same free space as your home folder. No deletion returns that space; a restart does.
- **What changed since the previous scan**: how free space moved, how much of that is in what Guardian measures and in swap, and how much new use is in neither. A large "in neither" means the disk is filling from somewhere this list does not look. It is an estimate with two known limits. A folder counts as changed only when it is measured again, so growth deep inside a folder whose saved size was reused shows as "in neither" at first, and is then counted as listed by the scan that measures it again (within 12 hours, if that scan has the time), with no matching fall in free space. And files shared between copies count for nothing, as they do in the sizes. With `--cached` the line is about the last two saved scans, not about now.

In `--json` these are `swap_bytes`, `growth` (`since`, `seconds`, `free_change_bytes`, `listed_change_bytes`, `swap_change_bytes`, `unlisted_change_bytes`), `listed_bytes`, and `temp_bytes` / `temp_freed_bytes`. A temp target is an entry of `targets` with `"kind": "temp"`, `"deletable": false`, and `entry_count`, `newest_modified` and `oldest_modified`; when it stands for several entries its `path` is their shared name ending in `*`, not a folder. Temp targets are not counted in `review_bytes`, and `--top` limits them separately from the rest. Unused things have `"kind"` `"app"`, `"appdata"` or `"file"`, are totalled in `unused_bytes` / `unused_freed_bytes`, and are limited and left out of `review_bytes` in the same way. `listed_bytes` is everything Guardian measures, temp and unused things included.

**Stale things come first, bundled.** Anything untouched for a week or more is grouped by project (a repository with all its worktrees and build folders) and by how long it has sat: 90 days or more, 30 to 89, 14 to 29, 7 to 13. The longest untouched bundles are listed first, and within a band the ones that free the most. A bundle is listed when it adds up to the size floor even if none of its folders would on its own, which is how fifty small forgotten worktrees become one line. Each bundle says how much of it can be deleted now and how many of its folders need a look or their own command first. `guardian disk clean` offers a bundle as one numbered choice, and `old` picks every project bundle untouched for two weeks or more. Download caches that refill themselves are dated by when something was last added at their top level and bundled as "Tool caches"; they are never picked by `old`, and toolchains, models and Docker's disk are not dated at all, because nothing records when those were last used. What is in use is listed after the bundles, largest first.

Every target shows its size, how long the project has gone untouched, and whether it **comes back on its own** or needs a **look before deleting**. Projects are measured oldest first inside a time budget (`--seconds`, default 45), at background I/O priority, so the scan is safe to run on a machine that is already struggling; anything not reached is counted and reported.

**Sizes are what deleting would free**, which can be much less than what a folder appears to occupy. A `node_modules` installed by bun or pnpm is made of clones of the files in that tool's cache: every copy looks like a gigabyte, and deleting one frees almost nothing, because the data stays for the other copies. Such a row says so ("1.0 GB in size, of which 1.0 GB is shared with other copies"), sorts below folders that really give space back, and the totals count only what would be freed. A file with several names (hard links, common in `target/`) is counted once, and as freed only if every name is inside the folder.

**Scans remember what they measured.** Results are saved to `~/.guardian/disk_index.json`. The next scan measures only what is new, was touched since, was measured only in part, or has not been measured for 12 hours; everything else keeps its saved size. A scan that runs out of time measuring is carried on by the next one, starting with what has never been measured, so running it again makes progress. The search for repositories is not carried on in the same way: it starts from the top each time, keeps what an earlier search found beyond where it got to, and is given more of the time after a search that was cut short. In a very large home folder, give it longer with `--seconds`. Folders found only through `--root` are kept until the next scan that does not pass that root. `--cached` prints the saved scan immediately and `--fresh` ignores it.

What git said about a worktree is saved the same way, because asking takes a second or more per worktree: git is asked again when the worktree shows a sign of use (a commit, checkout or staged change, or a change at its top level) or after 12 hours. A listing can therefore still say "no uncommitted work" about a worktree whose files were edited since without any of that. **Deleting never goes by the listing**: the index only saves measuring, and whether something may be deleted is decided afresh from the disk and from git at that moment.

**`guardiand` keeps the saved scan fresh in the background**, so the list is already there when the disk fills up. It starts `guardian disk refresh` as a separate low-priority process every **`[disk] background_scan_minutes`** (default **180**; **0** turns it off), and ahead of that when the disk reaches `warn` or `critical`, if the saved scan is more than an hour old. `[disk] enabled = false` turns it off along with the rest. It does not start one at `critical` load, starts one under `strained` load only when the disk is tight, stops a running one if load becomes critical, and never runs two at once. A background scan has two minutes; when that is not enough to measure everything (the first scan, or after a lot has changed), the next one follows after ten minutes instead of a whole interval and carries on, up to six times in a row.

**Deleting is a separate, confirmed step.** `disk clean` numbers what it can delete and asks which (`1 3 5`, `2-4`, or `old` for everything that comes back on its own and has gone untouched for 14+ days), then asks once more before removing anything. Each target is re-checked at that moment:

- a build or dependency folder is deleted only if git tracks nothing inside it;
- a worktree is removed with `git worktree remove`, never `--force`, and only if it has no uncommitted work — its branch stays in the repository;
- a worktree with uncommitted work is kept, unless you force it (below), but there is a fast way to delete it without losing anything: **`guardian disk save --delete <worktree>`** (in the menu bar, **Save & delete…**; in `disk clean`, the choices marked SAVED FIRST). It commits what is uncommitted to the worktree's branch, pushes it, asks the remote whether it has the commit, and only then removes the worktree. `--plan` shows what it would commit and push without changing anything.

  Where it pushes: to the remote your own `git push` would use (`pushRemote`, `remote.pushDefault`, then the one the branch follows, then `origin`). A branch that is **not on the remote yet** goes up under its own name. A branch that **is already there** is left exactly as it is, because it is usually a pull request, where a new commit runs CI and may be merged: the save goes beside it as `guardian-save/<branch>`. Work sitting on a shared branch (the remote's default branch, `main`, `develop`, `release/…`, `gh-pages`) or on a detached HEAD gets a new branch, `guardian-save/<folder>`. A branch's recorded upstream is never pushed to, since that is usually the branch it was started from.

  What it refuses: it never forces a push; never commits a file new to git (staged or not) that looks like credentials by name (`.env`, keys, `credentials.json`), any file whose contents hold a private key or a well-known token format, a dependency folder that is not ignored, a new file over 50 MB, or more than 2,000 new files; never commits into a merge or rebase under way; and stops if a commit would miss something (files hidden from git status, a nested repository, a submodule with changes). Your commit and push hooks run as usual, since that is where secret scanners live; `--no-verify` skips the commit hooks only. A save started from a plan you were shown refuses if a file to be committed has been added, removed or edited since. Files git ignores, such as a `.env`, are not saved by a commit and are named before you confirm. If a hook refuses or the push fails, the worktree is kept, and a commit already made stays on its branch;
- caches that have their own cleaner (`npm cache clean`, `brew cleanup`, `docker system prune`, …) are listed with that command and left for you to run, or to force;
- a worktree or virtual environment is kept if a folder git ignores inside it holds another git checkout (a worktree made from inside a worktree, a dependency cloned for editing), since removing it would delete that checkout and any unsaved work in it. Ignored folders are searched six levels down and kept if there is more below that; dependency folders such as `node_modules`, in a worktree or on their own, are searched at their top two levels, where a package cloned to be patched sits;
- nothing outside your home folder, nothing at its top level, and no symlink is deleted.

**Forcing it.** `guardian disk delete --force <path>` (in the menu bar, ticking the row) deletes what those rules keep: a worktree with unsaved work or a lock, temp files, and caches that have a cleaner of their own. It first says everything that would be lost, then asks. `guardian disk delete --plan <path>` says the same and deletes nothing. With `--yes` it needs the `--plan-id` that `--plan --json` gave, and it refuses if a worktree's unsaved or ignored files, or the top level of anything else, have changed since. Folders Guardian does not recognize, your repositories' main checkouts, build folders git tracks files in, your home folder and symlinks are refused even then. The exception is a clone left at the top of a temp folder: it is listed as temp files and can be deleted, after saying how much in it is uncommitted or on no remote. Docker's disk is deleted only while Docker Desktop is not running, and takes volumes with it; `docker system prune -a` keeps them.

### Rehearse dependency updates

[Install the optional dependency worker](scripts/patrol/README.md) to run paired browser checks on a spare Mac and open draft PRs with videos. The included recipes target Jacquard and the S10 console. Read the repository and access requirements before installation.

### Run a queue of checks

Use `guardian work batch checks.json` to preview independent test groups and their dependencies. Add `--run --out first` to run trusted checks under the Mac’s live resource budget. Guardian can split file lists, keep conflicting checks apart and use past durations to start long work earlier. [See the queue format and safety limits](docs/batch.md).

### Deferred work queue (`[queue]`)

Guardian cannot auto-submit prompts into Cursor (no API for that). It **can** persist a **local queue** so you remember what to run when the machine cools off:

- **Storage** uses `~/.guardian/agent_queue.jsonl` (mode **0600**). Treat it as sensitive because prompts may contain API keys. The CLI uses a sibling `.lock` file to coordinate simultaneous saves and pops. Leave the lock file in place.
- **CLI:** after `bash hooks/install-hooks.sh`, use **`~/.guardian/guardian-queue.sh`** (`add`, `list`, `peek`, `pop`, `count`). Example:  
  `~/.guardian/guardian-queue.sh add "Refactor foo" "Please refactor src/foo.rs …"`
- **Optional enqueue on block:** set **`[queue].enqueue_on_blocked_submit = true`** in **`config.toml`** and restart **`guardiand`**. When **`beforeSubmitPrompt`** blocks, the hook tries to extract prompt text from Cursor’s JSON (`prompt`, `promptText`, `text`, …) and append it to the queue. If Cursor does not send the text, nothing is stored (blocking still works).
- **Notifications:** **`bash scripts/install-queue-watch.sh`** installs a small LaunchAgent that polls **`state.json`** and shows a **macOS notification** when pressure returns to **`clear`** and the queue is non-empty (throttled to about once per 5 minutes). **Running these notes is manual** (paste into Composer).
- **Menu bar (Swift app):** build with **`cd app && swift build -c release`** — the extra shows **Queued jobs** from the same JSONL. Rows with a **`workspace_path`** (set when enqueueing from a blocked submit that included **`workspace_roots`**) open that folder in Cursor via **`open -a Cursor <path>`**. Jobs without a path still open the Cursor app.

### Keep this Mac busy (`guardian work`)

Queue jobs for Claude Code, and Guardian starts them one at a time while there is room and no agent is working:

```bash
guardian work add --in ~/code/shop "Fix the failing checkout test and explain the cause"
guardian work on       # asks first; nothing starts by itself until you do this
guardian work          # how busy today has been, what is running, what is waiting
guardian work log      # finished jobs, and the worktree each left its work in
```

- **When a job starts:** no agent has been at work and nobody has touched the keyboard, mouse or trackpad for `idle_minutes` (5), CPU has stayed under `idle_cpu_percent` (50), load is no higher than `start_at` (`strained`), and the Mac is on mains power. `strained` is the default because a Mac with little memory is hardly ever `clear`, even with nobody at it. After a job, the next one starts about a minute later if you are still away. Set `wait_until_away = false` to let jobs run beside you.
- **When there is nothing to do:** you get a notification that the Mac is free and no job is waiting, at most every six hours.
- **Where it works:** in a git worktree of its own, `.claude/worktrees/guardian-<id>` in the repository. The folder you have open is not touched. Guardian does not merge, push or delete that work.
- **What it may do:** edit files in its worktree, and run what your Claude settings, and the repository's own, already allow. Jobs can be queued only for folders you have told Claude Code you trust. Guardian passes no flag that skips permission checks, so a job that needs a command you have not allowed goes without it.
- **Automatic recovery.** Set `recovery_step_seconds = 60` under `[queue]` to add a minute of quiet time after an automatic job experiences critical pressure. A successful job without critical pressure removes one step. The delay is local to this Mac, resets on daemon restart, and never exceeds four steps of up to 300 seconds each. Zero (default) disables it. Inspect `work.recovery_seconds` in `state.json`. All existing launch, spending and battery checks still apply.
- **Limits:** `max_jobs_per_day` (10), `max_job_minutes` (60), `max_usd_per_job` (5), all in `[queue]`. Jobs use your Claude plan or API credit.
- **When it goes wrong:** a job that fails is marked and skipped (`guardian work list`, then `retry` or `remove`). If Claude Code is signed out, or two jobs in a row fail at once, Guardian pauses and tells you; `guardian work on` carries on. Load and battery are checked before a job starts, not during it.
- **Stopping:** `guardian work stop` ends the running job; `guardian work off` starts no more.

Guardian sees Claude Code, Codex and Cursor sessions through its hooks. An agent without them does not count as working, except through the CPU it uses. Only jobs added with `guardian work add` are ever run: notes from `guardian-queue.sh` and prompts saved by a gate stay notes.

### `.cursorignore` hygiene

Shipped patterns live in `hooks/cursorignore-checklist.json`. Per-repo exceptions: **`.guardian/cursorignore-allow`** (one glob per line, `#` comments). See `hooks/resources.md`.

### Configure

Edit `~/.guardian/config.toml` (see `scripts/install.sh` for a full default including `[prompt_gate]`, `[session_budget]`, `[disk]`, `[queue]`, `[cursorignore_policy]`).

**Edits to `config.toml` take effect within a few seconds; no restart.** `guardiand` re-reads the file once it has stopped changing and rewrites `~/.guardian/hook_policy.json` for the shell hooks.

A file that no longer parses is **not applied**: the settings already in force stay, and at startup the daemon falls back to the last version that parsed (`~/.guardian/config.last_good.toml`) rather than to built-in defaults. Misspelled settings and values that cannot work (an unknown mode word, thresholds the wrong way round) are reported instead of silently ignored. Problems appear in `state.json` → `config_problems`, in the next session's start message, and in:

```bash
~/.guardian/guardian config check     # exits non-zero if anything needs fixing
```

Optional memory **ratio** thresholds (inside `[thresholds]`):

```toml
strained_memory_available_ratio = 0.15
critical_memory_available_ratio = 0.08
```

### Verify

```bash
launchctl list com.guardian.guardiand
cat ~/.guardian/state.json | jq '{pressure, agents, disk, sampled_at}'   # sampled_at must be seconds old
cat ~/.guardian/hook_policy.json
cat ~/.cursor/hooks.json | jq '.hooks | keys'
cat ~/.claude/settings.json | jq '.hooks | keys'
cat ~/.codex/hooks.json | jq '.hooks | keys'
```

### Uninstall

```bash
bash scripts/uninstall.sh
rm -rf ~/.guardian/   # optional: config, state, session history
```

`uninstall.sh` stops the daemon, removes Guardian's entries from `~/.cursor/hooks.json`, `~/.claude/settings.json` and `~/.codex/hooks.json` (your other hooks and settings are kept; the previous file is saved as `*.guardian-uninstall.bak`), then deletes the hook scripts and Cursor slash commands. If a config cannot be edited safely it is left alone, along with its scripts, and the script says so.

---

## Development

```bash
cargo build
cargo test

docker compose -f tests/stress/docker-compose.test.yml run --rm guardian-test
docker compose -f tests/stress/docker-compose.test.yml run --rm guardian-e2e

# Mock hook I/O (no Docker)
bash demos/guardian-barriers-mock/run-demo.sh
```

Every pull request runs the same checks in GitHub Actions ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)): `cargo build --release` + `cargo test` on macOS (plus a syntax check and smoke run of the hook scripts under macOS's bash 3.2), and the containerized hook suite + agent-lifecycle e2e on Linux. `Cargo.lock` is committed and CI builds with `--locked`; run any `cargo` command after bumping the version so the lockfile follows.

---

## Pressure levels

| Level | CPU | Memory free | Swap used |
|---|---|---|---|
| `clear` | < 70% | > 2 GB | < 25% |
| `strained` | 70–90% | 1–2 GB | 25–50% |
| `critical` | > 90% | < 1 GB | > 50% |

Two kernel signals sit alongside those thresholds:

| Signal | Source | Effect |
|---|---|---|
| **Memory pressure** | `kern.memorystatus_vm_pressure_level` — what Activity Monitor's memory graph shows | `warn` → `strained`, `critical` → `critical` |
| **Thermal pressure** | `com.apple.system.thermalpressurelevel` (Apple Silicon; Intel uses `machdep.xcpm.thermal_pressure`) | `moderate` → `strained`, `heavy` or worse → `critical` |

**Corroborated criticals.** Swap % and CPU % are noisy on their own: macOS grows swap on demand, so "90% of the current swap file" is reached moments before the file is enlarged, and a compile pegs every core without endangering anything. By default they only reach `critical` when a second signal agrees — the kernel reports **critical** memory pressure (for swap), or the machine is also heating up (for CPU). Alone they count as `strained`. Low available RAM, kernel memory pressure, thermal pressure and a full process table never need corroboration. Where the corroborating signal is unavailable (`unknown`), the uncorroborated behavior applies. Thermal pressure is `unknown` only where it cannot be read or cannot be trusted — in practice, inside a virtual machine, where the notification reads 0 whether or not anything publishes it; on physical Macs 0 is taken as `nominal`.

Before 0.8 a kernel `warn` was enough to corroborate swap. On a small-RAM Mac the kernel reports `warn` and the swap file sits near full for most of the day, so the level flipped between `strained` and `critical` every time swap crossed the threshold. A nearly full swap file now reads as `strained` until the kernel itself says `critical` or available RAM falls under `critical_memory_gb`.

To let every threshold reach `critical` by itself:

```toml
[thresholds]
corroborate_critical = false
```

Process usage ratio can also escalate. Optional **available/total RAM** ratios in config add another signal.

**Hysteresis.** The level rises after `escalate_samples` consecutive higher samples and falls only after `deescalate_secs` of consecutively lower ones. Numeric thresholds also have an exit band: a level entered at a threshold is left only once the value has moved `exit_band` past it (with the defaults, `critical` entered below 1.0 GB available is left above 1.1 GB). A value hovering at a threshold therefore holds its level. The kernel memory-pressure and thermal levels are discrete and rely on the dwell time alone.

```toml
[hysteresis]
escalate_samples = 2
deescalate_secs = 30
exit_band = 0.10      # 0 disables the band
```

These are limited so that a typo cannot freeze the level: at most 30 samples to escalate, at most one hour to de-escalate, and `sample_interval_secs` between 1 and 30 (hooks ignore a `state.json` older than 30 seconds).

### How much time is spent at each level (`guardian stats`)

`guardiand` records the time spent at each published level per day in `~/.guardian/pressure_stats.json` (30 days kept). Print it with:

```bash
~/.guardian/guardian stats            # last 7 days
~/.guardian/guardian stats --days 30
```

`critical` is meant to be the exception. If it stays above about 5% of sampled time, or `changes` runs into the dozens per day, the thresholds do not fit the machine: read `pressure_reasons` to see which signal is responsible. Level changes in `guardiand.stderr.log` carry a local timestamp.

`state.json` → **`pressure_reasons`** lists what is driving the current level in plain words (`"swap 93% used"`, `"thermal pressure heavy"`); hooks append it to advisories, subagent denials and block messages as **`Why: …`**. While hysteresis is holding a level, the reasons shown are the ones that established that level.

### How well the computer is used (`guardian usage`)

```bash
~/.guardian/guardian usage            # last 7 days
~/.guardian/guardian usage --days 30
```

It puts every sampled second in one of three groups:

- **Past redline:** pressure was `critical`. CPU alone never counts. A build that runs every core flat out on a cool Mac is good use.
- **Idle:** pressure was `clear` and CPU use was under 10%. Change that with `idle_cpu_percent` in `[usage]`.
- **Useful:** everything else.

Then it says what to do: run fewer agents, or that there is room for more. Time when the Mac slept is left out. Days before version 0.20 have no usage figures.

### Send usage to S10 (`[s10]`)

Off by default. When it is on, `guardiand` sends one set of numbers a minute to your own [S10](s10/README.md) server, so you can see every computer in one place.

```toml
[s10]
enabled = true
url = "https://ingest.example.com"
machine = "studio"        # optional; the host name when left out
```

Put an S10 ingest key in `~/.guardian/s10_ingest_key`, readable only by you:

```bash
(umask 077 && cat > ~/.guardian/s10_ingest_key)   # paste the key, press Return, then Control-D
```

| Name in S10 | What it is |
|---|---|
| `guardian.cpu_percent` | average over the minute, with observed, idle and critical seconds |
| `guardian.memory_available_gb` | lowest in the minute |
| `guardian.swap_used_percent` | highest in the minute |
| `guardian.pressure_seconds` | seconds at each `level`: `clear`, `strained`, `critical` |

Each one carries the machine name, Guardian's version and the time. It never sends a process, folder, command, prompt or user name. A host name can hold your name, so set `machine` if you would rather not send it.

Open **Machines** in S10 and select the site that owns the key. Use a unique, non-personal alias per machine to keep their samples separate.

Sending never slows monitoring down. If S10 does not answer, Guardian keeps the last hour in memory, tries less and less often, and drops the oldest minute first.

### Watch the cloud bill (`guardian-cloud`)

Guardian can read your Azure bill and tell you, and your agents, before it grows. It is off until you set a ceiling:

```bash
~/.guardian/guardian-cloud budget 100   # monthly ceiling
~/.guardian/guardian-cloud collect      # read costs with your own `az login`
~/.guardian/guardian-cloud              # what is wrong, worst first
```

| When | What happens |
|---|---|
| A session starts | The bill is the first line. Over the ceiling, it names the worst findings and asks the agent to tell you |
| An agent runs `az`, `azd`, `terraform`, `tofu` or `pulumi` | Claude Code asks you first when the change costs $10 a month or more, has no known price, runs a sample image, or adds any cost while you are over the ceiling. Codex has no such question, so the command is refused and you run it yourself |
| An agent runs `gh pr create` | The agent gets the monthly price of the Bicep, Terraform and `az` changes on the branch, to put in the pull request. `guardian-cloud pr` shows the same |

It looks for sample images left in production, scheduled jobs that keep failing, apps that are always on with no requests in 7 days, extra live revisions, costs that rose by half in a week, and accounts with no budget alert.

What to know:

- It reads Azure and never changes it. The readings stay in `~/.guardian`, readable only by you, unless [`[s10]`](#send-usage-to-s10-s10) is set up. Then each daily reading also goes to your S10, whose console shows it above every screen.
- The monthly pace is the average of four recent whole days, because Azure takes a day or two to finish a day. A saving you made today shows later.
- Prices are list prices in a small table. Anything else says "price unknown" and asks. It never counts as zero.
- It guards commands that agents run. It does not see the Azure portal, a deploy that runs in CI, or Cursor's commands.

### Weekly report (`guardian-report`)

`guardian stats` answers "how loaded was the machine". The report answers the next question: what were the agents doing at the time, and what did Guardian do about it?

```bash
~/.guardian/guardian-report                                   # last 7 days, as text
~/.guardian/guardian-report --days 30
~/.guardian/guardian-report --html ~/Desktop/guardian-report.html   # one page you can open, print or send
~/.guardian/guardian-report --json                            # the numbers, for a script
```

It shows, for the days asked for:

- time at each pressure level per day, and whether `critical` stayed inside the 5% target;
- sessions, prompts, tool calls and subagents per agent (Cursor, Claude Code, Codex), and how much of each agent's work happened while the machine was at critical pressure;
- the folders with the most agent work;
- how many prompts Guardian held, how many subagent starts it refused, and how often it warned and let work proceed.

Each sentence under "What happened" is backed by a number in the tables; nothing is estimated.

**Laptop reliability** compares kernel panic and Jetsam memory event counts with the previous period through the same local time of day. Lower counts are encouraging under comparable workloads. A Jetsam report can mean one app exceeded its limit. It is an OOM proxy, and a kernel panic is only one kind of laptop crash. Missing or rotated reports can undercount either measure. The comparison cannot establish what Guardian prevented.

At startup and hourly, the daemon checks filenames in `/Library/Logs/DiagnosticReports` and its `Retired` folder. It keeps only the category and local timestamp for 60 calendar days in `pressure_stats.json`. The report merges those records with current filenames, counting each category once per second. It never opens diagnostic contents or sends this information to S10. In JSON, `incidents.change` is current minus previous. Check `diagnostics_available` for partial results. With no records and an unreadable directory, `incidents` is null.

The report reads three files in `~/.guardian`: `pressure_stats.json`, `sessions.db` (opened read-only) and `gate_events.jsonl`. The hooks append one line to `gate_events.jsonl` each time a gate holds, refuses or warns: the time, the agent, the kind of decision, the pressure and the reason. It never holds prompt text, a path or a tool input, and it is trimmed at about 500 KB. Decisions made before this version were not recorded, so the first report after an upgrade shows none.

The HTML page has no scripts and loads nothing from the network. Folders are shown by their last component only (`shop-api`, not `/Users/you/clients/acme/shop-api`), so the page can be shared; `--full-paths` shows the whole path. It needs `python3` (standard library only).

### Querying pressure (`state.json`)

The daemon writes the latest sample to **`~/.guardian/state.json`**. That file is the source of truth for “how much pressure am I under?” — the same metrics hooks inject into Cursor context.

**Quick check:**

```bash
cat ~/.guardian/state.json | jq '{
  pressure,
  cpu_percent,
  memory_available_gb,
  swap_used_percent,
  pressure_reasons,
  memory_pressure_level,
  thermal_state,
  disk,
  agents,
  sampled_at
}'
```

**Fields worth reading**

| Field | What it tells you |
|--------|-------------------|
| **`pressure`** | Overall label: `clear`, `strained`, or `critical` (see table above). |
| **`pressure_reasons`** | What is driving the level right now, e.g. `["macOS reports memory pressure", "swap 76% used"]`. Empty when `clear`. |
| **`memory_pressure_level`** | The kernel's verdict: `normal`, `warn`, `critical` (or `unknown`). |
| **`thermal_state`** | `nominal`, `fair` (moderate), `serious` (heavy), `critical`, or `unknown` (no trustworthy source — e.g. a virtual machine). |
| **`cpu_percent`** | Host CPU load (representative sample). |
| **`memory_available_gb`** / **`memory_total_gb`** | Free RAM vs total — tight free memory plus high swap usually means memory pressure. |
| **`swap_used_percent`** | High values (often **well above** the rough bands in the pressure table) mean the kernel is paging — treat memory as constrained even if CPU looks fine. |
| **`disk`** | Home volume: **`available_gb`**, **`used_percent`**, and **`level`** (`clear` / `warn` / `critical` from `[disk]` in `config.toml`). **Disk can hit `critical` while `pressure` is only `strained`** — free space still matters for builds, indexers, and swap files. |
| **`agents`** | Resident memory per coding agent, in MB: **`cursor_mb`**, **`claude_mb`** (desktop app + Claude Code CLI), **`codex_mb`**, and **`total_mb`**. Matched on executable path via `ps`; agents launched through a generic runtime (e.g. an npm install running as `node`) are not attributed. |
| **`cursor`** | Aggregate Cursor **`resident_memory_megabytes`** (processes running from `Cursor.app`), **`process_count`**, and related diagnostics. |
| **`docker`** | Running-container CPU and memory. Check `docker.available` before interpreting the numbers. A missing or expired reading differs from a successful count of zero. |
| **`memory_breakdown`** | Physical memory by use, in GB, as Activity Monitor splits it: **`app_gb`**, **`wired_gb`**, **`compressed_gb`**, **`cached_gb`** (given back on demand) and **`free_gb`**. For reading; the level is not computed from it. (0.12+) |
| **`swap`** | **`used_gb`** / **`total_gb`**, and **`in_mb_per_sec`** / **`out_mb_per_sec`**: how fast pages moved through swap since the previous sample. A full but idle swap is history; a busy one means the machine is paging now. (0.12+) |
| **`top_apps`** | The eight apps holding the most resident memory, largest first: **`name`**, **`memory_mb`**, **`cpu_percent`** (100 = one core) and **`processes`**. Helper processes are counted with the app bundle they run from, so the sums overstate memory the helpers share. (0.12+) |
| **`load_average`** / **`cpu_cores`** | The 1, 5 and 15 minute load averages, and the core count to read them against. (0.12+) |
| **`thresholds`** | The limits this sample was classified against, after any zeno relaxation: strained and critical values for CPU, memory and swap, and the disk warn and critical percentages. (0.12+) |
| **`sampled_at`** | Time of this sample (RFC3339). Shell hooks **fail-open** if the file is missing, **stale** (older than ~30 seconds), future-dated, or has no `sampled_at` at all: they assume `clear` so a stopped daemon does not block you forever. |

**The last hour (`history.json`)**

`state.json` holds only the latest sample. From 0.12, `guardiand` also keeps the last hour in **`~/.guardian/history.json`**, one point every ten seconds (`cpu_percent`, `memory_available_gb`, `swap_used_percent` averaged over the ten seconds, and the highest `pressure` published in them), saved about once a minute. The dashboard's History chart draws it; hooks do not read it.

**Plain-language read**

- **`clear`** — Headroom for parallel agents, Docker, and heavier terminal work.
- **`strained`** — Workable, but prefer **sequential** work, fewer parallel chats/subagents, and lighter Docker/indexing until numbers improve.
- **`critical`** — Strong signal to **avoid adding load**; prompt gates warn, and after `guardian blocking on` may block until you use **`proceed_once`**, **snooze**, or the machine recovers.

**Illustrative snapshot** (shape only; your machine will differ):

```json
{
  "pressure": "strained",
  "cpu_percent": 57.3,
  "memory_available_gb": 1.36,
  "swap_used_percent": 86.8,
  "disk": {
    "used_percent": 98.1,
    "level": "critical",
    "available_gb": 4.2
  },
  "cursor": {
    "resident_memory_megabytes": 2181,
    "process_count": 21
  }
}
```

In a case like this, the **headline** level is **strained** (between clear and critical), but **swap** is very high and **disk** is already **`critical`** — the limiting factor is often **disk space** (and memory pressure shows up in swap), not CPU percentage alone. See **`hooks/resources.md`** for cleanup ideas.

---

## Python and [Monty](https://github.com/pydantic/monty)

This repo includes small **Python** helpers under `hooks/` (stdlib only). We reference **[Monty](https://github.com/pydantic/monty)**—a **minimal Python interpreter in Rust** for **safe execution of LLM-generated code**—because it reduces attack surface versus unconstrained CPython in agent loops. Guardian hook scripts still run under **`python3`** on the host for Cursor; keep them small and auditable. See `.cursor/rules/monty-python.mdc`.

---

## Contributing

Pull requests to `main` (not direct pushes); bump **`Cargo.toml`** SemVer per [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Free for hobbyists and one-person businesses, including commercial use.
Businesses with two or more people need a paid enterprise license, even
if only one person uses the software. These terms apply to Jacquard,
Guardian and S10 individually and together. See the [license](LICENSE)
or [request a quote](https://jacquard.automate-ethically.com/licensing).

Earlier MIT releases retain their original terms.

See [resource-aware agent hooks](docs/resource-budget.md) for shared CPU, memory and storage limits, profile selection and rollback.

### Compare a claim in Jacquard

Use two **trusted** commits and a trusted command. Both checkouts run with your
account and environment. A worktree isolates files but provides no sandbox.
From the repository root, with Guardian and Jacquard installed, try a check
that fits your project. For example, with a Rust project:

```sh
report=$(mktemp)
guardian work compare --base origin/main --head HEAD \
  --claim 'Retrying an order reuses its payment key' \
  -- cargo test --locked retry_reuses_key > "$report" &&
jac evidence --base origin/main --head HEAD --comparison "$report"
```

Guardian resolves both commits before waiting up to an hour for the daemon
to report spare capacity, no active agent and the configured idle interval.
Use `--wait-seconds` to change the wait or `--now` to skip it once. The queue
can stay off. Each command gets a fresh detached worktree and ten minutes
(`--timeout-seconds` per run). Only the claim, commit IDs and exit outcomes
go into the local report. Check that the test exists on both revisions.
A zero exit status alone cannot establish why a result changed.

To also see past errors through changed files, set `S10_QUERY_URL` and
`S10_QUERY_KEY` for your site and add `--service YOUR_SERVICE` to
`jac evidence`. This uses S10’s `/v1/files/evidence` and matches paths locally.
Neither source signs a review or changes the gate.
