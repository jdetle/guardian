import { describe, expect, test } from "bun:test";

import { find } from "./finder";
import { SCREENS, screenHref } from "./nav";

const tenants = [{ id: "rust-blog", name: "jdetle.com" }, { id: "guardian", name: "guardian" }];

describe("find", () => {
  test("offers every screen before anything is typed", () => {
    const rows = find("", tenants, "operator");
    expect(rows.filter((r) => r.group === "Go to")).toHaveLength(SCREENS.length);
  });

  test("puts the screen whose name starts with the text first", () => {
    expect(find("ret", tenants, "operator")[0].label).toBe("Retention");
    expect(find("bug", tenants, "operator")[0].label).toBe("Bugs");
  });

  test("finds a site by its name and by its id", () => {
    for (const text of ["jdetle", "rust-blog"]) {
      const site = find(text, tenants, "operator").find((r) => r.group === "Sites");
      expect(site?.act).toEqual({ kind: "scope", set: { tenant: "rust-blog" } });
    }
  });

  test("a pasted id opens its trace, before any other match", () => {
    const rows = find(" 4bf92f3577b34da6a3ce929d0e0e4736 ", tenants, "operator");
    expect(rows[0].act).toEqual({ kind: "open", href: "/bug", set: { trace: "4bf92f3577b34da6a3ce929d0e0e4736" } });
    expect(find("performance-page", tenants, "operator").some((r) => r.id === "trace")).toBe(false);
  });

  test("a viewer is not offered a screen or a scope it cannot open", () => {
    const rows = find("", tenants, "viewer");
    expect(rows.some((r) => r.label === "Admin" || r.label === "All tenants")).toBe(false);
  });
});

describe("the screen list", () => {
  test("has one address, one name and one key for each screen", () => {
    for (const field of ["href", "label", "key"] as const) {
      const values = SCREENS.map((s) => s[field]).filter(Boolean);
      expect(new Set(values).size).toBe(values.length);
    }
  });

  test("keeps the scope and drops a screen's own filters", () => {
    const now = new URLSearchParams("tenant=rust-blog&win=7d&fsteps=a,b");
    expect(screenHref(now, "/bug")).toBe("/bug?tenant=rust-blog&win=7d");
  });
});
