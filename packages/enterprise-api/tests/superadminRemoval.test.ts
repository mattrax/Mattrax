import { readFileSync, readdirSync } from "node:fs";
import { join, relative, sep } from "node:path";
import { Effect } from "effect";
import { OpenApi } from "effect/http-api";
import { describe, expect, it } from "vitest";
import { createEnterpriseService } from "@mattrax/enterprise-api";
import {
  EnterpriseNotFound,
  PERMISSIONS,
  enterpriseApiRoot,
} from "@mattrax/enterprise-domain";
import type { EnterpriseApiMethod, MeResponse } from "@mattrax/enterprise-domain";
import { DISPATCH_DESCRIPTORS } from "@mattrax/enterprise-identity";
import {
  makeDb,
  makeTestEnterpriseConfig,
  makeTestR2,
  request,
  runEffect,
  schema,
} from "./helpers.js";

/**
 * #1056 removed the platform superadmin role. This suite locks in the removal:
 * no production module may grant or read platform-wide authority, and no
 * permission, route or environment variable may expose it again.
 *
 * The physical `account.superadmin` column stays for one release because deploy
 * migrations run before the new Worker serves traffic, so the previous Worker
 * may still reference it. The only allowed reference is therefore the schema
 * definition itself.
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
      if (/\.(test|spec)\.[cm]?[jt]sx?$/.test(entry.name)) continue;

      // Source trees plus the build/deployment configs at a package or app
      // root, such as `apps/cloud/cloudflare.config.ts`. Those configs declare
      // the environment surface the scan must cover too.
      const inSourceTree = path.split(sep).includes("src");
      const isBuildConfig = /\.config\.[cm]?[jt]s$/.test(entry.name);

      if (!inSourceTree && !isBuildConfig) continue;

      files.push(path);
    }
  };

  for (const root of ["packages", "apps"]) visit(join(repoRoot, root));

  return files;
};

const superadminReference = /super[\s-]?admin/i;

/**
 * Google Workspace domain-wide delegation impersonates a Workspace
 * "super-admin". That is an unrelated Google role, so strip the qualified
 * phrase before scanning for the removed platform role.
 */
const withoutWorkspaceDelegation = (text: string) =>
  text
    .replaceAll(/Google Workspace super-admin/gi, "")
    .replaceAll(/Workspace super-admin/gi, "");

describe("superadmin product removal", () => {
  it("is not referenced by any production module except the dormant schema", () => {
    const offenders = productionSourceFiles()
      .filter(
        (file) =>
          file !== compatibilitySchema &&
          superadminReference.test(withoutWorkspaceDelegation(readFileSync(file, "utf8"))),
      )
      .map((file) => relative(repoRoot, file))
      .sort();

    expect(offenders).toEqual([]);
  });

  it("publishes no platform permission", () => {
    expect(PERMISSIONS.filter((permission) => superadminReference.test(permission))).toEqual([]);
  });

  it("has no platform account route in the typed contract, dispatch table or OpenAPI document", () => {
    // Compile-time proof: restoring any removed identifier would make this
    // Extracted union non-empty and fail the assignment below.
    type RemovedRoute = Extract<
      EnterpriseApiMethod,
      "listAdminAccounts" | "patchAdminAccountSuperadmin"
    >;
    const removedRoutesAreAbsent: [RemovedRoute] extends [never] ? true : false = true;

    expect(removedRoutesAreAbsent).toBe(true);

    // Compile-time proof that `me` no longer advertises platform authority.
    type RemovedAccountField = Extract<keyof MeResponse["account"], "superadmin">;
    const removedAccountFieldIsAbsent: [RemovedAccountField] extends [never] ? true : false = true;

    expect(removedAccountFieldIsAbsent).toBe(true);

    expect(Object.keys(enterpriseApiRoot.groups)).not.toContain("EnterpriseAdmin");

    const contractMethods = Object.values(enterpriseApiRoot.groups).flatMap((group) =>
      Object.keys(group.endpoints),
    );

    expect(contractMethods.filter((method) => superadminReference.test(method))).toEqual([]);
    expect(
      Object.keys(DISPATCH_DESCRIPTORS).filter((method) => superadminReference.test(method)),
    ).toEqual([]);

    const openApi = OpenApi.fromApi(enterpriseApiRoot);
    const paths = Object.keys(openApi.paths);

    expect(paths.filter((path) => path.includes("/admin/"))).toEqual([]);
    expect(JSON.stringify(openApi)).not.toMatch(superadminReference);
  });
});

describe("tenant authority", () => {
  const origin = "https://enterprise.test";
  const headers = { cookie: "mattrax_session=test" };
  const timestamp = new Date("2026-11-20T00:00:00.000Z");

  const account = {
    id: "account-1",
    name: "Owner",
    email: "owner@example.com",
    emailVerified: true,
    image: null,
    createdAt: timestamp,
    updatedAt: timestamp,
  };

  const makeContext = () => {
    const db = makeDb();
    db.store.account.push(account);

    const auth = {
      requireUser: (input: any) => {
        const inputHeaders =
          input instanceof Request ? Object.fromEntries(input.headers) : input.headers;

        return inputHeaders.cookie
          ? Effect.succeed({ user: account })
          : Effect.fail(new Error("Unauthenticated"));
      },
      listApiTokens: () => Effect.succeed({ tokens: [] }),
      createApiToken: () => Effect.die("not used"),
      revokeApiToken: () => Effect.succeed({ status: "ok" }),
      requestEmailChange: () => Effect.succeed({ status: "ok" }),
      verifyEmailChange: () => Effect.succeed({ status: "ok" }),
      requireStepUp: () => Effect.void,
    };

    const service = createEnterpriseService(
      makeTestEnterpriseConfig({
        db,
        schema,
        origin,
        // SAFETY: this test never reaches R2; the service only stores the binding.
        r2: makeTestR2(),
        // SAFETY: the fake implements only the auth methods this test exercises.
        auth: auth as any,
        authSecret: "superadmin-removal-test-secret",
      }),
    );

    return { db, service };
  };

  it("keeps a tenant owner inside its memberships and off a platform surface", async () => {
    const { db, service } = makeContext();

    const tenant = await runEffect(
      service.createTenant(request(headers), { name: "Acme", slug: "acme" }),
    );

    // A second tenant exists on the deployment, but this account is not a
    // member. A tenant role grants nothing across that boundary.
    db.store.organization.push({
      id: "org-other",
      name: "Other",
      slug: "other",
      logo: null,
      displayName: null,
      supportEmail: null,
      brandColor: null,
      requireMfa: false,
      createdAt: timestamp,
      updatedAt: timestamp,
    });

    const me = await runEffect(service.me(request(headers)));

    expect(me.tenants.map((entry) => entry.id)).toEqual([tenant.id]);
    expect(me.account).not.toHaveProperty("superadmin");

    await expect(
      runEffect(service.getTenant(request(headers), "org-other")),
    ).rejects.toBeInstanceOf(EnterpriseNotFound);
  });
});
