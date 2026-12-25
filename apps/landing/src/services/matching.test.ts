import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { Effect } from "effect";
import { array, assert, asyncProperty, boolean, constantFrom, property, record, string, tuple, uniqueArray } from "fast-check";
import { describe, expect, it } from "vite-plus/test";
import type { MattraxAccount, PublishedAccess } from "./matching";
import { foldAscii, matchPermissions } from "./matching";
import { parseTenants } from "./protocol";
import type { JsonObject } from "./protocol";
import { TenantStore } from "./tenant-store";
import { migratedDatabase, testServices } from "./test-d1";

const FIXTURE = fileURLToPath(new URL("../../../../crates/services-sdk/fixtures/matching.json", import.meta.url));

interface Case {
  readonly access: readonly JsonObject[];
  readonly account: { readonly id: string; readonly email: string; readonly email_verified: boolean };
  readonly permissions: readonly string[];
}

const toAccess = (entry: JsonObject): PublishedAccess => {
  const kind = (["subject", "email", "email_domain"] as const).find((candidate) => candidate in entry);
  if (!kind) throw new Error(`no access kind in ${JSON.stringify(entry)}`);
  return { kind, value: String(entry[kind]), permissions: entry.permissions as string[] };
};

const subjects = constantFrom("usr_1", "usr_2", "USR_1");
const locals = constantFrom("ada", "Ada", "grace", "émile", "Émile", "ÉMILE");
const domains = constantFrom("acme.com", "ACME.com", "sub.acme.com", "contoso.com", "zürich.ch", "ZÜRICH.ch");
const emails = tuple(locals, domains).map(([local, domain]) => `${local}@${domain}`);
const permissions = uniqueArray(constantFrom("a", "b", "billing:manage", "tenants:write"), { maxLength: 3 });
const entry = record({ kind: constantFrom("subject" as const, "email" as const, "email_domain" as const), subject: subjects, email: emails, domain: domains, permissions }).map(
  (value): PublishedAccess => ({
    kind: value.kind,
    value: value.kind === "subject" ? value.subject : value.kind === "email" ? value.email : value.domain,
    permissions: value.permissions,
  }),
);
const account = record({ id: subjects, email: emails, emailVerified: boolean() });

const asciiLower = (value: string) => Array.from(value, (character) => (character >= "A" && character <= "Z" ? String.fromCharCode(character.charCodeAt(0) + 32) : character)).join("");

const mirror = (access: readonly PublishedAccess[], who: MattraxAccount) => {
  const email = asciiLower(who.email);
  const domain = email.split("@")[1] ?? "";
  const granted = new Set<string>();
  for (const item of access) {
    const matches =
      (item.kind === "subject" && item.value === who.id) ||
      (who.emailVerified && item.kind === "email" && asciiLower(item.value) === email) ||
      (who.emailVerified && item.kind === "email_domain" && asciiLower(item.value) === domain);
    if (matches) item.permissions.forEach((permission) => granted.add(permission));
  }
  return [...granted].sort();
};

describe("published access matching", () => {
  it("agrees with the Rust side on every shared case", () => {
    const { cases } = JSON.parse(readFileSync(FIXTURE, "utf8")) as { cases: Case[] };
    for (const item of cases) {
      const who = { id: item.account.id, email: item.account.email, emailVerified: item.account.email_verified };
      expect(matchPermissions(item.access.map(toAccess), who)).toEqual([...item.permissions].sort());
    }
  });

  it("grants the union of the entries that name the account's ID, verified email or its exact domain", async () => {
    await assert(property(array(entry, { maxLength: 6 }), account, (access, who) => {
      expect(matchPermissions(access, who)).toEqual(mirror(access, who));
    }));
  });

  it("folds only ASCII letters", async () => {
    await assert(
      property(string({ unit: "grapheme" }), (value) => {
        const folded = foldAscii(value);
        expect(folded).toBe(asciiLower(value));
        expect(foldAscii(folded)).toBe(folded);
        expect(folded.length).toBe(value.length);
      }),
    );
  });

  it("finds the same permissions in D1 as the matcher finds in the published snapshot", async () => {
    await assert(
      asyncProperty(array(array(entry, { maxLength: 4 }), { minLength: 1, maxLength: 3 }), account, boolean(), async (tenants, who, confirmed) => {
        const db = migratedDatabase();
        const key = `sha256:${"a".repeat(64)}`;
        const snapshot = parseTenants({
          tenants: tenants.map((access, index) => ({
            id: `tnt_01ARZ3NDEKTSV4RRFFQ69G5FA${index}`,
            name: `Tenant ${index}`,
            deleted: false,
            access: access.map((item) => ({ [item.kind]: item.value, permissions: [...item.permissions] })),
          })),
        });
        if (!snapshot) throw new Error("the generated snapshot does not parse");
        const found = await Effect.runPromise(
          Effect.gen(function* () {
            const store = yield* TenantStore;
            yield* store.recordConnected(key, "public", 0);
            yield* store.recordHello(key, "https://mdm.acme.com", "1.0.0", 0);
            yield* store.setOriginConfirmed(key, "https://mdm.acme.com", confirmed);
            yield* store.replaceTenants(key, snapshot, 0);
            return yield* store.accessFor(who);
          }).pipe(Effect.provide(testServices(db))),
        );
        db.close();
        const expected = snapshot
          .map((tenant) => ({
            server_key: key,
            tenant_id: tenant.id,
            permissions: matchPermissions(confirmed ? tenant.access : tenant.access.filter((item) => item.kind !== "email_domain"), who),
          }))
          .filter((tenant) => tenant.permissions.length > 0);
        expect(found).toEqual(expected);
      }),
      { numRuns: 60 },
    );
  });
});
