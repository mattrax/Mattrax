import { describe, expect, it } from "vitest";
import {
  compareSemanticVersions,
  createDeploymentUpdateService,
  isUpdateAvailable,
  parseSemanticVersion,
} from "./deploymentUpdate.js";

const manifest = (version: string) =>
  new Response(
    JSON.stringify({
      version,
      releasedAt: "2026-11-30T00:00:00Z",
      notesUrl: "https://github.com/mattrax/Mattrax/releases/tag/v1.5.0",
      image: `ghcr.io/mattrax/mattrax:${version}`,
    }),
    { status: 200, headers: { "content-type": "application/json" } },
  );

describe("semantic version comparison", () => {
  it("parses release tags with a leading v", () => {
    expect(parseSemanticVersion("v1.4.0")).toEqual({
      major: 1,
      minor: 4,
      patch: 0,
      prerelease: [],
    });
  });

  it("orders major, minor and patch", () => {
    expect(compareSemanticVersions("1.4.0", "1.10.0")).toBe(-1);
    expect(compareSemanticVersions("2.0.0", "1.99.99")).toBe(1);
    expect(compareSemanticVersions("1.4.0", "v1.4.0")).toBe(0);
  });

  it("puts prereleases before the matching release", () => {
    expect(compareSemanticVersions("1.4.0-rc.1", "1.4.0")).toBe(-1);
    expect(compareSemanticVersions("1.4.0", "1.4.0-rc.1")).toBe(1);
    expect(compareSemanticVersions("1.4.0-rc.2", "1.4.0-rc.10")).toBe(-1);
    expect(compareSemanticVersions("1.4.0-alpha", "1.4.0-beta")).toBe(-1);
  });

  it("does not treat an equal version as an update", () => {
    expect(isUpdateAvailable("1.4.0", "1.4.0")).toBe(false);
    expect(isUpdateAvailable("1.4.0", "1.5.0")).toBe(true);
    expect(isUpdateAvailable("1.5.0", "1.4.0")).toBe(false);
  });

  it("returns null for an unparseable version", () => {
    expect(compareSemanticVersions("development", "1.4.0")).toBeUndefined();
    expect(isUpdateAvailable("0.0.0", "latest")).toBeNull();
  });

  it("rejects SemVer leading zeros and malformed prereleases", () => {
    expect(parseSemanticVersion("01.4.0")).toBeUndefined();
    expect(parseSemanticVersion("1.04.0")).toBeUndefined();
    expect(parseSemanticVersion("1.4.00")).toBeUndefined();
    expect(parseSemanticVersion("1.4.0-01")).toBeUndefined();
  });

  it("compares long numeric prerelease identifiers without precision loss", () => {
    expect(
      compareSemanticVersions(
        "1.4.0-999999999999999999999999999999",
        "1.4.0-1000000000000000000000000000000",
      ),
    ).toBe(-1);
  });
});

describe("deployment update cache", () => {
  it("serves one upstream request inside the TTL", async () => {
    let now = Date.parse("2026-11-30T00:00:00Z");
    let calls = 0;
    const service = createDeploymentUpdateService({
      current: () => "1.4.0",
      now: () => now,
      fetchImpl: async () => {
        calls += 1;

        return manifest("1.5.0");
      },
    });

    const first = await service.check();
    now += 30 * 60 * 1_000;
    const second = await service.check();

    expect(first.updateAvailable).toBe(true);
    expect(second).toEqual(first);
    expect(calls).toBe(1);
  });

  it("refetches after the TTL and when forced", async () => {
    let now = Date.parse("2026-11-30T00:00:00Z");
    let calls = 0;
    const service = createDeploymentUpdateService({
      current: () => "1.4.0",
      now: () => now,
      fetchImpl: async () => {
        calls += 1;

        return manifest(calls === 1 ? "1.5.0" : "1.6.0");
      },
    });

    await service.check();
    now += 61 * 60 * 1_000;
    const refreshed = await service.check();

    expect(refreshed.latest).toBe("1.6.0");
    expect(calls).toBe(2);

    await service.check({ force: true });

    expect(calls).toBe(3);
  });

  it("keeps the last good answer as stale when a later check fails", async () => {
    let now = Date.parse("2026-11-30T00:00:00Z");
    let fail = false;
    const service = createDeploymentUpdateService({
      current: () => "1.4.0",
      now: () => now,
      fetchImpl: async () => {
        if (fail) throw new Error("offline");

        return manifest("1.5.0");
      },
    });

    const checked = await service.check();
    fail = true;
    now += 2 * 60 * 60 * 1_000;

    const stale = await service.check({ force: true });

    expect(stale.latest).toBe("1.5.0");
    expect(stale.updateAvailable).toBe(true);
    expect(stale.checkedAt).toBe(checked.checkedAt);
    expect(stale.stale).toBe(true);
  });

  it("answers softly when there has never been a successful check", async () => {
    const service = createDeploymentUpdateService({
      current: () => "1.4.0",
      fetchImpl: async () => {
        throw new Error("air-gapped");
      },
    });

    await expect(service.check()).resolves.toEqual({
      current: "1.4.0",
      latest: null,
      updateAvailable: null,
      checkedAt: null,
      stale: true,
      notesUrl: null,
      releasedAt: null,
      image: null,
    });
  });

  it("does not hammer upstream after a failure inside the retry window", async () => {
    let now = Date.parse("2026-11-30T00:00:00Z");
    let calls = 0;
    const service = createDeploymentUpdateService({
      current: () => "1.4.0",
      now: () => now,
      fetchImpl: async () => {
        calls += 1;
        throw new Error("offline");
      },
    });

    await service.check();
    await service.check();
    now += 6 * 60 * 1_000;
    await service.check();

    expect(calls).toBe(2);
  });

  it("returns the manifest notes URL with a successful answer", async () => {
    const service = createDeploymentUpdateService({
      current: () => "1.4.0",
      fetchImpl: async () => manifest("1.5.0"),
    });

    await expect(service.check()).resolves.toMatchObject({
      latest: "1.5.0",
      notesUrl: "https://github.com/mattrax/Mattrax/releases/tag/v1.5.0",
    });
  });

  it("times out an upstream request instead of holding the page", async () => {
    const service = createDeploymentUpdateService({
      current: () => "1.4.0",
      timeoutMs: 5,
      fetchImpl: (_input, init) =>
        new Promise((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () => reject(init.signal?.reason));
        }),
    });

    await expect(service.check()).resolves.toMatchObject({
      latest: null,
      stale: true,
    });
  });

  it("deduplicates concurrent upstream requests", async () => {
    let calls = 0;
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const service = createDeploymentUpdateService({
      current: () => "1.4.0",
      fetchImpl: async () => {
        calls += 1;
        await gate;

        return manifest("1.5.0");
      },
    });

    const first = service.check();
    const second = service.check();

    expect(calls).toBe(1);
    release();
    await expect(Promise.all([first, second])).resolves.toEqual([
      expect.objectContaining({ latest: "1.5.0" }),
      expect.objectContaining({ latest: "1.5.0" }),
    ]);
  });

  it("handles a malformed manifest as a soft failure", async () => {
    const service = createDeploymentUpdateService({
      current: () => "1.4.0",
      fetchImpl: async () => new Response("not json", { status: 200 }),
    });

    await expect(service.check()).resolves.toMatchObject({
      latest: null,
      updateAvailable: null,
      stale: true,
    });
  });
});
