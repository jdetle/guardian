"use client";

import { useCallback, useState } from "react";

import { pollSignIn, startSignIn } from "@/app/actions/auth";

type Phase =
  | { kind: "idle" }
  | { kind: "starting" }
  | { kind: "awaiting"; flowId: string; userCode: string; verificationUri: string }
  | { kind: "error"; message: string };

export default function LoginPage() {
  const [phase, setPhase] = useState<Phase>({ kind: "idle" });

  const poll = useCallback(async (flowId: string) => {
    while (true) {
      await new Promise((r) => setTimeout(r, 3000));
      const data = await pollSignIn(flowId);
      if (data.status === "ok") {
        const destination = new URLSearchParams(location.search).get("next") || "/";
        const target = new URL(/^\/(?![\/\\])/.test(destination)?destination:"/",location.origin);
        window.location.href = target.origin === location.origin ? target.href : "/";
        return;
      }
      if (data.status === "error") {
        setPhase({
          kind: "error",
          message:
            data.error === "forbidden"
              ? "That account is not allowed to use this console."
              : `Sign-in failed: ${data.error}`,
        });
        return;
      }
    }
  }, []);

  const start = useCallback(async () => {
    setPhase({ kind: "starting" });
    try {
      const flow = await startSignIn();
      if (!flow.ok) {
        setPhase({ kind: "error", message: flow.detail ?? "Could not start sign-in." });
        return;
      }
      setPhase({
        kind: "awaiting",
        flowId: flow.flowId,
        userCode: flow.userCode,
        verificationUri: flow.verificationUri,
      });
      void poll(flow.flowId);
    } catch (e) {
      setPhase({ kind: "error", message: e instanceof Error ? e.message : String(e) });
    }
  }, [poll]);

  return (
    <div className="login-wrap">
      <div className="login-card">
        <h1>s10 console</h1>
        <p className="muted" style={{ fontSize: 13 }}>
          Admin &amp; user console for the s10 analytics substrate.
        </p>
        <div className="panel">
          <h3>Sign in with Azure</h3>
        <p className="muted">
          This console authenticates with Microsoft Entra using the device-code flow —
          the same flow as <code>az login --use-device-code</code>.
        </p>

        {phase.kind === "idle" && <button onClick={start}>Start sign-in</button>}
        {phase.kind === "starting" && <p className="muted">Requesting a device code…</p>}

        {phase.kind === "awaiting" && (
          <div>
            <p>
              Open{" "}
              <a href={phase.verificationUri} target="_blank" rel="noreferrer">
                {phase.verificationUri}
              </a>{" "}
              and enter this code:
            </p>
            <p className="devicecode code">{phase.userCode}</p>
            <p className="muted">Waiting for you to finish in the browser…</p>
          </div>
        )}

          {phase.kind === "error" && (
            <div>
              <p style={{ color: "var(--danger)" }}>{phase.message}</p>
              <button onClick={start}>Try again</button>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
