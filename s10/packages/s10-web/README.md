# @jdetle/s10-web

Private packages **`@jdetle/s10-schema`** and **`@jdetle/s10-web`** are published to **GitHub Packages** from this monorepo (`@jdetle/s10-web` depends on the schema package). Current line: **`2.0.0-alpha.0`**.

## Why `@jdetle/s10-web` and not `@s10/web`?

GitHub Packages requires the npm scope to match the GitHub owner (`jdetle` for `github.com/jdetle/platform`). Keep the **import** as `@s10/web` using an npm alias (below).

## Publish (maintainers)

- Tag-driven or manual workflow: `.github/workflows/publish-s10-web.yml` (publishes schema, then web)
- Requires `GITHUB_TOKEN` with `packages: write` (default in Actions for this repo).

```bash
# from repo root (Bun workspace)
bun install
bun --cwd packages/s10-schema run build
bun --cwd packages/s10-web run build
# bump versions in packages/s10-schema and packages/s10-web if needed, then:
git tag s10-web-v2.0.0-alpha.1
git push origin s10-web-v2.0.0-alpha.1
```

## Install in `agentic-dds` / `rust-blog` (or any consumer)

**1. Registry** — add `.npmrc` next to the app `package.json`:

```ini
@jdetle:registry=https://npm.pkg.github.com
//npm.pkg.github.com/:_authToken=${NODE_AUTH_TOKEN}
```

**2. Auth**

- **Local:** `export NODE_AUTH_TOKEN=<PAT>` where the PAT has `read:packages` (and `repo` if the package repo is private).
- **GitHub Actions (other repos):** create a fine-grained or classic PAT with `read:packages`, store as e.g. `NODE_AUTH_TOKEN` or `GPR_READ_TOKEN`, and pass it to the setup step:

```yaml
- uses: actions/setup-node@v4
  with:
    node-version: '20'
    registry-url: https://npm.pkg.github.com
    scope: '@jdetle'
  env:
    NODE_AUTH_TOKEN: ${{ secrets.READ_PACKAGES_TOKEN }}
```

(`GITHUB_TOKEN` from a *different* repo does not read another repo’s packages; use a PAT.)

**3. Dependency** — keep the public-like name `@s10/web` via alias:

```json
{
  "dependencies": {
    "@s10/web": "npm:@jdetle/s10-web@2.0.0-alpha.0"
  }
}
```

Imports:

```ts
import { createS10 } from "@s10/web";
```

## Bun

Configure the same `.npmrc` as for npm (`@jdetle` registry + auth token env). Bun reads `.npmrc` and installs aliases the same way:

```bash
export NODE_AUTH_TOKEN=…   # PAT with read:packages
bun install
```

## Alternative: npmjs private org

If you later buy an npm org that owns the `@s10` scope, change `publishConfig.registry` and `name` to `@s10/web` and drop the alias.
