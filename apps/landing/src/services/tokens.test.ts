import { assert, boolean, constantFrom, integer, property, record, string, stringMatching } from "fast-check";
import { describe, expect, it } from "vite-plus/test";
import {
  ID_TOKEN_TTL_SECONDS,
  idToken,
  isReturnPath,
  ORGS_CLAIM,
  parseTenantId,
  TENANT_GRANT_TTL_SECONDS,
  TENANT_GRANT_TYP,
  tenantGrantRedirect,
  tenantGrantToken,
} from "./tokens";

const host = stringMatching(/^[a-z][a-z0-9-]{0,20}\.[a-z]{2,8}$/);
const server = host.map((name) => `https://${name}`);
const ulid = stringMatching(/^[0-7][0-9A-HJKMNP-TV-Z]{25}$/);
const tenantId = ulid.map((value) => `tnt_${value}`);
const account = record({
  id: stringMatching(/^[A-Za-z0-9]{8,32}$/),
  name: string(),
  email: stringMatching(/^[a-z]{1,10}@[a-z]{1,10}\.[a-z]{2,4}$/),
  emailVerified: boolean(),
});
const now = integer({ min: 1_600_000_000, max: 2_000_000_000 });
const returnPath = stringMatching(/^\/[A-Za-z0-9._~!$&'()*+,;=:@%/?-]{0,60}$/).filter((path) => !path.startsWith("//"));

describe("tenant grants", () => {
  it("always bind the grant typ, the server, the tenant and a ten-minute lifetime", async () => {
    await assert(
      property(server, server, tenantId, account, now, (issuer, aud, tenant, who, at) => {
        const token = tenantGrantToken({ issuer, server: aud, tenantId: tenant, account: who, now: at });
        return (
          token.typ === TENANT_GRANT_TYP &&
          token.claims.iss === issuer &&
          token.claims.aud === aud &&
          token.claims.tenant_id === tenant &&
          token.claims.sub === who.id &&
          token.claims.email === who.email &&
          token.claims.email_verified === who.emailVerified &&
          token.claims.iat === at &&
          token.claims.exp === at + TENANT_GRANT_TTL_SECONDS &&
          TENANT_GRANT_TTL_SECONDS === 600
        );
      }),
    );
  });
});

describe("ID tokens", () => {
  it("never carry the grant typ or a tenant, and live five minutes", async () => {
    await assert(
      property(server, server, account, now, constantFrom([], ["org_a/owner"], ["org_a/admin", "org_b/member"]), (issuer, aud, who, at, orgs) => {
        const token = idToken({ issuer, audience: aud, account: who, orgs, now: at });
        return (
          token.typ !== TENANT_GRANT_TYP &&
          !("tenant_id" in token.claims) &&
          !("nonce" in token.claims) &&
          token.claims.aud === aud &&
          token.claims.sub === who.id &&
          token.claims.name === who.name &&
          JSON.stringify(token.claims[ORGS_CLAIM]) === JSON.stringify(orgs) &&
          token.claims.exp === at + ID_TOKEN_TTL_SECONDS &&
          ID_TOKEN_TTL_SECONDS === 300
        );
      }),
    );
  });
});

describe("parseTenantId", () => {
  it("accepts any tenant ID in either case and returns the uppercase form", async () => {
    await assert(property(ulid, (value) => parseTenantId(`tnt_${value.toLowerCase()}`) === `tnt_${value}` && parseTenantId(`tnt_${value}`) === `tnt_${value}`));
  });

  it("refuses ULIDs that overflow 128 bits", async () => {
    await assert(property(ulid, constantFrom("8", "9", "Z"), (value, first) => parseTenantId(`tnt_${first}${value.slice(1)}`) === null));
  });

  it("refuses letters outside Crockford base32", async () => {
    await assert(property(ulid, integer({ min: 1, max: 25 }), constantFrom("I", "L", "O", "U", "-", "Ä"), (value, at, bad) => parseTenantId(`tnt_${value.slice(0, at)}${bad}${value.slice(at + 1)}`) === null));
  });

  it("refuses other prefixes and lengths", async () => {
    await assert(property(ulid, (value) => parseTenantId(`TNT_${value}`) === null && parseTenantId(`tnt_${value.slice(1)}`) === null && parseTenantId(`tnt_${value}0`) === null && parseTenantId(value) === null));
  });
});

describe("isReturnPath", () => {
  it("keeps every accepted path on the server's origin", async () => {
    await assert(
      property(server, string({ unit: "binary", maxLength: 40 }), (origin, value) => {
        if (!isReturnPath(value)) return true;
        const url = new URL(`${origin}${value}`);
        return url.origin === origin && url.hash === "";
      }),
    );
  });

  it("accepts ordinary paths with queries", async () => {
    await assert(property(returnPath, (path) => isReturnPath(path)));
  });

  it("refuses protocol-relative paths, backslashes, fragments and control characters", async () => {
    await assert(
      property(returnPath, constantFrom("\\", "#", "\u0000", "\n", "\t", "\u007f"), (path, bad) => !isReturnPath(`${path}${bad}`) && !isReturnPath(`/${path}`.replace(/^\/+/, "//"))),
    );
    expect(isReturnPath("")).toBe(false);
    expect(isReturnPath("new")).toBe(false);
    expect(isReturnPath("https://evil.example.com/")).toBe(false);
  });
});

describe("tenantGrantRedirect", () => {
  it("lands on the server's path and carries the grant, tenant and name intact in the fragment", async () => {
    await assert(
      property(server, returnPath, tenantId, string({ unit: "grapheme", maxLength: 40 }), stringMatching(/^[A-Za-z0-9_.-]{10,80}$/), (origin, path, tenant, name, grant) => {
        const url = new URL(tenantGrantRedirect({ server: origin, returnTo: path, grant, tenantId: tenant, name }));
        const fragment = new URLSearchParams(url.hash.slice(1));
        return url.origin === origin && fragment.get("grant") === grant && fragment.get("tenant_id") === tenant && fragment.get("name") === name;
      }),
    );
  });
});