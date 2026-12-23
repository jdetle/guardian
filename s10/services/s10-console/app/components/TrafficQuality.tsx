import Link from "next/link";
import { nf } from "@/lib/enums";
import { trafficClasses, type Traffic } from "@/lib/traffic";

export function TrafficQuality({ data, prior, original }: {
  data: Traffic; prior?: Traffic | null; original: string;
}) {
  return (
    <section id="traffic" className="panel traffic-quality" aria-label="Traffic quality">
      <div className="panel-head">
        <span className="panel-title">Traffic quality</span>
        <div className="spacer" />
        <Link href={original}>Inspect original signals →</Link>
      </div>
      <div className="site-scroll">
        <table className="tbl">
          <thead>
            <tr>{["Classification", "Pages", "Prior pages", "Visitor IDs", "Sessions", "Basis"].map(h =>
              <th key={h}>{h}</th>)}</tr>
          </thead>
          <tbody>
            {trafficClasses.map(([key, name, basis]) => {
              const row = data[key];
              const included = key === "likely" || key === "unknown";
              return (
                <tr key={key}>
                  <td><b>{name}</b><small>{included ? "Included" : "Excluded"}</small></td>
                  <td>{nf(row?.pages ?? 0)}</td>
                  <td>{prior === undefined ? "—" : nf(prior?.[key]?.pages ?? 0)}</td>
                  <td>{key === "replay" ? "—" : nf(row?.ids ?? 0)}</td>
                  <td>{key === "replay" ? "—" : nf(row?.sessions ?? 0)}</td>
                  <td>{basis}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <p className="site-note">
        These estimates use the selected window. A browser ID can appear in several rows across visits.
        A visit with automation evidence is excluded from audience totals and funnels.
        PostHog pages use the original event time when available.
      </p>
    </section>
  );
}
