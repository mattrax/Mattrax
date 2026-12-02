import { describe, expect, it } from "vitest";
import { AUTH_API_METHODS, enterpriseApiRoot } from "@mattrax/enterprise-domain";
import type { DispatchDescriptor, DispatchMethod, TenantPlacement } from "../src/index.js";
import {
  DISPATCH_DESCRIPTORS,
  descriptorForMethod,
  isAccountMethod,
  isPublicMethod,
  permissionForMethod,
  RAW_ROUTE_METHODS,
  tenantIdForDispatch,
  UNMAPPED_METHOD_PERMISSION,
} from "../src/index.js";
import { PREVIOUS_METHOD_PERMISSIONS } from "./fixtures/methodPermissions.js";

const previousPermissions = new Map<string, unknown>(Object.entries(PREVIOUS_METHOD_PERMISSIONS));

/** Every operation the shared REST contract exposes. */
const contractMethods = (): ReadonlyArray<string> => {
  const methods = new Set<string>();

  for (const group of Object.values(enterpriseApiRoot.groups))
    for (const method of Object.keys(group.endpoints)) methods.add(method);

  return [...methods].sort();
};

const descriptorFor = (method: string): DispatchDescriptor => {
  const descriptor = descriptorForMethod(method);

  if (!descriptor) throw new Error(`Missing dispatch descriptor for ${method}`);

  return descriptor;
};

describe("dispatch descriptors", () => {
  it("covers every contract method and preserves the previous permission mapping", () => {
    const methods = contractMethods();

    expect(methods.length).toBeGreaterThan(300);

    for (const method of methods) {
      expect(descriptorForMethod(method), method).toBeDefined();
      expect(permissionForMethod(method), method).not.toBe(UNMAPPED_METHOD_PERMISSION);
      expect(previousPermissions.has(method), method).toBe(true);
      expect(previousPermissions.get(method) ?? null, method).toBe(
        permissionForMethod(method) ?? null,
      );
    }

    // A descriptor for a method the contract no longer has is dead authorisation
    // surface: it would let a removed endpoint keep a permission assignment.
    expect([...previousPermissions.keys()].sort()).toEqual(methods);
  });

  it("derives account and public scopes from the descriptors", () => {
    for (const method of contractMethods()) {
      const descriptor = descriptorFor(method);

      if (descriptor.scope === "tenant") {
        expect(descriptor.permission, method).not.toBeNull();
        expect(permissionForMethod(method), method).toBe(descriptor.permission);
        expect(isAccountMethod(method), method).toBe(false);
        expect(isPublicMethod(method), method).toBe(false);
      } else {
        expect(descriptor.permission, method).toBeNull();
        expect(descriptor.tenant, method).toBe("none");
        expect(permissionForMethod(method), method).toBeUndefined();
        expect(isAccountMethod(method), method).toBe(descriptor.scope === "account");
        expect(isPublicMethod(method), method).toBe(descriptor.scope === "public");
      }
    }
  });

  it("classifies the tenant-scoped ownership-transfer cancellation", () => {
    // Main moved the endpoint under /v1/tenants/:tenantId and its handler now
    // calls requireTenant(..., "read"), so it is not a public method.
    expect(DISPATCH_DESCRIPTORS.cancelTenantOwnershipTransfer).toEqual({
      scope: "tenant",
      permission: "tenant.read",
      tenant: { argument: 1 },
    });
  });

  it("treats the end-user portal as a session-only account surface", () => {
    for (const method of [
      "getSelfServiceEntry",
      "installSelfServiceEntryApplication",
      "runSelfServiceEntryScript",
    ] as const) {
      expect(DISPATCH_DESCRIPTORS[method]).toEqual({
        scope: "account",
        permission: null,
        tenant: "none",
      });
      expect(permissionForMethod(method)).toBeUndefined();
      expect(isAccountMethod(method)).toBe(true);
      expect(isPublicMethod(method)).toBe(false);
    }
  });

  it("declares the methods whose tenant is not the second argument", () => {
    expect(DISPATCH_DESCRIPTORS.getAdeEnrollmentProfile.tenant).toBe("none");
    expect(DISPATCH_DESCRIPTORS.getAppleEnrollmentProfile.tenant).toBe("none");
    expect(DISPATCH_DESCRIPTORS.importTenant.tenant).toBe("none");
    // These handlers resolve payload.targetTenantId and call requireTenant
    // themselves, so the proxy must not attach a method permission to a
    // different (possibly attacker-chosen) argument.
    expect(DISPATCH_DESCRIPTORS.importTenantCutover.tenant).toBe("manual");
    expect(DISPATCH_DESCRIPTORS.previewTenantCutover.tenant).toBe("manual");
  });

  it("has exactly one descriptor per contract or raw-route method", () => {
    expect(Object.keys(DISPATCH_DESCRIPTORS).sort()).toEqual(
      [...contractMethods(), ...RAW_ROUTE_METHODS].sort(),
    );
  });

  it("keeps the explicit auth method list equal to the served auth group", () => {
    expect([...AUTH_API_METHODS].sort()).toEqual(
      Object.keys(enterpriseApiRoot.groups.auth.endpoints).sort(),
    );
  });

  it("fails closed for a method the table does not know", () => {
    expect(descriptorForMethod("aMethodThatDoesNotExist")).toBeUndefined();
    expect(permissionForMethod("aMethodThatDoesNotExist")).toBe(UNMAPPED_METHOD_PERMISSION);
    expect(isAccountMethod("aMethodThatDoesNotExist")).toBe(false);
    expect(isPublicMethod("aMethodThatDoesNotExist")).toBe(false);
  });
});

