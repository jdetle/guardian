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

## Growth tracking: campaigns, experiments and business vitals

Everything below is opt-in at the call site and adds no network requests of its own.

### Tag production, and count anonymous visitors

```ts
const s10 = createS10({
  ingestUrl, key,
  environment: "production",   // S10's prod-error feed only lists errors tagged prod/production
  release: process.env.NEXT_PUBLIC_APP_VERSION,
  anonymousDistinctId: true,   // funnels, retention and stickiness skip events with no distinct_id
  autoEngagement: true,        // page.engaged: visible time + scroll depth per page
});
```

### Campaign attribution

Tag every link you post: `?utm_source=instagram&utm_medium=paid_social&utm_campaign=launch&utm_content=reel_a`.
Use `utm_content` for the creative; that is the thing you are testing.

The SDK records the first and the latest campaign touch per browser (from `utm_*`, an ad click id such as `fbclid`/`ttclid`/`gclid`, or an external referrer). For 30 days (`attributionWindowDays`) every event's `context.utm_*` carries the latest touch, not only the landing page view. A direct or same-site visit never overwrites a campaign.

`s10.attribution()` returns `{ first, last }`. Store it with the account at signup and pass it to `@jdetle/s10-node` when a payment arrives, so revenue is credited to the campaign.

### Business vitals

```ts
s10.vital("lead.captured", { label: "waitlist" });
s10.vital("signup.completed");
s10.vital("activation.reached", { label: "first_route_planned" });
s10.vital("checkout.started", { plan: "pro", value: 19, currency: "USD" });
```

| Stage | Vitals |
|---|---|
| Acquisition | `cta.clicked`, `lead.captured` |
| Activation | `signup.started`, `signup.completed`, `activation.reached` |
| Revenue | `checkout.started`, `trial.started`, `subscription.started`, `subscription.changed`, `subscription.cancelled`, `payment.succeeded`, `payment.failed`, `refund.issued` |
| Retention | `feature.used`, `feedback.submitted` |
| Referral | `invite.sent`, `invite.accepted`, `share.clicked` |

Each vital carries the same attributes every time: `stage`, `label`, `plan`, `currency`, `experiments`, first touch (`ft_source`, `ft_medium`, `ft_campaign`), last touch (`lt_source`, `lt_medium`, `lt_campaign`, `lt_content`), `landing_path`, `click_id_type`, `click_id`. `value`, `mrr`, `quantity` and `score` are measurements. The key set is fixed on purpose: ingest rejects an event name after 500 distinct attribute-key combinations, so do not add optional attributes to a vital. Send a separate `event()` instead.

Record money on the server (`@jdetle/s10-node`, from the payment webhook). A browser can be closed or blocked before it reports.

Without code, mark an element and its clicks are reported:

```html
<a href="/start" data-s10-event="cta.clicked" data-s10-label="hero">Plan a tour</a>
```

With `mirror` configured, vitals reach Meta and GA4 under the standard event each optimizes on (`Lead`, `CompleteRegistration`, `InitiateCheckout`, `StartTrial`, `Subscribe`, `Purchase`; `generate_lead`, `sign_up`, `begin_checkout`, `purchase`), with the s10 `signal_id` as the dedup id. Only value, currency, label and plan are shared.

### Consent

Mirrors fire unless consent is explicitly `false`. If you need opt-in, create the client with `consent: { analytics: false, marketing: false }` and call `s10.setConsent({ marketing: true })` from your banner. Without marketing consent the Meta mirror is skipped and `click_id` is sent empty.

### Experiments

```ts
const variant = s10.experiment("hero_copy", ["control", "benefit"]);   // or { control: 9, test: 1 }
```

- The same visitor always gets the same variant; assignment is a hash of the experiment key and the anonymous id, with no network call.
- One `experiment.exposure` event (`experiment`, `variant`, `forced`) is recorded per session. Call `experiment()` where the variant is shown, not at startup.
- Every later vital carries `experiments`, e.g. `hero_copy=benefit`, including on pages that never call `experiment()`.
- An ad can link to its matching page with `?s10_exp=hero_copy:benefit`. That visit is pinned for the session and its exposure has `forced: true`; leave forced exposures out when you compare variants, because they were not randomized.
- Keys and variant names are `[A-Za-z0-9_]`, at most 64 characters. Changing variants or weights reassigns visitors: start a new key instead.
- If the browser blocks storage, the anonymous id changes on every page load and so can the variant.

