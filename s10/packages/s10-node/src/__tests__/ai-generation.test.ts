import { expect, test } from "bun:test";
import { createS10Node } from "../index";

const fixtures = [
  ["usage_limit", 400, "You have reached your specified API usage limits."],
  ["context_overflow", 400, "prompt is too long: 90001 tokens"],
  ["invalid_tool_schema", 400, "tools.0.input_schema: invalid type"],
  ["unsupported_option", 400, "Unsupported parameter for this model"],
  ["unknown", 400, "unrecognized rejection"],
  ["stream_disconnect", undefined, "socket closed"],
] as const;

for (const [reason, status, message] of fixtures) {
  test(
    "serialized generation classifies " + reason + " without capturing content",
    async () => {
      const client = createS10Node({
        ingestUrl: "https://example.invalid",
        key: "fake",
        flushIntervalMs: 0,
        resource: { service_version: "release-a" },
      });
      const scope = client.createRequestScope("trace-123");
      scope.generation({
        provider: "example",
        model: "test-model",
        operation: "planner",
        operationId: "op1",
        attempt: 1,
        outcome: "failure",
        startTime: 100,
        endTime: 300,
        trace: { span_id: "span-123" },
        failure: {
          stage: status ? "request" : "stream",
          disposition: "fail",
          error: {
            status,
            code: "ECONNRESET",
            headers: { Authorization: "secret-key" },
            error: {
              error: {
                type: "invalid_request_error",
                message: message + " secret-input",
              },
            },
          },
        },
        ...{
          prompt: "secret-prompt",
          completion: "secret-output",
          tools: [{ arguments: "secret-args" }],
        },
      });
      const [env] = scope.peekQueue();
      expect(env.kind).toBe("span");
      expect(env.name).toBe("ai.generation");
      expect(env.trace_context).toEqual({
        trace_id: "trace-123",
        span_id: "span-123",
      });
      expect(env.attributes?.["ai.failure.reason"]).toBe(reason);
      expect(env.attributes?.["ai.failure.http_status"]).toBe(status);
      expect(env.resource?.service_version).toBe("release-a");
      expect(JSON.stringify(env)).not.toContain("secret");
    },
  );
}
