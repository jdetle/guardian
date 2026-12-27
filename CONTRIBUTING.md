# Contributing to Guardian

## Branching and pull requests

- **Open a pull request** against `main` for substantive changes. Avoid pushing directly to `main`.
- Use a dedicated branch; prefer `git worktree` (see project agent rules) so the default branch stays clean.

## Versioning (SemVer)

The crate version in **`Cargo.toml`** tracks releases of **`guardiand`** and the **`guardian`** CLI.

- **PATCH** — bugfixes, documentation, tests, CI, or safe refactors with no user-visible contract change.
- **MINOR** — new features or additive behavior that remain backward compatible.
- **MAJOR** — breaking changes to CLI, daemon behavior, or configuration that users rely on.

**Bump the version in `Cargo.toml` on each PR** that is not purely trivial, so `main` always reflects a coherent next release.

## Reviews and checks

- Before push: multi-model adversarial review (see `.cursor/rules/pre-push-adversarial-review.mdc`).
- CI (`.github/workflows/ci.yml`) must be green: Rust build + unit tests on macOS, containerized hook suite + e2e on Linux. After bumping the version, run a `cargo` command so the committed `Cargo.lock` follows (CI uses `--locked`).
- If the change touches install scripts, plists, or shipped Rust binaries: run the install smoke test (see `.cursor/rules/pr-install-smoke-test.mdc`).

## Reproducing queue and delivery failures

Run these checks from the repository root. Guardian uses synthetic pressure
inside Docker. The S10 Node SDK tests use a mock transport. Neither needs
production credentials.

```sh
docker compose -f tests/stress/docker-compose.test.yml run --rm --build guardian-test
(
  cd s10 &&
  bun install --frozen-lockfile --filter '@jdetle/s10-node' --filter '@jdetle/s10-schema' &&
  cd packages/s10-node &&
  bun run test && bun run typecheck
)
```

- **Guardian** mixes 24 saves with 24 pops across six workers. Every new ID
  must survive because the queue starts with 24 older jobs. The hook check
  matches the ID shown to the developer with the saved prompt and workspace.
- **S10** stalls the first response while 1,025 events arrive. With batches of
  16, expect 65 ordered requests, one at a time, with no missing or repeated
  names. A separate 503 test verifies that one failed request stops the burst
  and a manual flush drains all 101 events after recovery.

## License

By contributing, you agree your contributions are licensed under the same terms as the project (see [LICENSE](LICENSE)).
