---
date: 2026-12-12
slug: app-temp-rows-pre-push
mode: diff-audit
status: proceed
scope: app/Guardian/Core/GuardianState.swift, app/Guardian/App/MenuBarView.swift, Cargo.toml, Cargo.lock
diff_base: claude/relaxed-greider-4f20ac (e4fffbe)
veto_fired: false
follow_up_open: true
caught_real_issue: no
---

# Adversarial review — temp rows in the menu bar app (pre-push)

**Date:** 2026-12-12
**Branch:** `claude/nostalgic-babbage-8bb355`, on top of `claude/relaxed-greider-4f20ac`
**Scope:** `git diff e4fffbe..HEAD` without this record: two Swift files (about 50 lines)
and the version, 0.14.0 to 0.14.1.

The change words a temp row's age by modification time, shows no age for a row standing
for several entries, opens the containing folder from "Show in Finder" on such a row,
gives a temp row's note six lines instead of two, and decodes `entry_count`,
`newest_modified` and `oldest_modified`.

Two reviews by two models that did not write the code, one after the other, both
read-only, each given the diff and the code and none of the author's conclusions.

- **First:** an Opus subagent, on commit `668ea43`.
- **Second:** a Sonnet subagent, on `668ea43` plus the fixes from the first (`f2819c6`).

## Offense

Neither found anything important. Both traced every route to delete or save in the app
(`picked`, `singles`, `unsaved`, bundle paths, `isOldAndSafe`) and found each still needs
`deletable` or `saveable`, which the CLI never sets on a temp target; a temp row reaches
only the copy-only row. Both found the Swift text equal to `Target::age_text` and
`Target::describe`, and the decoding unable to throw.

First review, one minor finding and four nits:

- **Minor: no line limit at all on a temp row's note.** A grouped row with git checkouts
  ran to about ten lines in a list 214 points high.
- Nit: the `ageDays` comment spoke only of projects and worktrees.
- Nit: the grouped row's Finder tooltip read "in in".
- Nit: an `entry_count` of 0 would select the literal `…*` path.
- Nit: `newestModified` and `oldestModified` are decoded and not read.

Second review, five nits:

- `NSWorkspace.open` on a folder goes to whichever app handles folders, which need not
  be Finder.
- The comment's "six lines reach 'so check first'" is a measurement, not something the
  code enforces.
- Rows now differ in height (harmless in a scrolling list).
- The "Needs a command" label does not say temp rows are leftovers something may own; the
  row's note does.
- A missing `entry_count` counts as one entry (cannot occur: a CLI that writes
  `kind: "temp"` always writes the count).

## Defense

- Line limit: capped at six. Measured with the caption2 font at 160, 175 and 190 points
  (the row's text column is in that range): six lines show the note through "so check
  first" for one entry, one checkout, a group, and a group with checkouts; the whole note
  takes four to eleven. The tooltip has the whole note.
- Comment and tooltip: fixed.
- `entry_count` of 0: not acted on. The CLI lists a temp target only for one entry or
  more, and guessing from a trailing `*` would misread a real file with that name.
- The two dates: kept. They are part of the JSON the model mirrors and cost nothing.
- Finder: the grouped row now uses `selectFile(nil, inFileViewerRootedAtPath:)`, which
  always goes to Finder.
- Section label: not changed; the note on each row carries the warning.

## Synthesis

Proceed. No veto, nothing important, and no way found for the app to delete, tick or save
a temp target.

What was not done:

- **Not seen in the panel.** The app was built (`swift build -j 1`) but the menu bar
  panel was not opened on it. Against the installed 0.14.0 CLI, the saved listing
  (`guardian disk --cached --json`: six temp targets, four of them groups) was decoded
  with `GuardianState.swift`: each detail line equals what the CLI prints for the same
  target, none is deletable, saveable or in a bundle, each group's folder exists while
  its `path` does not, and the Finder call the button makes opened `/private/tmp`. The
  six-line figure comes from measuring the text, not from the panel itself.
- **No unit tests.** The app package has no test target. The age text, the Finder path
  and the decoding were checked with a throwaway program compiled against
  `GuardianState.swift` (29 checks, all passing); it is not in the repository.

Follow-up: [ ] author — with this build of the app installed, open the menu bar disk
list and look at a grouped temp row: the note's height, and the folder button.
