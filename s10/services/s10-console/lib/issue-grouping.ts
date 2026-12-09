/* ============================================================================
   s10 Console — issue grouping key for the console-side bug-list fallback.

   The cross-tenant /bug view (and correlation drill-ins) group raw kind=bug
   envelopes in the console instead of calling /v1/issues, which is
   single-tenant. This module is a faithful port of the ingest fingerprinter
   (services/s10/s10-core/src/fingerprint.rs) so that grouping here matches
   grouping there:

   - envelopes fingerprinted at ingest (bug.fingerprint) keep that key;
   - legacy envelopes ingested before server-side fingerprinting derive the
     SAME 16-hex fingerprint the server would have assigned, so old and new
     occurrences of one error collapse into one issue;
   - the tenant id is always part of the key — the same crash text in two
     tenants is two different apps, never one issue.

   Keep normalizeTemplate() in lockstep with normalize_line() in
   fingerprint.rs; the bun tests mirror that module's unit tests so a drift
   shows up as a test diff on whichever side changed.
   ============================================================================ */
import { createHash } from "node:crypto";

/** How many stack frames participate in the fingerprint (fingerprint.rs:
 *  FRAME_COUNT). Top frames identify the failure site; deeper frames vary
 *  with call paths and would split groups that belong together. */
const FRAME_COUNT = 5;

/** Normalize one message or stack-frame line: lowercase, `0x…` addresses →
 *  `<addr>`, identifier-looking tokens → `<id>`, remaining digit runs → `#`
 *  (so `file.js:120:9` ↔ `file.js:999:1` collapse). Port of normalize_line. */
export function normalizeTemplate(line: string): string {
  return line
    .toLowerCase()
    .split(/\s+/)
    .filter((tok) => tok.length > 0)
    .map(normalizeToken)
    .join(" ");
}

function normalizeToken(tok: string): string {
  if (tok.startsWith("0x") && tok.length > 4) return "<addr>";
  // Strip non-alphanumerics from both ends before the identifier check, the
  // way trim_matches(!is_ascii_alphanumeric) does — `(app.js:1:2)` keeps its
  // parens for masking but sheds them for shape detection.
  const trimmed = tok.replace(/^[^a-z0-9]+/, "").replace(/[^a-z0-9]+$/, "");
  if (looksLikeIdentifier(trimmed)) return "<id>";
  // URL origins vary without changing identity — the same frame is reported
  // from `https://site.com/x.js` and `https://www.site.com/x.js` depending on
  // which host the visitor used. The path carries the meaning; drop
  // `scheme://host` and keep the path.
  let out = tok.replace(/https?:\/\/[^/]+/g, "");
  if (out.length === 0) return "<url>";
  // Browser stack frames arrive as ONE whitespace token
  // (`e@https://…/chunks/42mjphmh9am0s.js:31:470`), so id-looking segments —
  // bundler build hashes, ulids in paths — hide from the whole-token check
  // above and split one issue per deploy. Mask them segment-by-segment;
  // digit runs are masked after, so line:col keeps collapsing to `#:#`
  // exactly as before. `~` joins segments because Turbopack chunk names use
  // it (`5qu3i9nd~pz.js`).
  out = out.replace(/[a-z0-9_~-]+/g, (seg) => (looksLikeIdSegment(seg) ? "<id>" : seg));
  return out.replace(/[0-9]+/g, "#");
}

/** looksLikeIdentifier, segment edition. No all-digits rule: digit runs
 *  already mask to `#`, and promoting `:120:` to `<id>` while `:9` stays `#`
 *  would split same-file frames that differ only by line number. The mixed
 *  rule drops to 8 chars — bundler chunk hashes (`5qu3i9nd~pz`, `8by5c-0y~_j`)
 *  are shorter than the ids the 12-char whole-token rule was tuned for, and a
 *  path segment that long with digits in it is almost never a real word. */
