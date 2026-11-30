import { describe, expect, it } from "vitest";
import { describeDeploymentUpdate } from "./deployment-update.js";

const base = {
  current: "1.4.0",
  latest: "1.5.0",
  updateAvailable: true,
  checkedAt: "2026-11-30T00:00:00.000Z",
  stale: false,
  notesUrl: "https://github.com/mattrax/Mattrax/releases/tag/v1.5.0",
  releasedAt: "2026-11-30T00:00:00Z",
  image: "ghcr.io/mattrax/mattrax:1.5.0",
} as const;

describe("About update state", () => {
  it("reports an available update", () => {
    expect(describeDeploymentUpdate(base, { pending: false, failed: false })).toEqual({
      label: "Update available: 1.5.0",
      tone: "update",
    });
  });

  it("marks a last-known answer as stale", () => {
    expect(
      describeDeploymentUpdate({ ...base, stale: true }, { pending: false, failed: false }).label,
    ).toBe("Update available: 1.5.0 (last known)");
  });

  it("reports the deployment as up to date", () => {
    expect(
      describeDeploymentUpdate(
        { ...base, latest: "1.4.0", updateAvailable: false },
        { pending: false, failed: false },
      ),
    ).toEqual({ label: "This deployment is up to date.", tone: "current" });
  });

  it("qualifies a stale up-to-date answer", () => {
    expect(
      describeDeploymentUpdate(
        { ...base, latest: "1.4.0", updateAvailable: false, stale: true },
        { pending: false, failed: true },
      ),
    ).toEqual({ label: "This deployment is up to date. (last known)", tone: "current" });
  });

  it("treats a missing latest version as a soft could-not-check", () => {
    expect(
      describeDeploymentUpdate(
        {
          ...base,
          latest: null,
          updateAvailable: null,
          checkedAt: null,
          stale: true,
          notesUrl: null,
          releasedAt: null,
          image: null,
        },
        { pending: false, failed: true },
      ),
    ).toEqual({ label: "Could not check for updates.", tone: "error" });
  });

  it("shows progress while the button is checking", () => {
    expect(describeDeploymentUpdate(base, { pending: true, failed: false })).toEqual({
      label: "Checking for updates…",
      tone: "muted",
    });
  });

  it("never shows an error page when no result has arrived", () => {
    expect(describeDeploymentUpdate(undefined, { pending: false, failed: false })).toEqual({
      label: "Checking for updates…",
      tone: "muted",
    });
    expect(describeDeploymentUpdate(undefined, { pending: false, failed: true })).toEqual({
      label: "Could not check for updates.",
      tone: "error",
    });
  });
});
