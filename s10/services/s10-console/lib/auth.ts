// MSAL device-code flow — Node runtime only (msal-node is not edge-safe).
//
// A web app can't block on the device-code promise, so each login is a "flow":
//   1. startDeviceCode() begins the MSAL call and resolves as soon as the user
//      code is known, returning it to the browser to display.
//   2. The MSAL promise keeps running; on completion it writes the result back
//      into the in-memory flow map.
//   3. pollDeviceCode() is polled by the browser until the flow is ok / error.
//
// The flow map is process-local. The console runs a single replica, so this is
// adequate; it is not a durable store.

import { randomUUID } from "node:crypto";

import {
  PublicClientApplication,
  type AccountInfo,
  type Configuration,
} from "@azure/msal-node";

import { allowedSigner, entraClientId, entraTenantId } from "@/lib/env";
import type { SessionClaims } from "@/lib/session";

type FlowStatus = "pending" | "ok" | "error";

type FlowClient = "console" | "guardian";

type Flow = {
  client: FlowClient;
  userCode: string;
  verificationUri: string;
  message: string;
  status: FlowStatus;
  error?: string;
  claims?: SessionClaims;
  createdAt: number;
};

const FLOW_TTL_MS = 15 * 60 * 1000;
const flows = new Map<string, Flow>();

function sweep(): void {
  const cutoff = Date.now() - FLOW_TTL_MS;
  for (const [id, flow] of flows) {
    if (flow.createdAt < cutoff) flows.delete(id);
  }
}

function publicClient(): PublicClientApplication {
  const config: Configuration = {
    auth: {
      clientId: entraClientId(),
      authority: `https://login.microsoftonline.com/${entraTenantId()}`,
    },
  };
  return new PublicClientApplication(config);
}

/** True when the signed-in account is permitted to use the console. */
export function validateAccount(account: AccountInfo): boolean {
  const allowed = allowedSigner().trim().toLowerCase();
  if (!allowed) return true; // single-tenant app already restricts to the tenant
  const oid = String(account.idTokenClaims?.oid ?? account.localAccountId ?? "").toLowerCase();
  const upn = String(account.username ?? "").toLowerCase();
  return allowed === oid || allowed === upn;
}

export type StartedFlow = {
  flowId: string;
  userCode: string;
  verificationUri: string;
  message: string;
};

export async function startDeviceCode(client: FlowClient = "console"): Promise<StartedFlow> {
  sweep();
  const flowId = randomUUID();

  let codeReady!: () => void;
  const codeKnown = new Promise<void>((resolve) => {
    codeReady = resolve;
  });

  publicClient()
    .acquireTokenByDeviceCode({
      scopes: ["User.Read"],
      deviceCodeCallback: (info) => {
        flows.set(flowId, {
          client,
          userCode: info.userCode,
          verificationUri: info.verificationUri,
          message: info.message,
          status: "pending",
          createdAt: Date.now(),
        });
        codeReady();
      },
    })
    .then((result) => {
      const flow = flows.get(flowId);
      if (!flow) return;
      if (!result?.account) {
        flows.set(flowId, { ...flow, status: "error", error: "no_account" });
        return;
      }
      if (!validateAccount(result.account)) {
        flows.set(flowId, { ...flow, status: "error", error: "forbidden" });
        return;
      }
      flows.set(flowId, {
        ...flow,
        status: "ok",
        claims: {
          sub: String(result.account.idTokenClaims?.oid ?? result.account.localAccountId),
          name: result.account.username,
        },
      });
    })
    .catch((err: unknown) => {
      const flow = flows.get(flowId);
      flows.set(flowId, {
        client,
        userCode: flow?.userCode ?? "",
        verificationUri: flow?.verificationUri ?? "",
        message: flow?.message ?? "",
        createdAt: flow?.createdAt ?? Date.now(),
        status: "error",
        error: err instanceof Error ? err.message : String(err),
      });
      codeReady();
    });

  await codeKnown;
  const flow = flows.get(flowId);
  if (!flow || flow.status === "error") {
    throw new Error(flow?.error ?? "device code request failed");
  }
  return {
    flowId,
    userCode: flow.userCode,
    verificationUri: flow.verificationUri,
    message: flow.message,
  };
}

export type PollResult =
  | { status: "pending" }
  | { status: "ok"; claims: SessionClaims }
  | { status: "error"; error: string };

export function pollDeviceCode(flowId: string, client: FlowClient = "console"): PollResult {
  const flow = flows.get(flowId);
  if (!flow || flow.client !== client || Date.now() - flow.createdAt >= FLOW_TTL_MS) return { status: "error", error: "unknown_flow" };
  if (flow.status === "ok" && flow.claims) {
    flows.delete(flowId);
    return { status: "ok", claims: flow.claims };
  }
  if (flow.status === "error") {
    flows.delete(flowId);
    return { status: "error", error: flow.error ?? "unknown" };
  }
  return { status: "pending" };
}
