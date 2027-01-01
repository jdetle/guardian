# Working in Guardian

## Before heavy work

- If Guardian is installed, check `guardian budget` before a large build or multi-agent run. For a disk warning, inspect `guardian disk --cached --top 10`. A saved scan may be old. Use a fresh scan only when needed to make a cleanup decision.
- Start with the affected package or test. Under pressure, serialize heavy work and use one worker where supported, for example `cargo test -j 1` or `swift test -j 1`. Preserve the user's blocking and snooze settings.
- Reuse a compatible build in the same checkout. Reuse the package manager's normal download cache across worktrees. Avoid copying dependency trees or creating a literal `~/` folder inside a checkout. Use an absolute path when overriding a cache location.
- For one-off Rust validation in a disposable worktree, prefer command-scoped `CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0` when debug symbols are unnecessary. Keep the normal build cache for active development.

## Disposable output

- For one-off noninteractive checks, use `guardian disk scratch -- sh -ec 'git diff --stat > "$GUARDIAN_SCRATCH/stat.txt"; cat "$GUARDIAN_SCRATCH/stat.txt"'` as a pattern. Expand the variable inside the child shell. Guardian queue jobs already receive a private `GUARDIAN_SCRATCH` when available.
- Use that folder only for intermediates whose last consumer finishes inside the command or job. Keep source, reports, previews, databases and reusable caches outside. A successful run cleans its private folder. A failed run or a `.keep` file preserves it for review. Never redirect global caches or all temporary files there.

## Before handing off

- Put temporary output in a fresh task-specific directory. Track what you created. Stop your own temporary processes and remove only disposable output you created once its last consumer finishes. Keep deliverables, requested running previews and files needed for follow-up work. A turn ending does not imply a workflow is finished.
- For a disposable build directory created entirely by this task, check its resolved path and confirm no other job uses it before running a scoped tool cleaner. Never run a blanket clean on a shared target directory. Preserve source, edits, untracked and ignored work, local databases, Docker volumes, credentials and other sessions' worktrees.
- Keep reusable downloads, toolchains, browser binaries and active build caches by default. A cache's age alone does not establish disuse. Compare estimated **freed** bytes with apparent size because clones and hard links can share storage.
- For broader cleanup, use `guardian disk delete --plan <path>` to inspect the impact. A listing or a rebuildable label is not authorization to delete. Follow the user's cleanup scope and leave uncertain items for review. Never force a deletion as routine housekeeping.
- If disk use was significant, verify free space with `df -h .` and report any large outputs left intentionally.
