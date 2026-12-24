import { tenantName } from "@/lib/enums";
import Link from "next/link";
import { EmptyState } from "./charts";
import { Icon } from "./Icon";
import { ANALYTICS_TILES, probeAnalyticsShelf } from "@/lib/analyticsShelf";
import type { ScreenScope } from "@/lib/enums";
export async function Probes({ sp }: { sp: ScreenScope }) {
  const scope = sp;
  const probes = sp.role === "operator" ? await probeAnalyticsShelf(scope, sp.tenant).catch(() => []) : [];
  const probeById = new Map(probes.map((p) => [p.id, p]));

  return (
    <>
      {sp.role !== "operator" ? (
        <div className="panel panel-pad">
          <EmptyState
            glyph="lock"
            title="Operator scope required"
            hint="Switch to Operator in the top bar to probe analytics endpoints."
          />
        </div>
      ) : (
        <div
          className="grid"
          style={{ gridTemplateColumns: "repeat(auto-fill, minmax(280px, 1fr))", gap: 12 }}
        >
          {ANALYTICS_TILES.map((tile) => {
            const probe = probeById.get(tile.id);
            const status = probe?.label ?? "unknown";
            const isLive = probe?.status === 200;
            return (
              <div key={tile.id} className="panel analytics-tile">
                <div className="panel-head">
                  <span className="panel-title">{tile.title}</span>
                  <span
                    className={"chip sm " + (isLive ? "" : "ghost")}
                    style={{
                      ["--chip-c" as string]: isLive
                        ? "var(--ok)"
                        : probe?.status === 501
                          ? "var(--muted-ink)"
                          : "var(--warn)",
                    }}
                  >
                    <span className="chip-dot" />
                    {status}
                  </span>
                </div>
                <div className="panel-pad">
                  <p style={{ fontSize: 13, margin: "0 0 10px" }}>{tile.description}</p>
                  <p className="muted" style={{ fontSize: 12, margin: 0 }}>
                    <Icon name="info" size={11} /> {tile.platformNote}
                  </p>
                  {probe?.detail ? (
                    <pre
                      className="mono muted"
                      style={{ fontSize: 12, marginTop: 10, whiteSpace: "pre-wrap" }}
                    >
                      {probe.detail}
                    </pre>
                  ) : null}
                  {isLive ? (
                    <p className="muted" style={{ fontSize: 12, marginTop: 10 }}>
                      Probe tenant: {tenantName(sp.tenant === "all" ? "rust-blog" : sp.tenant)}
                    </p>
                  ) : null}
                  {tile.href ? (
                    <p style={{ fontSize: 12, marginTop: 10 }}>
                      <Link
                        href={
                          tile.href +
                          "?" +
                          new URLSearchParams({ tenant: sp.tenant, win: sp.win, role: sp.role })
                        }
                      >
                        Open {tile.title.toLowerCase()} →
                      </Link>
                    </p>
                  ) : null}
                </div>
              </div>
            );
          })}
        </div>
      )}
    </>
  );
}
