import { describe, expect, it } from "vitest";
import { createPendingIds } from "./pending-ids";

describe("createPendingIds", () => {
  it("marks only the id that started the request", () => {
    const pending = createPendingIds();

    expect(pending.pending("weekly")).toBe(false);

    pending.begin("weekly");

    expect(pending.pending("weekly")).toBe(true);
    expect(pending.pending("monthly")).toBe(false);
  });

  it("keeps a second in-flight id protected when the first settles", () => {
    const pending = createPendingIds();

    pending.begin("weekly");
    pending.begin("monthly");
    pending.end("weekly");

    expect(pending.pending("weekly")).toBe(false);
    expect(pending.pending("monthly")).toBe(true);
  });

  it("clears an id after repeated begins and ends without affecting others", () => {
    const pending = createPendingIds();

    pending.begin("weekly");
    pending.begin("weekly");
    pending.begin("monthly");
    pending.end("weekly");
    pending.end("weekly");

    // Ids are a set, not a count: the last settle clears the row.
    expect(pending.pending("weekly")).toBe(false);
    expect(pending.pending("monthly")).toBe(true);
  });
});