**Server-rendered React:** do not branch the first render on `experiment()`. It reads browser storage, so the client's first render would differ from the server's HTML and React would discard it. Either assign on the server (`@jdetle/s10-node` `experiment()` with an id from a first-party cookie, and pass the same id here as `anonymousId`), or render every variant and show one with CSS driven by an attribute an inline script sets before first paint.

### Delivery

A batch that fails with a network error, 408, 429 or 5xx is sent again on the next flush, up to `maxRetries` (default 3). Ingest ignores a `signal_id` it already has, so a retry cannot double-count. A 4xx batch is dropped.

### What S10 cannot answer from this data yet

The events are stored and can be read with `query_signals` and `aggregate_signals`. The query API has no experiment report: funnels take step names only, with no split by `experiments` or `utm_campaign`, and do not join a visitor's anonymous id to their user id after sign-in. Conversion rate per variant needs that query work.

## Usage patterns without content

```ts
createS10({ ingestUrl, key, autoCapture: true, autoEngagement: true });
```

| Event | Attributes | Tells you |
|---|---|---|
| `ui.click` | `selector`, `tag` | Which controls get used, and which never do |
| `ui.rage_click` | `selector`, `tag` | Where something looks clickable or is not responding |
| `form.submitted` | `form`, `fields_touched` | Which forms get finished |
| `form.abandoned` | `form`, `last_field`, `fields_touched` | Which field people give up at |
| `page.engaged` | `engaged_ms`, `scroll_pct` (measurements) | Whether a page is read |

Only selectors and field names are sent: no text, no values. Runs of three or more digits in a selector, form or field name become `N`, so an id like `booking-48213` does not travel with each click. Name a form with `data-s10-form="signup"`. These events are not mirrored to ad platforms.

## Session replay

Replay is a separate entry point, and rrweb is downloaded only for sessions that are recorded.

```ts
import { startReplay } from "@jdetle/s10-web/replay";

const replay = await startReplay(s10, {
  sampleRate: 0.25,
  excludePaths: ["/oauth", "/account/security"],
  scrubUrl: (u) => u.replace(/\/invite\/[^/]+/, "/invite/[token]"),
});
```

What a recording contains by default:

- Every text node replaced character for character with `*`. Layout and length survive; content does not.
- Every input, textarea and select value masked.
- Images, video, audio, canvas, iframes and embeds replaced by blank boxes.
- `title`, `alt`, `aria-label`, `placeholder` and similar attributes masked.
- Link and form targets without their query string or fragment, then passed through `scrubUrl`.
- Nothing from pages matching `excludePaths`. Recording pauses there and stays paused until the next page load, or until you call `replay.resume()`.

A single-page app should call `resume()` once the next screen has rendered, not when the address changes: the old screen can still be up. It returns `false` if there is nothing to resume or the address is still excluded. A router can also render a screen before it changes the address, so mark sensitive content `data-s10-block` as well.

Masking happens in the browser before anything is sent. Ingest does not scrub replay chunks.

- `data-s10-unmask` on an element shows it and its descendants as written. Use it for your own interface copy (navigation, headings, button labels), never for anything a user entered or that names a person.
- `data-s10-block` leaves an element out entirely. Put it on anything sensitive as a second guard alongside `excludePaths`.
- What is still visible: page structure, CSS class names, element ids, `data-*` attribute values, text generated by CSS `content`, the path of each URL, and pointer and scroll movement. Keep personal data out of ids, classes and `data-*` attributes.

A recording stops after 30 minutes or 20 MB of events (`maxDurationMs`, `maxBytes`). Sampling is decided once per session. `startReplay` does not ask for consent: call it when your privacy policy allows.

Chunks are stored as `kind=raw`, `name="replay.chunk"` with `attributes.replay_id` and `attributes.seq`; `replay.started` and `replay.stopped` events mark the session. The console has no player yet. To watch one, fetch a recording's chunks in `seq` order, concatenate `body.events` and hand them to `rrweb-player`.
