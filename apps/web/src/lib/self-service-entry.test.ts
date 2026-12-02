import { describe, expect, it } from "vitest";
import {
  selfServiceEntryCopy,
  selfServiceEntryPath,
  selfServicePlatformLabel,
  selfServiceSignInHref,
} from "./self-service-entry";

describe("self-service entry route", () => {
  it("addresses the tenant by its published slug", () => {
    expect(selfServiceEntryPath("acme")).toBe("/self-service/acme");
    expect(selfServiceEntryPath("acme labs")).toBe("/self-service/acme%20labs");
  });

  it("returns the visitor to the same portal after signing in", () => {
    expect(selfServiceSignInHref("acme")).toBe("/login?returnTo=%2Fself-service%2Facme");
  });

  it("distinguishes disabled from unavailable without revealing directory state", () => {
    expect(selfServiceEntryCopy("not_enabled").title).toBe("Self Service is not switched on");
    expect(selfServiceEntryCopy("unavailable").title).toBe("Self Service is not available to you");
    expect(selfServiceEntryCopy("unavailable").description).toContain("administrator");
    expect(selfServiceEntryCopy("ok").title).toBe("Self Service");
  });

  it("keeps platform labels identical to the dashboard portal", () => {
    expect(selfServicePlatformLabel("apple")).toBe("Apple");
    expect(selfServicePlatformLabel("win")).toBe("Windows");
    expect(selfServicePlatformLabel("android")).toBe("Android");
  });
});
