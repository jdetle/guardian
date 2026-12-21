import { createHmac } from "node:crypto";

/** One server-controlled public operation per instance. Rebuild on revision changes. */
export interface AnswerScope {
  tenant: string;
  environment: string;
  application: string;
  operation: string;
  audience: string;
  policy: string;
  promptVersion: string;
  sourceVersion: string;
  provider: string;
  modelSnapshot: string;
  locale: string;
  outputSchema: string;
}

export interface AnswerRequest {
  /** Exact serialized provider input, including ordered messages and generation settings. */
  input: string;
  /** Only the literal true opts into reuse. Never take this flag from a browser. */
  publicReadOnly: boolean;
}

export type AnswerDecision = "exact" | "miss" | "wait" | "bypass" | "error";
export interface AnswerCacheOptions {
  scope: AnswerScope;
  key: Uint8Array;
  ttlMs: number;
  capacity: number;
  /** Re-evaluated at publication and delivery. Only validated public answers may pass. */
  approve: (input: string, answer: string) => boolean;
  /** Must enforce the application's authorization and spend limits on every call. */
  generate: (input: string, signal: AbortSignal) => Promise<string>;
  /** Optional read-through from a trusted, immutable, revision-scoped cache. */
  lookup?: (
    digest: string,
    signal: AbortSignal,
  ) => Promise<{ answer: string; expiresAt: number } | undefined>;
  timeoutMs?: number;
  lookupTimeoutMs?: number;
  onDecision?: (decision: AnswerDecision, lookupMs: number) => void;
}

type Entry = { answer: string; expiresAt: number };
type Flight = {
  result: Promise<{
    answer: string;
    decision: "exact" | "miss";
    published?: Entry;
  }>;
};

function positive(value: number, max: number) {
  if (!Number.isSafeInteger(value) || value < 1 || value > max)
    throw new RangeError("Invalid cache limit");
  return value;
}

async function bounded<T>(
  ms: number,
  run: (signal: AbortSignal) => Promise<T>,
): Promise<T> {
  const controller = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const deadline = new Promise<never>((_, reject) => {
      timer = setTimeout(() => {
        reject(new Error("S10 answer deadline exceeded"));
        controller.abort();
      }, ms);
    });
    return await Promise.race([run(controller.signal), deadline]);
  } finally {
    clearTimeout(timer);
  }
}

export class AnswerCache {
  readonly #options: AnswerCacheOptions;
  readonly #prefix: string;
  readonly #timeout: number;
  readonly #lookupTimeout: number;
  readonly #entries = new Map<string, Entry>();
  readonly #pending = new Map<string, Flight>();
  #enabled = true;
  #readThrough = true;

  constructor(options: AnswerCacheOptions) {
    const s = options.scope;
    const scope = [
      s.tenant,
      s.environment,
      s.application,
      s.operation,
      s.audience,
      s.policy,
      s.promptVersion,
      s.sourceVersion,
      s.provider,
      s.modelSnapshot,
      s.locale,
      s.outputSchema,
    ];
    if (
      scope.some((x) => typeof x !== "string" || !x.trim() || x.length > 256) ||
      !(options.key instanceof Uint8Array) ||
      options.key.length < 32 ||
      typeof options.approve !== "function" ||
      typeof options.generate !== "function"
    ) {
      throw new TypeError("Incomplete public answer policy");
    }
    this.#prefix = JSON.stringify(["s10.answer.v1", ...scope]);
    this.#options = { ...options, key: new Uint8Array(options.key) };
    positive(options.capacity, 100000);
    positive(options.ttlMs, 86400000);
    this.#timeout = positive(options.timeoutMs ?? 30000, 300000);
    this.#lookupTimeout = positive(options.lookupTimeoutMs ?? 100, 5000);
  }

  /** Local index key for the audit exporter. Never use as a telemetry label. */
  digest(input: string): string {
    if (typeof input !== "string")
      throw new TypeError("Expected serialized request");
    return createHmac("sha256", this.#options.key)
      .update(this.#prefix)
      .update(JSON.stringify(input))
      .digest("hex");
  }

  /** Invalidate all entries and detach outstanding fills. Rotate the scope to re-enable imports. */
  invalidate(): void {
    this.#entries.clear();
    this.#pending.clear();
    this.#readThrough = false;
  }

  disable(): void {
    this.#enabled = false;
    this.invalidate();
  }

  #accepted(input: string, answer: string): boolean {
    try {
      return (
        typeof answer === "string" &&
        answer.trim().length > 0 &&
        Buffer.byteLength(answer) <= 65536 &&
        this.#options.approve(input, answer) === true
      );
    } catch {
      return false;
    }
  }

  #generate(input: string) {
    return bounded(this.#timeout, (signal) =>
      this.#options.generate(input, signal),
    );
  }

