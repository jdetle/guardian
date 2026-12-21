import type { SignalEnvelope } from "@jdetle/s10-schema";

export type TaskSignal = { task: string; operation: string; prompt_version: string } & (
  | { name: "ai.task.started" }
  | { name: "ai.task.finished"; outcome: "success" | "failed" | "abandoned"; duration_ms: number }
  | { name: "ai.cache.decision"; decision: "exact" | "alias" | "miss" | "wait" | "bypass" | "error"; policy: string; lookup_ms: number }
  | { name: "ai.billing"; attempt: string; fresh_tokens: number; read_tokens: number; write_tokens: number;
      output_tokens: number; usd_micros: number; source: "measured" | "estimated"; price_version: string }
  | { name: "business.outcome"; reference: string; milestone: string; direction: "credit" | "refund";
      currency: string; amount_minor: number }
);

export function taskEnvelope(signal: TaskSignal): Partial<SignalEnvelope> {
  const attributes: Record<string, string> = { "ai.contract": "1" };
  const measurements: Record<string, number> = {};
  function label(key: string, allowed?: string[]) {
    const value: unknown = Reflect.get(signal, key);
    if (typeof value !== "string" || !/^[a-zA-Z0-9_.-]{1,64}$/.test(value) ||
        (allowed && !allowed.includes(value))) throw new TypeError("Invalid task label");
    attributes["ai." + key] = value;
  }
  function counts(...keys: string[]) {
    for (const key of keys) {
      const value = Reflect.get(signal, key);
      if (!Number.isSafeInteger(value) || value < 0) throw new TypeError("Invalid task count");
      measurements[key] = value;
    }
  }
  const name = signal.name;
  label("task"); label("operation"); label("prompt_version");
  switch (name) {
    case "ai.task.started": break;
    case "ai.task.finished":
      label("outcome", ["success","failed","abandoned"]); counts("duration_ms"); break;
    case "ai.cache.decision":
      label("decision", ["exact","alias","miss","wait","bypass","error"]);
      label("policy"); counts("lookup_ms"); break;
    case "ai.billing":
      label("attempt"); label("source", ["measured","estimated"]); label("price_version");
      counts("fresh_tokens","read_tokens","write_tokens","output_tokens","usd_micros"); break;
    case "business.outcome":
      label("reference"); label("milestone"); label("direction", ["credit","refund"]);
      label("currency"); counts("amount_minor");
      if (!/^[A-Z]{3}$/.test(attributes["ai.currency"])) throw new TypeError("Invalid currency");
      break;
    default: throw new TypeError("Unknown task signal");
  }
  return {name, attributes, measurements};
}
