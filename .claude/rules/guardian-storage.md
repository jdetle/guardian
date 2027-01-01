# Guardian storage

Read the repository root `AGENTS.md` for the shared storage workflow before heavy work and at handoff. Reuse shared caches and remove only your own disposable artifacts after their last use. Guardian's Stop and SessionEnd hooks release reservations but do not clean the checkout.
