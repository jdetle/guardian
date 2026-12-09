/* The worked example from the /dd skill (examples.md): a user-onboarding
   decomposition with one multi-parent Consequence node — exercises layering,
   converging ribbons, and every SMART field. Used by the /dag empty state and
   the e2e spec; deterministic by construction. */

export const DD_SAMPLE = `{
  "schema_version": "1.0.0",
  "root_id": "n0",
  "tier": "Overloaded",
  "nodes": [
    {
      "id": "n0",
      "kind": "Cognition",
      "label": "Plan user onboarding implementation across DB, API, tests, and CI",
      "parents": [],
      "smart": {
        "specific": "Agent: planner; scope: services/rust-api",
        "measurable": "Produces a DAG with ≥5 leaf nodes, each assigned to one concern",
        "achievable": "Fits in one planning context window (~2K tokens)",
        "relevant": "Root of the onboarding feature chain",
        "time_bound": "< 30s wall clock",
        "grounded": "fact: user prompt contains 7 imperative verbs",
        "falsifiable": "Fails if any leaf references more than one service"
      },
      "failure_modes": ["scope_creep"]
    },
    {
      "id": "n1",
      "kind": "Action",
      "label": "Create SQL migration adding users table",
      "parents": ["n0"],
      "smart": {
        "specific": "Agent: db-agent; tool: write file services/rust-api/migrations/YYYYMMDD_users.sql",
        "measurable": "Migration file is valid SQL, passes sqlx prepare --check",
        "achievable": "Single file < 20 lines",
        "relevant": "Parent: n0",
        "time_bound": "< 10s",
        "grounded": "parent:n0",
        "falsifiable": "sqlx prepare --check exits non-zero"
      },
      "failure_modes": ["schema_drift"]
    },
    {
      "id": "n2",
      "kind": "Action",
      "label": "Write User Rust struct and sqlx CRUD queries",
      "parents": ["n1"],
      "smart": {
        "specific": "Agent: rust-agent; file: services/rust-api/src/models/user.rs",
        "measurable": "cargo check exits 0; struct derives Debug, Serialize, sqlx::FromRow",
        "achievable": "< 80 lines",
        "relevant": "Parent: n1 (depends on schema being defined)",
        "time_bound": "< 20s",
        "grounded": "parent:n1",
        "falsifiable": "cargo check non-zero exit"
      },
      "failure_modes": ["type_mismatch"]
    },
    {
      "id": "n3",
      "kind": "Action",
      "label": "Implement POST /auth/register with email validation and argon2 hashing",
      "parents": ["n2"],
      "smart": {
        "specific": "Agent: api-agent; file: services/rust-api/src/routes/auth.rs",
        "measurable": "Returns 201 on valid input, 400 on invalid email, 409 on duplicate",
        "achievable": "< 120 lines",
        "relevant": "Parent: n2 (depends on User model)",
        "time_bound": "< 30s",
        "grounded": "parent:n2",
        "falsifiable": "Any of 201/400/409 test cases fails"
      },
      "failure_modes": ["missing_constraint", "injection_risk"]
    },
    {
      "id": "n4",
      "kind": "Validation",
      "label": "Write unit tests for email validation logic",
      "parents": ["n3"],
      "smart": {
        "specific": "Agent: test-agent; module: services/rust-api/src/routes/auth.rs #[cfg(test)]",
        "measurable": "cargo test auth -- --test-threads 1 exits 0; coverage ≥ 5 cases",
        "achievable": "< 40 lines",
        "relevant": "Parent: n3",
        "time_bound": "< 15s",
        "grounded": "parent:n3",
        "falsifiable": "cargo test exits non-zero or < 5 test cases"
      },
      "failure_modes": ["under_coverage"]
    },
    {
      "id": "n5",
      "kind": "Validation",
      "label": "Write integration tests against testcontainers postgres",
      "parents": ["n3"],
      "smart": {
        "specific": "Agent: test-agent; file: services/rust-api/tests/auth_test.rs; uses testcontainers crate",
        "measurable": "cargo test --test auth_test exits 0",
        "achievable": "< 80 lines",
        "relevant": "Parent: n3",
        "time_bound": "< 60s including container startup",
        "grounded": "parent:n3",
        "falsifiable": "cargo test exits non-zero"
      },
      "failure_modes": ["flaky_container"]
    },
    {
      "id": "n6",
      "kind": "Action",
      "label": "Add /auth/register to OpenAPI spec",
      "parents": ["n3"],
      "smart": {
        "specific": "Agent: docs-agent; file: docs/openapi.yaml",
        "measurable": "swagger-cli validate docs/openapi.yaml exits 0",
        "achievable": "< 30 lines YAML",
        "relevant": "Parent: n3",
        "time_bound": "< 10s",
        "grounded": "parent:n3",
        "falsifiable": "swagger-cli validate exits non-zero"
      },
      "failure_modes": ["schema_mismatch"]
    },
    {
      "id": "n7",
      "kind": "Consequence",
      "label": "CI pipeline passes all checks",
      "parents": ["n4", "n5", "n6"],
      "smart": {
        "specific": "Observed in: GitHub Actions workflow rust.yml",
        "measurable": "All jobs green: clippy, test, fmt, openapi-validate",
        "achievable": "Depends on n4, n5, n6 all passing",
        "relevant": "Root consequence of the onboarding chain",
        "time_bound": "< 5 min CI wall clock",
        "grounded": "parent:n4,n5,n6",
        "falsifiable": "Any job exits non-zero"
      },
      "failure_modes": ["environment_drift"]
    }
  ],
  "stall_count": 0,
  "trace_id": "dd-example-001"
}`;
