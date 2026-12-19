/* ============================================================================
   s10 Console — Bug Context (client). Reconstructs a crash view from the newest
   kind=bug envelope. The exact attribute schema varies by SDK, so every panel
   degrades to a raw-JSON view when its structured shape is absent. Viewer role
   hides user counts and fuzzes the signal_id.
   ============================================================================ */
"use client";

import Link from "next/link";
import { useState } from "react";

import { AgentHandoff } from "@/app/components/AgentHandoff";
import { CorrelationSetLink } from "@/app/components/CorrelationSetLink";
import { Chip, IdPill, useCopy } from "@/app/components/chips";
import { TruncatedBanner } from "@/app/components/charts";
import { JsonBlock } from "@/app/components/json";
import { Icon } from "@/app/components/Icon";
import { StatTile } from "@/app/components/screen-bits";
import { buildAgentBrief } from "@/lib/agent-brief";
import { absTime, nf, relTime } from "@/lib/enums";

type Frame = {
  fn?: string;
  file?: string;
  line?: number;
  col?: number;
  app?: boolean;
  ctx?: { ln: number; code: string; hot?: boolean }[];
};
type Crumb = {
  kind?: string;
  category?: string;
  name?: string;
  rel?: string;
  isBug?: boolean;
  attrs?: Record<string, unknown>;
};
type DomNodeT = {
  tag: string;
  id?: string;
  classes?: string[];
  children?: DomNodeT[];
  collapsed?: boolean;
  truncated?: boolean;
  crash?: boolean;
};
type LogLine = { t?: string; lvl?: string; c?: string; m?: string; scrub?: boolean };

export type BugView = {
  signalId?: string;
  message: string;
  severity: string;
  handled?: boolean;
  fingerprint?: string;
  tenant?: string;
  environment?: string;
  release?: string;
  route?: string;
  browser?: string;
  occurredAt: number;
  traceId?: string;
  count24h?: number;
  usersAffected?: number;
  correlatedVia?: string;
  stack: Frame[];
  breadcrumbs: Crumb[];
  dom?: { root: DomNodeT; node_count?: number; truncated?: boolean };
  logs: LogLine[];
  envelope?: Record<string, unknown>;
};

function StackFrame({ fr }: { fr: Frame }) {
  const hasCtx = !!(fr.ctx && fr.ctx.length > 0);
  const [open, setOpen] = useState(!!fr.app && hasCtx);
  return (
    <div>
      <div
        className={"frame" + (fr.app ? " app-frame" : "")}
        onClick={() => hasCtx && setOpen((o) => !o)}
        style={{ cursor: hasCtx ? "pointer" : "default" }}
      >
        <span className="fr-gut">
          {hasCtx ? (
            <Icon
              name="chevron"
              size={11}
              style={{ transform: open ? "rotate(90deg)" : "none", transition: "transform 120ms" }}
            />
          ) : (
            "·"
          )}
        </span>
        <span className="fr-fn">
          {fr.app ? "" : "○ "}
          {fr.fn}
        </span>
        {fr.app ? (
          <span className="chip sm" style={{ ["--chip-c" as string]: "var(--c-terracotta)", marginLeft: 2 }}>
            app
          </span>
        ) : null}
        <span className="fr-loc">
          {fr.file}:{fr.line}:{fr.col}
        </span>
      </div>
      {open && hasCtx ? (
        <div style={{ background: "var(--code-bg)", borderBottom: "1px solid var(--line)", padding: "6px 0" }}>
          {fr.ctx!.map((c) => (
            <code key={c.ln} className={"codeline" + (c.hot ? " hot" : "")}>
              <span style={{ opacity: 0.45, marginRight: 12, userSelect: "none" }}>{c.ln}</span>
              {c.code}
            </code>
          ))}
        </div>
      ) : null}
    </div>
  );
}

