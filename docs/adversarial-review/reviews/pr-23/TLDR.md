# PR #23 review log

- [2026-12-08 s10-sibling-import](./2026-12-08-s10-sibling-import.md)
  - decision: proceed after fixups; production FQDN + personal email leak into a public repo; old OpenAPI spec was wrong (rewritten as two specs, 41 ops, lint-clean + drift check); console has no CI
  - risk: console (largest surface) merges without any CI
  - followup: [x] author — scrubbed uptime.yaml FQDNs + mock email, completed 2026-12-08
  - followup: [ ] author — add s10-console CI + openapi route check
