import { readFileSync, readdirSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { OpenApi } from "effect/http-api";
import { describe, expect, it } from "vitest";
import {
  BUILT_IN_ROLE_PERMISSIONS,
  BUILT_IN_TENANT_ROLES,
  PERMISSIONS,
  PERMISSION_GROUPS,
  enterpriseApiRoot,
} from "@mattrax/enterprise-domain";
import type { EnterpriseApiMethod } from "@mattrax/enterprise-domain";
import { DISPATCH_DESCRIPTORS } from "@mattrax/enterprise-identity";

/**
 * #1019 removed scope tags as a product concept. This suite locks in the
 * contract-level removal: no production module may read the dormant
 * compatibility tables, and no permission, built-in role or route may expose
 * the feature again.
 *
 * The physical tables stay for one release so a rolling deployment can finish
 * while the previous Worker still joins `member_scope_tag`; the only allowed
 * reference is therefore the schema definition itself.
 */

const repoRoot = join(import.meta.dirname, "../../..");

const compatibilitySchema = join(repoRoot, "packages/enterprise-core/src/schema.ts");

const productionSourceFiles = (): ReadonlyArray<string> => {
  const files: string[] = [];

  const visit = (directory: string) => {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
      if (entry.name === "node_modules" || entry.name === "dist" || entry.name === ".cloudflare")
        continue;

      const path = join(directory, entry.name);

      if (entry.isDirectory()) {
        visit(path);
        continue;
      }

      if (!/\.[cm]?[jt]sx?$/.test(entry.name)) continue;
      if (!path.split(sep).includes("src")) continue;

      files.push(path);
    }
  };

  for (const root of ["packages", "apps"]) visit(join(repoRoot, root));

  return files;
};

const scopeTagReference = /scope[_-]?tag/i;

describe("scope tag product removal", () => {
  it("is not referenced by any production module except the dormant schema", () => {
    const offenders = productionSourceFiles()
      .filter(
        (file) => file !== compatibilitySchema && scopeTagReference.test(readFileSync(file, "utf8")),
      )
      .map((file) => relative(repoRoot, file))
      .sort();

    expect(offenders).toEqual([]);
  });

  it("publishes neither permission in the catalogue or any built-in role", () => {
    expect(PERMISSIONS).not.toContain("scope_tags.read");
    expect(PERMISSIONS).not.toContain("scope_tags.write");

    const grouped = PERMISSION_GROUPS.flatMap((group) =>
      group.permissions.map((permission) => permission.id),
    );

    expect(grouped).not.toContain("scope_tags.read");
    expect(grouped).not.toContain("scope_tags.write");

    for (const role of BUILT_IN_TENANT_ROLES) {
      const permissions = BUILT_IN_ROLE_PERMISSIONS[role];

      expect(permissions, role).not.toContain("scope_tags.read");
      expect(permissions, role).not.toContain("scope_tags.write");
    }
  });

  it("has no scope tag route in the typed contract, dispatch table or OpenAPI document", () => {
    // Compile-time proof: restoring any removed identifier would make this
    // Extracted union non-empty and fail the assignment below.
    type RemovedRoute = Extract<
      EnterpriseApiMethod,
      | "listScopeTags"
      | "createScopeTag"
      | "patchScopeTag"
      | "deleteScopeTag"
      | "listScopeTagAssignments"
      | "setScopeTagAssignments"
      | "setMemberScopeTags"
    >;
    const removedRoutesAreAbsent: [RemovedRoute] extends [never] ? true : false = true;

    expect(removedRoutesAreAbsent).toBe(true);

    const contractMethods = Object.values(enterpriseApiRoot.groups).flatMap((group) =>
      Object.keys(group.endpoints),
    );

    expect(contractMethods.filter((method) => scopeTagReference.test(method))).toEqual([]);
    expect(Object.keys(DISPATCH_DESCRIPTORS).filter((method) => scopeTagReference.test(method))).toEqual(
      [],
    );

    const openApi = OpenApi.fromApi(enterpriseApiRoot);

    expect(Object.keys(openApi.paths).filter((path) => scopeTagReference.test(path))).toEqual([]);
    expect(JSON.stringify(openApi)).not.toMatch(scopeTagReference);
  });
});
