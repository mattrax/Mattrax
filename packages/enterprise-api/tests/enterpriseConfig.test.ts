import { describe, expect, it } from "vitest";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import { makeDb, schema } from "./helpers.js";

describe("enterprise service assembly", () => {
  it("requires a storage group at compile time", () => {
    const assembleWithoutStorage = () =>
      // @ts-expect-error every deployment must provide the storage group.
      createEnterpriseService({
        deployment: { mode: "test", origin: "https://enterprise.test" },
        database: { db: makeDb(), schema },
        auth: { mode: "test", service: {} as never },
      });

    expect(assembleWithoutStorage).toBeTypeOf("function");
  });

  it("keeps the required deployment groups explicit in the type", () => {
    const keys: ReadonlyArray<keyof Parameters<typeof createEnterpriseService>[0]> = [
      "deployment",
      "database",
      "auth",
      "storage",
    ];

    expect(keys).toHaveLength(4);
  });
});
