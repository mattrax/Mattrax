import { describe, expect, it } from "vitest";
import { listRestrictedSoftwareViolations } from "../src/Policy/restrictedSoftware.ts";
import { runEffect } from "./helpers.js";
import { makeTrackedDb, rule, violation } from "./restrictedSoftwareFixtures.js";

describe("restricted software violation summary", () => {
  it("uses grouped counts instead of loading the whole history", async () => {
    const history = Array.from({ length: 600 }, (_, index) =>
      violation({ id: `violation-${index}`, deviceId: `device-${index + 1}` }),
    );
    const { db, selects } = makeTrackedDb({
      restricted_software: [rule()],
      restricted_software_violation: history,
    });

    const result = await runEffect(listRestrictedSoftwareViolations(db, "org-1"));

    expect(result.violations).toHaveLength(500);
    expect(result.summary).toMatchObject({ open: 600, resolved: 0, enforced: 0 });
    // One capped page plus two grouped counts. The summary reads return one row
    // per distinct status/enforcement state, never the 600-row history.
    const reads = selects
      .filter((select) => select.table === "restricted_software_violation")
      .map((select) => select.rows.length)
      .sort((left, right) => left - right);

    expect(reads).toEqual([1, 1, 500]);
  });
});
