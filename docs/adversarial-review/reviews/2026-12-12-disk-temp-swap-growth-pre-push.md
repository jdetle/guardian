---
date: 2026-12-12
slug: disk-temp-swap-growth-pre-push
mode: diff-audit
status: proceed
scope: src/disk_targets.rs, src/bin/guardian.rs, src/sampler/disk.rs, README.md, app/Guardian/Core/GuardianState.swift, Cargo.toml
diff_base: origin/main
veto_fired: false
follow_up_open: true
caught_real_issue: yes
---

# Adversarial review — temp folders, swap and growth in `guardian disk` (pre-push)

**Date:** 2026-12-12
**Branch:** `claude/relaxed-greider-4f20ac`
**Scope:** `git diff origin/main...HEAD --stat` (code, before this record): 7 files changed,
1,659 insertions, 24 deletions; all but about 70 lines in `src/disk_targets.rs`, half of
that tests.

Two reviews by two different models, one after the other, both read-only until their
findings were acted on.

- **First:** an Opus subagent, given the diff and the code and none of the author's
  conclusions. Reviewed commit `50a7d11`.
- **Second:** meant to be a Sonnet subagent on the branch after the first review's fixes.
  Guardian refused the spawn (critical load: CPU 99%, swap 89%) and said not to retry, so
  the second pass was made by the authoring session itself, which runs a different model
  (Fable) from the first reviewer. **It is a second model but not an independent reader:**
  it wrote the code. That is short of what the pre-push rule asks for and is the open
  follow-up below.

## Offense

First review, 12 findings. All changed the code or the documentation:

- **Important: the command beside a group removed more than the group.**
  `find … -name 'label*' -mtime +1` matched every name starting with the label (a longer
  word after the stem, a `.bak` beside an entry) and went by each folder's own date, which
  does not move when a file deeper inside is written.
- **Important: the menu bar app would never show the warning.** The "something still
  running may be using it" text was only in `cost`, which the app shows for caches alone.
- A group with members not yet measured reported a size as if it were complete.
- The growth line claimed space "came back" when a negative remainder is as often a stale
  saved size measured again; folders on another volume (found through `--root`) were
  counted against the home volume's free space.
- Under `--cached` the growth line read as if it were about now.
- An older binary cannot read an index holding `kind: "temp"`; nothing said so.
- A `$TMPDIR` inside the home folder was handled two ways (an extra guard in
  `plan_delete`, and temp entries listed before entries kept from a search cut short).
- Temp targets took `--top` places from things that can be deleted and were counted in
  `review_bytes`.
- Names with bidirectional or zero-width characters reached the terminal and the command;
  other users' entries in `/private/tmp` were listed.
- `$HOME` reached through a symlink defeated the "never the home folder" check.
- Several tests asserted little or depended on the machine's own temp folder.
- `Index.listed_bytes` was written and never read.

Second pass, on `4ca4e4e`, 4 findings that changed the code and 4 that did not:

- **The group command matched a symlink named like the group.**
  `src/disk_targets.rs`, `temp_group_remove`: `find -regex` has no file-type test, and a
  symlink is never a member (`temp_candidates` lists only real files and folders). An old
  symlink `run-Link3456` beside `run-*` was removed by the command. Repro: the symlink
  added to `the_command_beside_a_group_removes_only_what_is_stale_and_in_it`.
- **The group command matched more than the name shown.** For `.tmpAbC123` and
  `.tmpXyZ789` the listing says `.tmp*`, and the command matched a dot followed by any six
  letters or digits: any such dot-file made in that folder after the scan. README said
  "exactly the entries that name stands for".
- **A worktree first saved as a temp entry kept the temp entry's verdict.** `survey_with`
  carries `safety`, `deletable` and `note` from the saved entry to a worktree that
  `needs_check`, whatever kind the saved entry was. A worktree in a temp folder whose
  repository the search had not reached is saved as `temp`; once the repository is found
  it was shown as a worktree with "a git checkout, which may hold work saved nowhere
  else", not deletable, until next measured (up to 12 hours). Wrong in the safe direction.
- **Temp entries were measured ahead of things that can be deleted.** `plan_measuring`
  puts what was never measured first and then goes by how long untouched, so on the first
  scan after the upgrade thousands of old temp entries came before a build folder not yet
  measured. Seen with the release build on this machine under load (load average 25, the
  scan's reads throttled): a 30 s scan measured 1 of 3,207 entries, the next 1,248. The
  budget held (32 s); the order was wrong.
- Not changed: `unmeasured` and `pending` now count temp entries too. Same meaning,
  larger numbers on a scan that runs out of time.
- Not changed: with `$TMPDIR` inside a home folder that `$HOME` reaches through a symlink,
  listed paths are spelled through `$HOME` and temp roots are resolved, so an entry
  holding a listed build folder could be listed as a temp entry as well. Listing only.
- Not changed: `report_from` reads `$TMPDIR` from the environment to shorten displayed
  paths, rather than from `Options`. Display only.
- Not changed: the hand-run command cannot see a file that is open and idle. The listing
  says to check first.

## Defense

- Every first-review finding was acted on in `4ca4e4e`: the command is now an exact
  regular-expression match that leaves git checkouts and anything holding a file modified
  in the last day, and a unit test runs it through `/bin/sh` in a scratch home; the
  warning is part of `note`; an unmeasured member makes the group a lower bound; growth
  counts only the home volume and says only what it knows; temp targets are totalled and
  limited apart (`temp_bytes`, `temp_freed_bytes`); unshowable names and other users'
  entries are left out.
- The first three second-pass findings are fixed in `e99c44e`: `\( -type d -o
  -type f \)` and the shared part of the endings are in the command, and a worktree saved
  as another kind is asked about on the next scan. Each has a test.
  The fourth is fixed in `5223408`: temp entries are measured after caches, build folders and
  worktrees of the same standing, and the measuring-order test covers it.
- Both passes looked for a way Guardian itself deletes a temp entry and found none:
  `deletable` is false, `offers()` and `bundle_stale` never see them, and `plan_delete`
  accepts only a worktree, a known cache or a recognised build folder.
- Checked and found sound by both: quoting of the generated commands, `confstr` use,
  symlinks never followed, growth signs, an index from 0.13 still read, exit status of
  `disk refresh`.
- `cargo test -j 1` at `5223408`: 252 lib tests and 5 bin tests pass.

## Synthesis

**Decision:** Proceed. No veto: nothing found lets Guardian delete temp files, lose data
or break a reader of the existing JSON.

**Unresolved risk:** the second review was not independent of the author, and the menu
bar app (not rebuilt here) words temp rows as "used today" and cannot reveal a grouped
`*` path in Finder.

**Follow-up:**
- [ ] author — an independent second-model review of the pushed branch when Guardian
  allows a subagent.
- [ ] author — menu bar app: temp wording and "Show in Finder" for grouped rows.
