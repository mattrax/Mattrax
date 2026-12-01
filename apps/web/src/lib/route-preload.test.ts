import { AccountId, TenantId } from "@mattrax/crypto";
// @vitest-environment happy-dom
import type { Location, RoutePreloadFuncArgs } from "@solidjs/router";
import { beforeEach, describe, expect, it } from "vitest";
import type { MeResponse } from "@mattrax/enterprise-domain/client";
import { recorder } from "../../../../packages/config/testing/recorder.ts";
import { enterpriseKeys } from "./enterprise";
import { queryClient } from "./query-client";
import { preloadAccountPage, preloadPageWithPermissions } from "./route-preload";

const me = {
  account: {
    id: AccountId.fromParam("user-1"),
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    mfaEnabled: false,
    totpEnabled: false,
    passkeyEnabled: false,
    mfaRequired: false,
  },
  tenants: [
    {
      id: TenantId.fromParam("tenant-1"),
      name: "Acme",
      slug: "acme",
      role: "owner",
      roleId: null,
      roleName: "Owner",
      roleKind: "built-in",
      permissions: ["devices.read"],
      logo: null,
      displayName: null,
      brandColor: null,
    },
  ],
} satisfies MeResponse;

const location: Location = {
  pathname: "/t/tenant-1",
  search: "",
  hash: "",
  query: {},
  state: null,
  key: "",
};

const preloadArgs = (
  intent: RoutePreloadFuncArgs["intent"] = "navigate",
): RoutePreloadFuncArgs => ({
  intent,
  params: { tenantId: "tenant-1" },
  location,
});

const accountArgs = (intent: "initial" | "navigate" = "navigate"): RoutePreloadFuncArgs => ({
  intent,
  params: {},
  location,
});

const loadCounter = () => recorder<[], Promise<void>>(async () => undefined);

beforeEach(() => {
  queryClient.clear();
});

describe("permission-gated route preload", () => {
  it("does nothing on the initial document load", async () => {
    queryClient.setQueryData(enterpriseKeys.me(), me);
    const load = loadCounter();

    await preloadPageWithPermissions(preloadArgs("initial"), [
      { permission: "devices.read", load },
    ]);

    expect(load.calls).toHaveLength(0);
  });

  it("waits for the cached membership before warming anything", async () => {
    const load = loadCounter();

    await preloadPageWithPermissions(preloadArgs(), [{ permission: "devices.read", load }]);

    expect(load.calls).toHaveLength(0);
  });

  it("runs only loaders the membership covers", async () => {
    queryClient.setQueryData(enterpriseKeys.me(), me);
    const devices = loadCounter();
    const policies = loadCounter();

    await preloadPageWithPermissions(preloadArgs(), [
      { permission: "devices.read", load: devices },
      { permission: "policies.read", load: policies },
    ]);

    expect(devices.calls).toHaveLength(1);
    expect(policies.calls).toHaveLength(0);
  });

  it("warms detail on hover but waits for the navigation to load bulk collections", async () => {
    queryClient.setQueryData(enterpriseKeys.me(), me);
    const detail = loadCounter();
    const devices = loadCounter();

    await preloadPageWithPermissions(preloadArgs("preload"), [
      { permission: "devices.read", load: detail },
      { permission: "devices.read", skipOnHover: true, load: devices },
    ]);

    expect(detail.calls).toHaveLength(1);
    expect(devices.calls).toHaveLength(0);

    await preloadPageWithPermissions(preloadArgs("navigate"), [
      { permission: "devices.read", skipOnHover: true, load: devices },
    ]);

    expect(devices.calls).toHaveLength(1);
  });

  it("accepts any of a set of permissions for one loader", async () => {
    queryClient.setQueryData(enterpriseKeys.me(), me);
    const onboarding = loadCounter();

    await preloadPageWithPermissions(preloadArgs(), [
      {
        anyPermission: ["groups.write", "devices.read"],
        load: onboarding,
      },
    ]);

    expect(onboarding.calls).toHaveLength(1);
  });
});

describe("account route preload", () => {
  it("only warms once the session shell is cached", async () => {
    const load = loadCounter();

    await preloadAccountPage(accountArgs(), [load]);
    expect(load.calls).toHaveLength(0);

    queryClient.setQueryData(enterpriseKeys.me(), me);
    await preloadAccountPage(accountArgs(), [load]);
    expect(load.calls).toHaveLength(1);
  });
});
