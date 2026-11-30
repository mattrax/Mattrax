import { describe, expect, it } from "vitest";
import { Effect } from "effect";
import { directApns } from "./apns.js";

describe("self-hosted APNs transport", () => {
  it("uses direct HTTP/2 delivery rather than the hosted relay", () => {
    expect(directApns()).toMatchObject({ transport: "node", available: true });
  });

  it("requires per-tenant credentials instead of carrying a deployment default", async () => {
    const error = await Effect.runPromise(
      Effect.flip(
        directApns().push({
          pushToken: "token",
          pushMagic: "magic",
          topic: "com.apple.mgmt.External.tenant",
        }),
      ),
    );

    expect(error.message).toContain("certificate");
  });
});
