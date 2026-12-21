"use client";

import { useRef, useState } from "react";
import { preview, readAudit } from "@/lib/reuse";

const usd = (micros: number) => (micros / 1e6).toLocaleString("en-US", {
  style: "currency", currency: "USD", maximumFractionDigits: 6,
});

export function ReusePreview() {
  const [audit, setAudit] = useState<ReturnType<typeof readAudit>>();
  const [error, setError] = useState(false);
  const [lookup, setLookup] = useState("0");
  const [fixed, setFixed] = useState("0");
  const sequence = useRef(0);
  async function load(file?: File) {
    const id = ++sequence.current;
    setAudit(undefined);
    setError(false);
    if (!file) return;
    try {
      if (file.size > 1_048_576) throw Error();
      const result = readAudit(await file.text());
      if (id === sequence.current) setAudit(result);
    } catch {
      if (id === sequence.current) setError(true);
    }
  }
  const report = audit && lookup && fixed ? preview(audit, Number(lookup), Number(fixed)) : null;
  return <details className="panel" style={{ padding: 16, marginBottom: 16 }}>
    <summary style={{ cursor: "pointer" }}>Answer reuse · estimate savings from a local audit</summary>
    <p>Choose the JSON output of <code>s10/tools/reuse/audit.py</code> (up to 1 MiB).
      This preview runs in your browser, independent of the console tenant and date filters.
      Use only aggregate reports for one scope. Never select a prompt history.</p>
    <input type="file" aria-label="Aggregate audit" accept=".json" onChange={e => load(e.target.files?.[0])} />
    {error && <p role="alert">Invalid or oversized report. Export a fresh audit with at most 1,000 operations.</p>}
    {audit && <>
      <p>{audit.rejected} records excluded, including {audit.conflicts} conflicting records.
        {audit.rejected > 0 && " Review exclusions before relying on this estimate."}</p>
      {!audit.rows.length ? <p>No eligible requests.</p> : <>
        <div style={{display:"flex",gap:16,flexWrap:"wrap"}}>
          <label>Lookup cost per eligible request (µUSD) <input type="number" min="0" value={lookup} onChange={e => setLookup(e.target.value)} /></label>
          <label>Other costs for this period (µUSD) <input type="number" min="0" value={fixed} onChange={e => setFixed(e.target.value)} /></label>
        </div>
        {!report ? <p role="alert">Use nonnegative whole microdollars within the supported range.</p> : <>
          <p role="status">Priced spend {usd(report.spend)} · Avoidable {usd(report.gross)} · Overhead {usd(report.overhead)} ·
            <strong> Estimated net {usd(report.net)}</strong></p>
          <p>{report.unknown} requests lack prices. Only known amounts contribute to estimated savings.
            Fixed costs are subtracted once across all operations. No serving policy is changed.</p>
          <div style={{overflowX:"auto"}}><table style={{width:"100%",textAlign:"left"}}>
            <thead><tr>{["Operation","Hits / eligible","Unpriced","Spend","Avoidable","After lookups"].map(label =>
              <th key={label}>{label}</th>)}</tr></thead>
            <tbody>{report.rows.map(r => <tr key={r.name}>
              <td>{r.name}</td><td>{r.hits} / {r.eligible}</td><td>{r.unknown}</td>
              <td>{usd(r.spend)}</td><td>{usd(r.gross)}</td><td>{usd(r.contribution)}</td>
            </tr>)}</tbody>
          </table></div>
        </>}
      </>}
    </>}
  </details>;
}
