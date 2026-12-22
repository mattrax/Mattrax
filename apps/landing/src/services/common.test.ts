import * as fc from "fast-check";
import { describe, expect, it } from "vite-plus/test";
import { bytesEqual, isServerOrigin, normaliseCode, normaliseOrigin, normaliseTenantName, validTenantId } from "./common";

const host = fc.stringMatching(/^[a-z][a-z0-9-]{0,20}\.[a-z]{2,8}$/);
const segment = fc.stringMatching(/^[a-z0-9]{1,12}$/);

describe("isServerOrigin", () => {
  it("accepts https on any host", () => {
    fc.assert(fc.property(host, (name) => isServerOrigin(`https://${name}`)));
  });

  it("refuses any path below an https origin", () => {
    fc.assert(fc.property(host, segment, (name, path) => !isServerOrigin(`https://${name}/${path}`)));
  });

  it("refuses plain http on any host that is not loopback", () => {
    fc.assert(fc.property(host, (name) => !isServerOrigin(`http://${name}`)));
  });

  it("accepts http on loopback on any port", () => {
    fc.assert(
      fc.property(fc.integer({ min: 1, max: 65535 }), (port) =>
        ["localhost", "127.0.0.1", "[::1]"].every((loopback) => isServerOrigin(`http://${loopback}:${port}`)),
      ),
    );
  });

  it("normalises an accepted origin to a form that is itself accepted", () => {
    fc.assert(
      fc.property(host, (name) => {
        const origin = normaliseOrigin(`https://${name}/`);
        return origin !== null && normaliseOrigin(origin) === origin;
      }),
    );
  });

  it("refuses userinfo, queries and fragments", () => {
    expect(isServerOrigin("https://user:secret@pki.example.com")).toBe(false);
    expect(isServerOrigin("https://pki.example.com?query=1")).toBe(false);
    expect(isServerOrigin("https://pki.example.com#fragment")).toBe(false);
  });
});

describe("codes", () => {
  it("normalises to upper-case letters and digits, and is idempotent", () => {
    fc.assert(
      fc.property(fc.string(), (input) => {
        const once = normaliseCode(input);
        return /^[A-Z0-9]*$/.test(once) && normaliseCode(once) === once;
      }),
    );
  });

  it("treats separators and case as the same code", () => {
    fc.assert(fc.property(fc.stringMatching(/^[A-Z0-9]{8}$/), (code) => normaliseCode(code.toLowerCase()) === normaliseCode(`${code.slice(0, 4)}-${code.slice(4)}`)));
  });
});

describe("names and identifiers", () => {
  it("accepts printable ASCII names of 1 to 64 characters, trimmed", () => {
    fc.assert(
      fc.property(fc.stringMatching(/^[A-Za-z0-9][A-Za-z0-9 ]{0,62}[A-Za-z0-9]$/), (name) => normaliseTenantName(`  ${name}  `) === name),
    );
  });

  it("refuses names longer than 64 characters", () => {
    expect(normaliseTenantName("x".repeat(65))).toBeNull();
  });

  it("accepts lowercase tenant IDs only", () => {
    expect(validTenantId("contoso-eu")).toBe(true);
    expect(validTenantId("Contoso")).toBe(false);
    expect(validTenantId("-leading")).toBe(false);
  });

  it("compares bytes like equality", () => {
    fc.assert(
      fc.property(fc.uint8Array({ maxLength: 64 }), fc.uint8Array({ maxLength: 64 }), (a, b) => {
        const same = a.length === b.length && a.every((byte, index) => byte === b[index]);
        return bytesEqual(a, b) === same && bytesEqual(a, a) && bytesEqual(a, b) === bytesEqual(b, a);
      }),
    );
  });
});