  async #fill(
    key: string,
    input: string,
    flight: Flight,
    beforeGenerate: () => void,
  ) {
    const { lookup, capacity, ttlMs } = this.#options;
    let entry: Entry | undefined;
    if (this.#readThrough && lookup) {
      try {
        const hit = await bounded(this.#lookupTimeout, (signal) =>
          lookup(key, signal),
        );
        if (
          hit &&
          Number.isSafeInteger(hit.expiresAt) &&
          hit.expiresAt > Date.now() &&
          this.#accepted(input, hit.answer)
        ) {
          entry = {
            answer: hit.answer,
            expiresAt: Math.min(hit.expiresAt, Date.now() + ttlMs),
          };
        }
      } catch {
        // A cache outage does not grant permission to spend. The caller's normal gate still runs.
      }
    }
    if (this.#pending.get(key) !== flight)
      throw new Error("S10 answer policy changed");
    const decision = entry ? ("exact" as const) : ("miss" as const);
    if (!entry) beforeGenerate();
    const answer = entry ? entry.answer : await this.#generate(input);
    if (!entry && this.#accepted(input, answer))
      entry = { answer, expiresAt: Date.now() + ttlMs };
    if (
      entry &&
      this.#pending.get(key) === flight &&
      entry.expiresAt > Date.now()
    ) {
      if (this.#entries.size >= capacity) {
        const oldest = this.#entries.keys().next();
        if (!oldest.done) this.#entries.delete(oldest.value);
      }
      this.#entries.set(key, entry);
      return { answer, decision, published: entry };
    }
    return { answer, decision };
  }

  async answer({ input, publicReadOnly }: AnswerRequest): Promise<string> {
    const start = performance.now();
    let decision: AnswerDecision = "error";
    let lookupMs: number | undefined;
    try {
      if (typeof input !== "string")
        throw new TypeError("Expected serialized request");
      if (
        !this.#enabled ||
        publicReadOnly !== true ||
        !input.trim() ||
        Buffer.byteLength(input) > 262144
      ) {
        decision = "bypass";
        lookupMs = Math.round(performance.now() - start);
        return await this.#generate(input);
      }
      const key = this.digest(input);
      const hit = this.#entries.get(key);
      if (hit) {
        if (
          hit.expiresAt > Date.now() &&
          this.#accepted(input, hit.answer) &&
          this.#entries.get(key) === hit &&
          hit.expiresAt > Date.now()
        ) {
          this.#entries.delete(key);
          this.#entries.set(key, hit);
          decision = "exact";
          return hit.answer;
        }
        this.#entries.delete(key);
      }
      const pending = this.#pending.get(key);
      if (pending) {
        const { published } = await pending.result;
        if (
          !published ||
          published.expiresAt <= Date.now() ||
          !this.#accepted(input, published.answer) ||
          this.#entries.get(key) !== published
        ) {
          throw new Error("S10 shared answer unavailable");
        }
        decision = "wait";
        return published.answer;
      }
      if (this.#pending.size >= this.#options.capacity) {
        decision = "bypass";
        lookupMs = Math.round(performance.now() - start);
        return await this.#generate(input);
      }
      const flight: Flight = {
        result: Promise.resolve().then(() =>
          this.#fill(key, input, flight, () => {
            lookupMs = Math.round(performance.now() - start);
          }),
        ),
      };
      this.#pending.set(key, flight);
      try {
        const result = await flight.result;
        if (this.#pending.get(key) !== flight)
          throw new Error("S10 answer policy changed");
        if (
          result.decision === "exact" &&
          (!result.published ||
            !this.#accepted(input, result.answer) ||
            this.#entries.get(key) !== result.published ||
            result.published.expiresAt <= Date.now())
        )
          throw new Error("S10 cached answer unavailable");
        decision = result.decision;
        return result.answer;
      } finally {
        if (this.#pending.get(key) === flight) this.#pending.delete(key);
      }
    } finally {
      try {
        void Promise.resolve(
          this.#options.onDecision?.(
            decision,
            lookupMs ?? Math.round(performance.now() - start),
          ),
        ).catch(() => {});
      } catch {
        // Telemetry is best effort.
      }
    }
  }
}