function BreadcrumbItem({ bc }: { bc: Crumb }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="tl-item">
      <span className={"tl-node" + (bc.isBug ? " bugnode" : "")}>
        <Icon name={bc.isBug ? "bug" : "dot"} size={9} />
      </span>
      <div className="tl-row" onClick={() => setOpen((o) => !o)}>
        {bc.kind ? <Chip type="kind" value={bc.kind} size="sm" showIcon={false} /> : null}
        <span className="tl-name" style={bc.isBug ? { color: "var(--c-clay)", fontWeight: 600 } : undefined}>
          {bc.name}
        </span>
        <span className="tl-rel">{bc.rel}</span>
        {bc.attrs ? (
          <Icon
            name="chevron"
            size={12}
            style={{
              color: "var(--muted-ink)",
              transform: open ? "rotate(90deg)" : "none",
              transition: "transform 120ms",
            }}
          />
        ) : null}
      </div>
      {open && bc.attrs ? (
        <div className="tl-attrs">
          <div className="kv">
            {Object.entries(bc.attrs).map(([k, v]) => (
              <span key={k} style={{ display: "contents" }}>
                <span className="k">{k}</span>
                <span className="v">{typeof v === "boolean" ? String(v) : String(v)}</span>
              </span>
            ))}
          </div>
        </div>
      ) : null}
    </div>
  );
}

