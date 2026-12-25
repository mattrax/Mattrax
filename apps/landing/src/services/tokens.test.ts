import { assert, asyncProperty, boolean, constantFrom, integer, property, record, string, stringMatching } from "fast-check";
import { describe, it } from "vite-plus/test";
import {
  CLOCK_SKEW_SECONDS,
  freshlyIssued,
  SIGNED_IN_MAX_AGE_SECONDS,
  verifyCloudIdToken,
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
const keyId = stringMatching(/^[0-9a-f]{64}$/).map((value) => `sha256:${value}`);
const now = integer({ min: 1_600_000_000, max: 2_000_000_000 });

describe("tenant grants", () => {
  it("always bind the grant typ, the server, the tenant and a ten-minute lifetime", async () => {
    await assert(
      property(server, server, keyId, tenantId, account, now, (issuer, aud, serverKey, tenant, who, at) => {
        const token = tenantGrantToken({ issuer, server: aud, serverKey, tenantId: tenant, account: who, now: at });
        return (
          token.typ === TENANT_GRANT_TYP &&
          token.claims.iss === issuer &&
          token.claims.aud === aud &&
          token.claims.server_key === serverKey &&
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

const base64url = (bytes: Uint8Array) => Buffer.from(bytes).toString("base64url");

const signingKey = async (kid: string) => {
  const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"]);
  const jwk = { ...(await crypto.subtle.exportKey("jwk", pair.publicKey)), kid };
  const sign = async (header: object, claims: object) => {
    const signed = `${base64url(new TextEncoder().encode(JSON.stringify(header)))}.${base64url(new TextEncoder().encode(JSON.stringify(claims)))}`;
    const signature = new Uint8Array(await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, pair.privateKey, new TextEncoder().encode(signed)));
    return `${signed}.${base64url(signature)}`;
  };
  return { jwk, sign };
};

describe("Cloud ID token verification", () => {
  it("accepts exactly the tokens signed by a listed key with Cloud's issuer, and returns their subject, audiences and issue time", async () => {
    const cloud = await signingKey("k1");
    const foreign = await signingKey("k1");
    await assert(
      asyncProperty(account, server, now, constantFrom("cloud", "foreign", "issuer", "typ", "tampered"), async (who, aud, at, variant) => {
        const claims = { iss: variant === "issuer" ? "https://evil.example.com" : "https://mattrax.app", aud, sub: who.id, iat: at, exp: at + 300 };
        const header = { alg: "ES256", kid: "k1", ...(variant === "typ" ? { typ: TENANT_GRANT_TYP } : null) };
        const token = await (variant === "foreign" ? foreign : cloud).sign(header, claims);
        const presented = variant === "tampered" ? `${token.split(".")[0]}.${base64url(new TextEncoder().encode(JSON.stringify({ ...claims, sub: "usr_other" })))}.${token.split(".")[2]}` : token;
        const verified = await verifyCloudIdToken(presented, [cloud.jwk], "https://mattrax.app");
        return variant === "cloud" ? JSON.stringify(verified) === JSON.stringify({ sub: who.id, audiences: [aud], issuedAt: at }) : verified === null;
      }),
      { numRuns: 60 },
    );
  });

  it("counts a token as fresh only within ten minutes of its issue time, allowing a minute of clock skew", async () => {
    await assert(
      property(now, integer({ min: -2 * SIGNED_IN_MAX_AGE_SECONDS, max: 2 * SIGNED_IN_MAX_AGE_SECONDS }), (at, age) => {
        return freshlyIssued(at - age, at) === (age >= -CLOCK_SKEW_SECONDS && age <= SIGNED_IN_MAX_AGE_SECONDS) && SIGNED_IN_MAX_AGE_SECONDS === 600;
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

describe("tenantGrantRedirect", () => {
  it("always lands on the server's /new and carries the grant, tenant and name intact in the fragment", async () => {
    await assert(
      property(server, tenantId, string({ unit: "grapheme", maxLength: 40 }), stringMatching(/^[A-Za-z0-9_.-]{10,80}$/), (origin, tenant, name, grant) => {
        const url = new URL(tenantGrantRedirect({ server: origin, grant, tenantId: tenant, name }));
        const fragment = new URLSearchParams(url.hash.slice(1));
        return url.origin === origin && url.pathname === "/new" && url.search === "" && fragment.get("grant") === grant && fragment.get("tenant_id") === tenant && fragment.get("name") === name;
      }),
    );
  });
});