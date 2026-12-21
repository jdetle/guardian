import { test, expect } from "bun:test";
import { taskEnvelope, type TaskSignal } from "../task";
import rows from "../../../../services/s10/s10-rust/tests/task.json";

test("10,000 task sequences use only versioned fields", () => {
  for (let i = 0; i < 10000; i++) {
    let cost = 0, net = 0;
    for (const row of rows) {
      const signal = { task:"t"+i, operation:"faq", prompt_version:"v1", prompt:"PRIVATE", ...row };
      const {attributes:a, measurements:m} = taskEnvelope(signal as TaskSignal);
      expect(a!["ai.contract"]).toBe("1");
      expect(JSON.stringify(a)).not.toContain("PRIVATE");
      cost += m!.usd_micros ?? 0;
      net += (m!.amount_minor ?? 0) * (a!["ai.direction"]==="refund" ? -1 : 1);
    }
    expect([cost,net]).toEqual([200,300]);
  }
});
test("reject invalid billing and unsupported names", () => {
  for (const bad of [{usd_micros:-1},{read_tokens:NaN},{output_tokens:1.1},{name:"unsafe"},{task:"a b"}]) {
    expect(() => taskEnvelope({task:"t",operation:"faq",prompt_version:"v1", ...rows[2], ...bad} as TaskSignal)).toThrow();
  }
});