function DomNode({ node, depth, hl, setHl, path }: { node: DomNodeT; depth: number; hl: string | null; setHl: (s: string) => void; path: string }) {
  const [open, setOpen] = useState(depth < 4);
  const hasKids = !!(node.children && node.children.length > 0 && !node.collapsed);
  return (
    <div>
      <div
        className={"dom-row" + (hl === path ? " hl" : "")}
        style={node.crash ? { outline: "1px solid var(--bad)", borderRadius: 5 } : undefined}
        onClick={(e) => {
          e.stopPropagation();
          setHl(path);
          if (hasKids || node.collapsed) setOpen((o) => !o);
        }}
      >
        <span className="dom-tw">
          {hasKids || node.collapsed ? (
            <Icon name="chevron" size={11} style={{ transform: open ? "rotate(90deg)" : "none" }} />
          ) : null}
        </span>
        <span className="dom-tag">&lt;{node.tag}</span>
        {node.id ? <span className="dom-id">#{node.id}</span> : null}
        {node.classes ? <span className="dom-cls">.{node.classes.join(".")}</span> : null}
        <span className="dom-tag">&gt;</span>
        {node.crash ? (
          <span className="chip sm" style={{ ["--chip-c" as string]: "var(--c-clay)", marginLeft: 6 }}>
            <Icon name="bug" size={10} />crash node
          </span>
        ) : null}
        {node.truncated ? <span className="dom-trunc">…truncated</span> : null}
      </div>
      {open && hasKids ? (
        <div style={{ paddingLeft: 15, borderLeft: "1px solid var(--line)", marginLeft: 6 }}>
          {node.children!.map((c, i) => (
            <DomNode key={i} node={c} depth={depth + 1} hl={hl} setHl={setHl} path={path + "/" + i} />
          ))}
        </div>
      ) : open && node.collapsed ? (
        <div style={{ paddingLeft: 22 }} className="dom-trunc">
          …collapsed
        </div>
      ) : null}
    </div>
  );
}

// ── Bugfix prompt ──────────────────────────────────────────────────────────
//
// META-PROMPT: Given an s10 bug envelope, produce a structured debugging
// prompt suitable for pasting into Claude Code or any AI code assistant.
//
// The template extracts: error message, stack trace (parsed frames or raw
// string), user journey breadcrumbs, browser/OS/device context, and any
// non-analytics attributes. It reads from parsed BugView fields first and
// falls back to the raw envelope for schema variants that toBugView doesn't
// fully surface (e.g. bug.stack as a raw string, bug.breadcrumbs as full
// signal objects).
//
// To generate this prompt for any s10 bug:
//   const prompt = buildBugfixPrompt(bugView);
//
function buildBugfixPrompt(bug: BugView): string {
  const env = (bug.envelope ?? {}) as Record<string, unknown>;
  const bugData = (typeof env.bug === "object" && env.bug !== null
    ? env.bug
    : {}) as Record<string, unknown>;
  const ctx = (typeof env.context === "object" && env.context !== null
    ? env.context
    : {}) as Record<string, unknown>;
  const attrs = (typeof env.attributes === "object" && env.attributes !== null
    ? env.attributes
    : {}) as Record<string, unknown>;

  // Stack trace: prefer parsed frames, fall back to raw string at envelope.bug.stack
  let stackBlock = "";
  if (bug.stack.length > 0) {
    const frames = bug.stack.map(
      (f) => `  at ${f.fn ?? "?"} (${f.file ?? "?"}:${f.line ?? "?"}:${f.col ?? "?"})`,
    );
    stackBlock = `\`\`\`\n${bug.message}\n${frames.join("\n")}\n\`\`\``;
  } else if (typeof bugData.stack === "string") {
    stackBlock = `\`\`\`\n${bugData.stack}\n\`\`\``;
  }

  // Breadcrumbs: prefer parsed BugView crumbs, fall back to raw envelope.bug.breadcrumbs
  const rawCrumbs = Array.isArray(bugData.breadcrumbs)
    ? (bugData.breadcrumbs as Record<string, unknown>[])
    : [];
  const crumbLines: string[] = [];
  if (bug.breadcrumbs.length > 0) {
    for (const c of bug.breadcrumbs) {
      crumbLines.push(
        `- [${c.kind ?? "event"}] **${c.name ?? "?"}**${c.rel ? ` (${c.rel})` : ""}`,
      );
    }
  } else {
    for (const c of rawCrumbs) {
      const name = String(c.name ?? c.category ?? "?");
      const kind = String(c.kind ?? "event");
      crumbLines.push(`- [${kind}] **${name}**`);
    }
  }

  // Context
  const url = String((ctx.current_url as string) ?? bug.route ?? "");
  const browser = String(bug.browser ?? (ctx.browser as string) ?? "");
  const os = String((ctx.os as string) ?? "");
  const deviceType = String((ctx.device_type as string) ?? "");
  const occurredAt = new Date(bug.occurredAt).toISOString();

  // Attributes: skip internal analytics noise ($-prefixed keys)
  const relevantAttrs = Object.entries(attrs).filter(
    ([k, v]) =>
      !k.startsWith("$") &&
      (typeof v === "string" || typeof v === "number" || typeof v === "boolean"),
  );

  const parts: string[] = [];
  parts.push(`I'm seeing a production bug in my web app and need help diagnosing it.`);
  parts.push(``);
  parts.push(`**Error:** ${bug.message}`);
  if (url) parts.push(`**Page:** ${url}`);
  const envStr = [browser, os, deviceType].filter(Boolean).join(", ");
  if (envStr) parts.push(`**Environment:** ${envStr}`);
  parts.push(`**Occurred:** ${occurredAt}`);
  if (bug.severity !== "error") parts.push(`**Severity:** ${bug.severity}`);
  parts.push(``);

  if (stackBlock) {
    parts.push(`### Stack Trace`);
    parts.push(stackBlock);
    parts.push(``);
  }

  if (crumbLines.length > 0) {
    parts.push(`### User journey leading to the error (oldest → newest)`);
    parts.push(...crumbLines);
    parts.push(``);
  }

  if (relevantAttrs.length > 0) {
    parts.push(`### Additional context`);
    for (const [k, v] of relevantAttrs) {
      parts.push(`- **${k}:** ${v}`);
    }
    parts.push(``);
  }

  parts.push(`---`);
  parts.push(``);
  parts.push(`Please help me understand and fix this bug:`);
  parts.push(`1. What is the root cause?`);
  parts.push(`2. Where in the codebase should I look?`);
  parts.push(`3. What is the recommended fix?`);
  parts.push(`4. How should this error be handled gracefully for users?`);

  return parts.join("\n");
}

function BugfixPromptButton({ bug }: { bug: BugView }) {
  const { copied, copy } = useCopy();
  return (
    <button
      type="button"
      className="ctl"
      style={{ fontSize: 11 }}
      onClick={() => copy(buildBugfixPrompt(bug))}
    >
      <Icon name={copied ? "check" : "copy"} size={11} />
      {copied ? "copied!" : "copy bugfix prompt"}
    </button>
  );
}

export function BugContext({
  bug,
  redacted,
  backHref,
  issueUrl,
  traceUrl,
}: {
  bug: BugView;
  redacted: boolean;
  backHref?: string;
  /** Absolute console links for the agent brief, built by the server page. */
  issueUrl?: string;
  traceUrl?: string;
}) {
  const [hl, setHl] = useState<string | null>(null);
  const hasStructured =
    bug.stack.length > 0 || bug.breadcrumbs.length > 0 || bug.logs.length > 0 || !!bug.dom;
  // Only what this view renders for this role: a redacted viewer gets no
  // signal id, user count or links in the brief.
  const brief = buildAgentBrief({
    message: bug.message,
    severity: bug.severity,
    fingerprint: bug.fingerprint,
    signalId: redacted ? undefined : bug.signalId,
    tenant: bug.tenant,
    environment: bug.environment,
    releases: bug.release ? [bug.release] : [],
    route: bug.route,
    occurredAt: bug.occurredAt,
    count24h: bug.count24h,
    usersAffected: redacted ? undefined : bug.usersAffected,
    stack: bug.stack,
    issueUrl: redacted ? undefined : issueUrl,
    traceUrl: redacted ? undefined : traceUrl,
  });

  return (
    <div className="page page-wide fade-in" style={{ maxWidth: 1500 }}>
      <div className="row" style={{ gap: 10, marginBottom: 4 }}>
        {backHref ? (
          <Link href={backHref} className="muted row" style={{ gap: 4, fontSize: 12 }}>
            <Icon name="chevron" size={11} />All bugs
          </Link>
        ) : null}
        <div className="eyebrow">Bug context</div>
        <Chip type="severity" value={bug.severity} />
        {bug.handled === false ? (
          <span className="chip" style={{ ["--chip-c" as string]: "var(--c-clay)" }}>
            <Icon name="alert" size={11} />unhandled
          </span>
        ) : null}
        <div style={{ flex: 1 }} />
        <BugfixPromptButton bug={bug} />
      </div>
      <h1 className="page-h1 mono" style={{ fontSize: 20, fontWeight: 600 }}>
        {bug.message}
      </h1>

      <div className="row wrap" style={{ gap: 10, margin: "10px 0 16px" }}>
        {bug.fingerprint ? (
          <span className="chip" style={{ ["--chip-c" as string]: "var(--c-bark)" }}>
            <Icon name="fingerprint" size={12} />{bug.fingerprint}
          </span>
        ) : null}
        {bug.tenant ? (
          <span className="chip" style={{ ["--chip-c" as string]: "var(--c-olive)" }}>
            <Icon name="database" size={11} />tenant {bug.tenant}
          </span>
        ) : null}
        {bug.environment ? (
          <span className="chip" style={{ ["--chip-c" as string]: "var(--c-slate)" }}>
            {bug.environment}
          </span>
        ) : null}
        {bug.release ? (
          <span className="chip" style={{ ["--chip-c" as string]: "var(--c-mustard)" }}>
            <Icon name="layers" size={11} />release {bug.release}
          </span>
        ) : null}
        <span className="chip" style={{ ["--chip-c" as string]: "var(--c-slate)" }}>
          <Icon name="clock" size={11} />{relTime(bug.occurredAt)}
        </span>
        {bug.route ? (
          <span className="chip" style={{ ["--chip-c" as string]: "var(--c-iris)" }}>
            <Icon name="globe" size={11} />{bug.route}
          </span>
        ) : null}
        {bug.browser ? (
          <span className="chip" style={{ ["--chip-c" as string]: "var(--c-teal)" }}>
            {bug.browser}
          </span>
        ) : null}
        <div style={{ flex: 1 }} />
        {bug.correlatedVia ? (
          <span className="chip solid" style={{ ["--chip-c" as string]: "var(--c-clay)" }}>
            <Icon name="link" size={11} />correlated via {bug.correlatedVia}
          </span>
        ) : null}
      </div>

      <div className="grid" style={{ gridTemplateColumns: "repeat(4,1fr)", marginBottom: 14 }}>
        <StatTile
          label="Last 24h"
          icon="bug"
          value={bug.count24h != null ? nf(bug.count24h) : "—"}
          sub={<span className="muted">occurrences</span>}
          accent="var(--c-clay)"
        />
        <StatTile
          label="Users affected"
          icon="user"
          value={redacted ? "—" : bug.usersAffected != null ? nf(bug.usersAffected) : "—"}
          sub={<span className="muted">{redacted ? "hidden · Viewer" : "distinct identities"}</span>}
        />
        <StatTile
          label="First seen"
          icon="clock"
          value={relTime(bug.occurredAt)}
          sub={<span className="muted">{absTime(bug.occurredAt)}</span>}
        />
        <StatTile
          label="Correlation"
          icon="link"
          value={
            <span className="mono" style={{ fontSize: 15 }}>
              {bug.traceId ? bug.traceId.slice(0, 8) + "…" : "—"}
            </span>
          }
          sub={
            bug.traceId && !redacted ? (
              <CorrelationSetLink traceId={bug.traceId}>Open correlated signals</CorrelationSetLink>
            ) : (
              <span className="muted">trace window ±5s</span>
            )
          }
        />
      </div>

      <AgentHandoff brief={brief} />

      {!hasStructured ? (
        <div className="panel" style={{ overflow: "hidden" }}>
          <div className="panel-head">
            <span className="panel-title">Envelope</span>
            <div className="spacer" />
            {bug.signalId ? <IdPill value={bug.signalId} redacted={redacted} /> : null}
          </div>
          <div className="panel-pad">
            <JsonBlock value={bug.envelope ?? {}} />
          </div>
        </div>
      ) : (
        <div className="grid" style={{ gridTemplateColumns: "1.15fr 1fr", gap: 14, alignItems: "start" }}>
          <div className="grid" style={{ gap: 14 }}>
            {bug.stack.length > 0 ? (
              <div className="panel" style={{ overflow: "hidden" }}>
                <div className="panel-head">
                  <span className="panel-title">Stack trace</span>
                  <span className="muted" style={{ fontSize: 11 }}>
                    {bug.stack.length} frames · {bug.stack.filter((f) => f.app).length} in-app
                  </span>
                  <div className="spacer" />
                  {bug.signalId ? <IdPill value={bug.signalId} redacted={redacted} /> : null}
                </div>
                <div className="frames">
                  {bug.stack.map((fr, i) => (
                    <StackFrame key={i} fr={fr} />
                  ))}
                </div>
                <div className="panel-foot">
                  <Icon name="info" size={12} /> in-app frames expanded by default · vendor frames
                  collapsed
                </div>
              </div>
            ) : null}

            {bug.dom ? (
              <div className="panel" style={{ overflow: "hidden" }}>
                <div className="panel-head">
                  <span className="panel-title">DOM snapshot</span>
                  <span className="muted" style={{ fontSize: 11, fontFamily: "var(--font-mono)" }}>
                    {bug.dom.node_count ?? "?"} nodes
                  </span>
                  <div className="spacer" />
                  <span className="muted" style={{ fontSize: 11 }}>
                    at crash time
                  </span>
                </div>
                {bug.dom.truncated ? (
                  <div style={{ padding: "10px 14px 0" }}>
                    <TruncatedBanner>
                      Capture hit its <b>node cap</b> — subtrees marked{" "}
                      <span className="mono">…truncated</span> were not serialized.
                    </TruncatedBanner>
                  </div>
                ) : null}
                <div className="panel-pad dom">
                  <DomNode node={bug.dom.root} depth={0} hl={hl} setHl={setHl} path="r" />
                </div>
                <div className="panel-foot">
                  {hl ? (
                    <>
                      <Icon name="check" size={12} /> selected{" "}
                      <span className="mono" style={{ color: "var(--ink)" }}>
                        {hl}
                      </span>
                    </>
                  ) : (
                    <>
                      <Icon name="info" size={12} /> click a node to highlight it
                    </>
                  )}
                </div>
              </div>
            ) : null}
          </div>

          <div className="grid" style={{ gap: 14 }}>
            {bug.breadcrumbs.length > 0 ? (
              <div className="panel" style={{ overflow: "hidden" }}>
                <div className="panel-head">
                  <span className="panel-title">Breadcrumb timeline</span>
                  <span className="muted" style={{ fontSize: 11 }}>
                    {bug.breadcrumbs.length} events → error
                  </span>
                </div>
                <div className="panel-pad">
                  <div className="tl">
                    {bug.breadcrumbs.map((bc, i) => (
                      <BreadcrumbItem key={i} bc={bc} />
                    ))}
                  </div>
                </div>
                <div className="panel-foot">
                  <Icon name="info" size={12} /> click any crumb to expand its attributes
                </div>
              </div>
            ) : null}

            {bug.logs.length > 0 ? (
              <div className="panel" style={{ overflow: "hidden" }}>
                <div className="panel-head">
                  <span className="panel-title">Correlated logs</span>
                  <span className="pii-chip" style={{ marginLeft: 2 }}>
                    <Icon name="shieldcheck" size={11} /> PII-scrubbed
                  </span>
                </div>
                <div className="logs">
                  {bug.logs.map((l, i) => (
                    <div className="logln" key={i}>
                      <span className="lt">{l.t}</span>
                      <span className="ll" style={{ color: l.c }}>
                        {l.lvl}
                      </span>
                      <span className="lm">{l.m}</span>
                    </div>
                  ))}
                </div>
                <div className="panel-foot">
                  <Icon name="shieldcheck" size={12} /> container &amp; server logs · email, PAN, IP
                  &amp; tokens replaced at the boundary
                </div>
              </div>
            ) : null}
          </div>
        </div>
      )}
    </div>
  );
}
