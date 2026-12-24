"use client";

import { useCallback, useState } from "react";

import { LoginFrame } from "./LoginFrame";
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
    <LoginFrame>
      <div className="panel" aria-live="polite">
        {phase.kind === "idle" || phase.kind === "starting" ? (
          <>
            <p>You get a short code, and type it on Microsoft’s own page. This console never sees your password.</p>
            <button onClick={start} disabled={phase.kind === "starting"}>
              {phase.kind === "starting" ? "Getting your code…" : "Start sign-in"}
            </button>
            <p className="muted" style={{ margin: "14px 0 0", fontSize: 13 }}>
              This is the Microsoft Entra device-code flow, the same as <code>az login --use-device-code</code>.
            </p>
          </>
        ) : null}
        {phase.kind === "awaiting" ? (
          <>
            <p>
              Open <a href={phase.verificationUri} target="_blank" rel="noreferrer">{phase.verificationUri}</a> and enter this code:
            </p>
            <p className="devicecode code">{phase.userCode}</p>
            <p className="muted" style={{ margin: 0 }}>Waiting for you to finish there. This page then opens by itself.</p>
          </>
        ) : null}
        {phase.kind === "error" ? (
          <>
            <p className="bad" role="alert">{phase.message}</p>
            <button onClick={start}>Try again</button>
          </>
        ) : null}
      </div>
    </LoginFrame>
  );
}
