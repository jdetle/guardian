# Site reports

Open Overview for a portfolio of application tenants. Names starting with an underscore and the console itself remain under Tenants. Select a site to compare it with the previous equal window. **Views** stores a page and its query on the current device. **Site goal** saves a per-site event in a device cookie. The initial goals are post_read for rust-blog and guide.voice_ready for automate-ethically. Choose a goal for other sites after verifying the event definition.

## Reading the numbers

* Windows use ingestion time and exclude their upper endpoint. Counts can shift as late records arrive.
* Pages count normalized page records. Earlier AgentDDS web navigation groups become pages before filtering and pagination. Their original timestamps and signal IDs are retained. When a window has no page records, navigation.viewed events substitute and are labelled. The two streams are never added together. Distinct IDs count namespaced distinct_id or anonymous_id values. There is no cross-device stitching. An absent ID count does not imply zero visitors.
* Content excludes unknown paths, verification, recognized crawler paths and user agents matching automation heuristics. A source overlap warning calls for checking instrumentation. Independent sources can count the same visit twice.
* A session uses identity.session_id. For PostHog only, the original string $session_id supplies a missing session key. Its landing page is the first eligible page observed **in the window**. A goal conversion requires a later matching event in the same session. Verification continuation requires a later content page. Neither proves a causal effect. Referrers represent pages unless the table explicitly says sessions.
* Availability matches a check using the tenant identifier or the display hostname with dots replaced by hyphens. Missing checks mean no observed samples. Probe exclusion uses canary, startup probe and synthetic text. The issue list retains these checks.
* Click a path or domain to inspect matches within the newest 500 page signals. Counts in the sample can be smaller than the full grouped totals. The 28-day retention view counts repeat goal activity and hides incomplete return periods. Select 90 days for longer histories.

## Rolling out

Build and deploy Query before Console for full coverage. The authenticated GET /v1/site-report accepts tenant_id, from_ms, to_ms and goal. Query enforces one tenant and at most 30 days per request. Each report compares two requests. The API returns up to 100 groups per dimension, with no identity or session keys.

The Console requires the site report endpoint. Page samples and aggregates request report_only so they use the same rules as the dashboard. Leave report_only unset on the admin query to inspect original signals.

## Test traffic and coverage

Mark verification pages and events with attributes.traffic_type set to test or synthetic. The reserved /__ci-smoke-test page, synthetic.* signals and the individual December release checks in traffic.sql are excluded from audience metrics. The excludedTests counter counts excluded pages. No raw signals are deleted.

Overall coverage divides identified pages by all included pages. Current coverage uses currentIdentified and currentPages in the same window. AgentDDS grouped screens and views before optional visit counts launched on Automate Ethically and Lovelace are outside that denominator. Anonymous views after launch still count. Zero eligible views has no percentage. No identifier is inferred from timing, IP or browser characteristics.
