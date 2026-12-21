# Local answer reuse audit

Run from this directory with Python 3. No network, dependencies or database writes.

    python3 -B audit.py --scope public-help --ttl-ms 3600000 --capacity 1000 < history.jsonl
    python3 -B -m unittest

Export one **trusted, isolated, public** operation history as JSON lines. Use only opaque local keyed fingerprints from your own authorized application cache. Never export prompts, credentials, customers, private operations or answers. The program cannot determine permissions from text. Operation names must be safe application labels. Example below uses dummy digests.

    {"kind":"entry","scope":"public-help","operation":"faq","revision":"v3","public":true,"key_version":"v1","key":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","at_ms":1,"expires_ms":10,"approved":true,"answer_digest":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}
    {"kind":"request","scope":"public-help","operation":"faq","revision":"v3","public":true,"key_version":"v1","key":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","at_ms":2,"usd_micros":8000,"cacheable_result":true}

The key must cover tenant, environment, scope, model snapshot, complete input and settings, prompt, policy and source revisions. An entry represents an already-approved answer at creation time. A request represents a historical paid opportunity before adding answer reuse. Exclude already avoided calls and duplicate exports. Use effective cost after discounts or omit usd_micros for unknown. Mark cacheable_result true only for successfully validated reusable output. A miss then seeds the simulation. Use completion timestamps and exclude overlapping work when no request start time is known. This estimates opportunities, not realized savings.

An invalidate row has the same common fields and kind "invalidate". Retirement is permanent for that key and revision. On conflicting approved digests, quarantine subsequent uses and review before rollout. Input order is immaterial except ties within the same type. Same-millisecond fills cannot generate hits. A bounded LRU evicts oldest access first. Invalid rows are skipped and counted. Limit 250,000 rows per audit, 16,384 characters per line. Output contains only per-operation totals and diagnostics. No cache write or automatic approval occurs.

Save stdout to report.json and select it in the console under LLM cost → Answer reuse. Compare alternative TTL and capacity runs by loading each file in turn. Enter lookup and fixed costs in millionths of USD. Gross savings count only priced hits. A negative net estimate means the proposed policy costs more than it saves on priced calls. Excluded records and missing prices reduce confidence. The preview cannot publish or activate a policy.
