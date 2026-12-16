/**
 * @s10/openfeature — thin OpenFeature client wrapper for s10 services.
 *
 * Apps import ONLY from this package; never from @openfeature/* directly.
 * Provider wiring is internal to this package.
 */

export interface EvaluationContext {
  targetingKey?: string;
  [key: string]: string | boolean | number | undefined;
}

export interface FlagClient {
  getBooleanValue(flag: string, defaultValue: boolean, context?: EvaluationContext): Promise<boolean>;
  getStringValue(flag: string, defaultValue: string, context?: EvaluationContext): Promise<string>;
  getNumberValue(flag: string, defaultValue: number, context?: EvaluationContext): Promise<number>;
}

/**
 * Offline flag client backed by a JSON snapshot.
 * Used when flagd is unreachable.
 */
export class SnapshotFlagClient implements FlagClient {
  private flags: Record<string, { defaultVariant: string; variants: Record<string, unknown> }>;

  constructor(snapshotJson: string) {
    try {
      const parsed = JSON.parse(snapshotJson) as { flags: typeof this.flags };
      this.flags = parsed.flags ?? {};
    } catch {
      this.flags = {};
    }
  }

  async getBooleanValue(flag: string, defaultValue: boolean): Promise<boolean> {
    const f = this.flags[flag];
    if (!f) return defaultValue;
    const v = f.variants[f.defaultVariant];
    return typeof v === "boolean" ? v : defaultValue;
  }

  async getStringValue(flag: string, defaultValue: string): Promise<string> {
    const f = this.flags[flag];
    if (!f) return defaultValue;
    const v = f.variants[f.defaultVariant];
    return typeof v === "string" ? v : defaultValue;
  }

  async getNumberValue(flag: string, defaultValue: number): Promise<number> {
    const f = this.flags[flag];
    if (!f) return defaultValue;
    const v = f.variants[f.defaultVariant];
    return typeof v === "number" ? v : defaultValue;
  }
}

export interface FlagEvaluation {
  flag: string;
  variant: string;
  reason?: string;
  context?: EvaluationContext;
}

/** flagd resolves each value type through its own method. */
const FLAGD_METHOD = {
  boolean: "ResolveBoolean",
  string: "ResolveString",
  number: "ResolveFloat",
} as const;

/**
 * HTTP-backed flag client that hits flagd's HTTP provider.
 * Falls back to snapshot on error.
 */
export class FlagdHttpClient implements FlagClient {
  private snapshot: SnapshotFlagClient;

  constructor(
    private flagdUrl: string,
    snapshotJson = "{}",
    private timeoutMs = 200,
    /**
     * Called with the variant flagd served, so a flag used as an experiment
     * can be recorded: `(e) => s10.event("experiment.exposure", { experiment:
     * e.flag, variant: e.variant, forced: false }, { distinctId: e.context?.targetingKey })`.
     */
    private onEvaluation?: (e: FlagEvaluation) => void,
  ) {
    this.snapshot = new SnapshotFlagClient(snapshotJson);
  }

  private async evaluate<T>(
    flag: string,
    type: "boolean" | "string" | "number",
    defaultValue: T,
    context?: EvaluationContext,
  ): Promise<T> {
    try {
      const controller = new AbortController();
      const timer = setTimeout(() => controller.abort(), this.timeoutMs);
      const res = await fetch(
        `${this.flagdUrl}/schema.v1.Service/${FLAGD_METHOD[type]}`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ flagKey: flag, context: context ?? {} }),
          signal: controller.signal,
        },
      );
      clearTimeout(timer);
      // An error status is flagd being unavailable as much as a timeout is:
      // fall through to the snapshot rather than the caller's default.
      // Except 404: flagd answering that it has no such flag.
      // A proxy's 404 for a missing route is an outage like any other.
      if (res.status === 404) {
        const body = (await res.json().catch(() => null)) as { code?: string } | null;
        if (body?.code === "not_found") return defaultValue;
      }
      if (!res.ok) throw new Error(`flagd ${res.status}`);
      const data = (await res.json()) as { value?: T; variant?: string; reason?: string };
      const value = typeof data.value === type ? (data.value as T) : defaultValue;
      if (this.onEvaluation && data.variant) {
        try {
          this.onEvaluation({ flag, variant: data.variant, reason: data.reason, context });
        } catch {
          // Reporting an exposure must never change what the flag returns.
        }
      }
      return value;
    } catch {
      if (type === "boolean") {
        return this.snapshot.getBooleanValue(flag, defaultValue as boolean) as Promise<T>;
      }
      if (type === "string") {
        return this.snapshot.getStringValue(flag, defaultValue as string) as Promise<T>;
      }
      return this.snapshot.getNumberValue(flag, defaultValue as number) as Promise<T>;
    }
  }

  getBooleanValue(flag: string, defaultValue: boolean, context?: EvaluationContext) {
    return this.evaluate(flag, "boolean", defaultValue, context);
  }

  getStringValue(flag: string, defaultValue: string, context?: EvaluationContext) {
    return this.evaluate(flag, "string", defaultValue, context);
  }

  getNumberValue(flag: string, defaultValue: number, context?: EvaluationContext) {
    return this.evaluate(flag, "number", defaultValue, context);
  }
}

/**
 * Factory. Returns a FlagdHttpClient if FLAGD_URL is set, else SnapshotFlagClient.
 */
export function getClient(opts?: {
  flagdUrl?: string;
  snapshotJson?: string;
  onEvaluation?: (e: FlagEvaluation) => void;
}): FlagClient {
  const url =
    opts?.flagdUrl ??
    (typeof process !== "undefined" ? process.env.FLAGD_URL : undefined);
  if (url) {
    return new FlagdHttpClient(url, opts?.snapshotJson, undefined, opts?.onEvaluation);
  }
  return new SnapshotFlagClient(opts?.snapshotJson ?? "{}");
}
