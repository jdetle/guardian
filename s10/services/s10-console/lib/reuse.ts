// Read only the aggregate format emitted by tools/reuse/audit.py.
function object(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw Error("Invalid audit");
  return value as Record<string, unknown>;
}

function count(row: Record<string, unknown>, key: string) {
  if (!Object.hasOwn(row, key)) return 0;
  const n = row[key];
  if (typeof n !== "number" || !Number.isSafeInteger(n) || n < 0) throw Error("Invalid count");
  return n;
}

export function readAudit(text: string) {
  const audit = object(JSON.parse(text));
  const diagnostics = object(audit.diagnostics);
  const rejected = Object.keys(diagnostics).reduce((sum, key) =>
    sum + (key === "compatible" || key === "evictions" ? 0 : count(diagnostics, key)), 0);
  const operations = Object.entries(object(audit.operations));
  if (operations.length > 1000) throw Error("Too many groups");
  const rows = operations.map(([name, raw]) => {
    if (!/^[a-zA-Z0-9_.-]{1,64}$/.test(name)) throw Error("Invalid label");
    const row = object(raw);
    const eligible = count(row,"eligible");
    const hits = count(row,"hits");
    const unknown = count(row,"unpriced");
    const unknownHits = count(row,"unpriced_hits");
    const spend = count(row,"priced_micros");
    const gross = count(row,"avoided_micros");
    if (!eligible || hits + count(row,"misses") !== eligible || unknown > eligible ||
        unknownHits > Math.min(unknown,hits) || unknown - unknownHits > eligible - hits ||
        gross > spend || (gross > 0 && hits === unknownHits) ||
        (spend > gross && eligible - unknown === hits - unknownHits)) throw Error("Inconsistent audit");
    return { name, eligible, hits, unknown, spend, gross };
  });
  return { rows, rejected, conflicts: count(diagnostics, "conflicting") };
}

export function preview(audit: ReturnType<typeof readAudit>, lookupMicros: number, fixedMicros: number) {
  if (![lookupMicros,fixedMicros].every(n => Number.isSafeInteger(n) && n >= 0)) return null;
  const rows = audit.rows.map(row => ({ ...row, contribution: row.gross - row.eligible * lookupMicros }));
  let spend = 0, gross = 0, eligible = 0, unknown = 0;
  for (const row of rows) {
    spend += row.spend;
    gross += row.gross;
    eligible += row.eligible;
    unknown += row.unknown;
  }
  const overhead = eligible * lookupMicros + fixedMicros;
  if (![spend, gross, eligible, overhead].every(Number.isSafeInteger)) return null;
  return { rows: rows.sort((a,b) => b.contribution - a.contribution), spend, gross, unknown,
    net: gross - overhead, overhead };
}