describe("tenant extraction", () => {
  const request = new Request("https://enterprise.test/api/v1/tenants/tenant-a/devices");

  const descriptor = (tenant: TenantPlacement): DispatchDescriptor => ({
    scope: "tenant",
    permission: "devices.read",
    tenant,
  });

  it("reads the declared positional argument", () => {
    expect(tenantIdForDispatch(descriptor({ argument: 1 }), [request, "tenant-a"])).toBe(
      "tenant-a",
    );
    expect(tenantIdForDispatch(descriptor({ argument: 1 }), [request, 42])).toBeUndefined();
    expect(tenantIdForDispatch(descriptor({ argument: 1 }), [request])).toBeUndefined();
  });

  it("reads nowhere else when the tenant sits at another index", () => {
    const placement = { argument: 2 } as const;

    expect(tenantIdForDispatch(descriptor(placement), [request, "tenant-a", "tenant-b"])).toBe(
      "tenant-b",
    );
    // The old heuristic took any string at index 1; this proves the rule is the
    // declared index rather than the argument's runtime type.
    expect(tenantIdForDispatch(descriptor(placement), [request, "tenant-a"])).toBeUndefined();
  });

  it("never infers a tenant for none or manual placements", () => {
    expect(tenantIdForDispatch(descriptor("none"), [request, "tenant-a"])).toBeUndefined();
    expect(tenantIdForDispatch(descriptor("manual"), [request, "tenant-a"])).toBeUndefined();
  });
});

/**
 * Compile-time proofs. These values are never inspected at runtime; the test
 * runner only requires the compiler to accept everything they do not mark.
 */
const { getTenant: _getTenant, ...tableMissingGetTenant } = DISPATCH_DESCRIPTORS;

const completeTable: Record<DispatchMethod, DispatchDescriptor> = DISPATCH_DESCRIPTORS;

// @ts-expect-error -- a table missing a method does not satisfy the contract
const missingMethodProof: Record<DispatchMethod, DispatchDescriptor> = tableMissingGetTenant;

const wrongPermission: DispatchDescriptor = {
  scope: "tenant",
  // @ts-expect-error -- a permission outside the catalogue is rejected
  permission: "devices.teleport",
  tenant: { argument: 1 },
};

const renamedMethodTable: Record<DispatchMethod, DispatchDescriptor> = {
  ...DISPATCH_DESCRIPTORS,
  // @ts-expect-error -- a renamed method cannot be added to the closed table
  aMethodThatDoesNotExist: { scope: "public", permission: null, tenant: "none" },
};

const unknownPlacement: DispatchDescriptor = {
  scope: "tenant",
  permission: "devices.read",
  // @ts-expect-error -- a tenant placement kind the proxy does not understand is rejected
  tenant: "request",
};

void completeTable;
void missingMethodProof;
void wrongPermission;
void renamedMethodTable;
void unknownPlacement;
void _getTenant;

it("compiles the exhaustive table type assertions", () => {
  expect(true).toBe(true);
});