function looksLikeIdSegment(seg: string): boolean {
  const digits = (seg.match(/[0-9]/g) ?? []).length;
  if (digits === seg.length) return false;
  if (seg.length === 36 && seg.split("-").length === 5 && /^[0-9a-f-]+$/.test(seg)) return true;
  if (seg.length >= 16 && /^[0-9a-f]+$/.test(seg)) return true;
  if (seg.length === 26 && digits > 0 && /^[0-9a-z]+$/.test(seg)) return true;
  if (seg.length >= 8 && digits > 0 && /^[0-9a-z_~-]+$/.test(seg)) return true;
  return false;
}

/** Heuristic for ids inside messages/frames: numeric runs, uuids, long hex,
 *  ulids, long mixed tokens. Port of looks_like_identifier. */
function looksLikeIdentifier(tok: string): boolean {
  if (tok.length < 2) return false;
  const digits = (tok.match(/[0-9]/g) ?? []).length;
  if (digits === tok.length) return true;
  if (tok.length === 36 && tok.split("-").length === 5 && /^[0-9a-f-]+$/.test(tok)) return true;
  if (tok.length >= 16 && /^[0-9a-f]+$/.test(tok)) return true;
  if (tok.length === 26 && digits > 0 && /^[0-9a-z]+$/.test(tok)) return true;
  if (tok.length >= 12 && digits > 0 && /^[0-9a-z_-]+$/.test(tok)) return true;
  return false;
}

/** A stack line that locates code in either browser dialect: V8's
 *  `at fn (url:line:col)` or JSC/Gecko's `fn@url:line:col`. */
function isFrameLike(line: string): boolean {
  return line.startsWith("at ") || line.includes("@");
}

/** Canonicalize a V8 frame to the `fn@loc` shape so one crash hashes
 *  identically whether the visitor's browser spoke V8 or JSC/Gecko.
 *  Non-V8 lines pass through. */
function canonicalFrame(line: string): string {
  if (!line.startsWith("at ")) return line;
  const rest = line.slice(3).trim();
  if (rest.endsWith(")")) {
    const i = rest.lastIndexOf(" (");
    if (i > -1) return `${rest.slice(0, i)}@${rest.slice(i + 2, -1)}`;
  }
  return `@${rest}`;
}

/** The fingerprint ingest assigns when an emitter didn't: SHA-256 over the
 *  normalized message plus the top stack frames, truncated to 16 hex chars.
 *  Port of compute_fingerprint. */
export function computeFingerprint(message: string, stack?: string): string {
  const h = createHash("sha256");
  h.update(normalizeTemplate(message));
  h.update("\n");
  if (stack) {
    const lines = stack
      .split("\n")
      .map((l) => l.trim())
      .filter((l) => l.length > 0);
    // V8 stacks open with an `Error: <message>` line that JSC/Gecko stacks
    // lack — hash only frame-like lines so the dialects converge. When NO
    // line looks like a frame (synthetic stacks), keep them all rather than
    // hashing an empty stack as if there were none.
    const frames = lines.filter(isFrameLike);
    for (const frame of (frames.length > 0 ? frames : lines).slice(0, FRAME_COUNT)) {
      h.update(normalizeTemplate(canonicalFrame(frame)));
      h.update("\n");
    }
  }
  return h.digest("hex").slice(0, 16);
}

/** Derive the would-have-been ingest fingerprint from a raw bug envelope,
 *  reading the same inputs ensure_fingerprint() does: the envelope name
 *  (else its string body) and bug.stack. */
export function deriveFingerprint(envelope: Record<string, unknown>): string {
  const name = typeof envelope.name === "string" && envelope.name.trim() ? envelope.name : undefined;
  const body = typeof envelope.body === "string" && envelope.body.trim() ? envelope.body : undefined;
  const bug =
    envelope.bug && typeof envelope.bug === "object" && !Array.isArray(envelope.bug)
      ? (envelope.bug as Record<string, unknown>)
      : {};
  const stack = typeof bug.stack === "string" ? bug.stack : undefined;
  return computeFingerprint(name ?? body ?? "(no message)", stack);
}

/** One issue = one (tenant, fingerprint) pair. NUL never appears in tenant
 *  ids, so the joined key cannot collide across tenants. */
export function issueGroupKey(tenantId: string, fingerprint: string): string {
  return `${tenantId}\u0000${fingerprint}`;
}
