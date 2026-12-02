import { describe, expect, it } from "vitest";
import { deviceBucket, platformBucket } from "../src/Policy/dashboardQuery.ts";

describe("dashboard platform buckets", () => {
  it("counts an Apple Watch separately from other Apple devices", () => {
    expect(platformBucket("apple", { model: "Watch6,1", osEdition: "watchOS" })).toBe(
      "Apple Watch",
    );
    expect(
      deviceBucket(
        {
          proto: "apple",
          model: "Watch7,4",
          osEdition: "watchOS",
          status: "enrolled",
        },
        "platform",
        null,
      ),
    ).toBe("Apple Watch");
  });

  it("leaves an iPhone or Mac in the Apple bucket", () => {
    expect(platformBucket("apple", { model: "iPhone16,1", osEdition: "iOS" })).toBe("Apple");
    expect(platformBucket("apple", { model: "MacBookPro18,2", osEdition: "macOS" })).toBe("Apple");
    expect(platformBucket("win", { model: "Watch6,1" })).toBe("Windows");
  });
});
