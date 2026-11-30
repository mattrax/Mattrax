import { Effect, Option } from "effect";
import { describe, expect, it } from "vitest";
import { RequiredPermission, UNMAPPED_METHOD_PERMISSION } from "@mattrax/enterprise-identity";
import { wrapServiceErrors } from "@mattrax/enterprise-api";

type SeenPermission = { readonly permission: string; readonly method: string } | null;

/** Reports the permission the dispatch proxy attached, if any. */
const inspect = (..._args: ReadonlyArray<unknown>) =>
  Effect.map(Effect.serviceOption(RequiredPermission), (required): SeenPermission =>
    Option.isSome(required) ? required.value : null,
  );

const service = {
  methodOutsideTheContract: inspect,
  getTenant: inspect,
  me: inspect,
  importTenantCutover: inspect,
};

const wrapped = wrapServiceErrors(service, true);
const unwrappedForPermissions = wrapServiceErrors(service, false);
const request = new Request("https://enterprise.test/api/v1/tenants/tenant-a");

describe("service dispatch permissions", () => {
  it("fails closed for a method with no descriptor", async () => {
    // All known methods are classified, so an unknown name means a method was
    // added without a descriptor. It must be denied by `requireTenant`, not
    // treated like an account/public method that falls back to coarse access.
    await expect(
      Effect.runPromise(wrapped.methodOutsideTheContract(request, "tenant-a")),
    ).resolves.toEqual({
      permission: UNMAPPED_METHOD_PERMISSION,
      method: "methodOutsideTheContract",
    });
  });

  it("attaches the descriptor permission when the tenant is an argument", async () => {
    await expect(Effect.runPromise(wrapped.getTenant(request, "tenant-a"))).resolves.toEqual({
      permission: "tenant.read",
      method: "getTenant",
    });
  });

  it("attaches nothing for account methods", async () => {
    await expect(Effect.runPromise(wrapped.me(request))).resolves.toBeNull();
  });

  it("attaches nothing for methods that resolve the tenant themselves", async () => {
    await expect(
      Effect.runPromise(wrapped.importTenantCutover(request, { targetTenantId: "tenant-a" })),
    ).resolves.toBeNull();
  });

  it("does not classify unknown methods when permissions are off", async () => {
    await expect(
      Effect.runPromise(unwrappedForPermissions.methodOutsideTheContract(request, "tenant-a")),
    ).resolves.toBeNull();
  });
});
