import { assert, integer, property, string, stringMatching } from "fast-check";
import { describe, expect, it } from "vite-plus/test";
import { isServerOrigin, normaliseCode, normaliseOrigin } from "./common";

const host = stringMatching(/^[a-z][a-z0-9-]{0,20}\.[a-z]{2,8}$/).filter((name) => name.slice(2, 4) !== "--");
const segment = stringMatching(/^[a-z0-9]{1,12}$/);

describe("isServerOrigin", () => {
  it("accepts https on any host", async () => {
    await assert(property(host, (name) => isServerOrigin(`https://${name}`)));
  });

  it("refuses any path below an https origin", async () => {
    await assert(property(host, segment, (name, path) => !isServerOrigin(`https://${name}/${path}`)));
  });

  it("refuses plain http on any host that is not loopback", async () => {
    await assert(property(host, (name) => !isServerOrigin(`http://${name}`)));
  });

  it("accepts http on loopback on any port", async () => {
    await assert(
      property(integer({ min: 1, max: 65_535 }), (port) =>
        ["localhost", "127.0.0.1", "[::1]"].every((loopback) => isServerOrigin(`http://${loopback}:${port}`)),
      ),
    );
  });

  it("normalises an accepted origin to a form that is itself accepted", async () => {
    await assert(
      property(host, (name) => {
        const origin = normaliseOrigin(`https://${name}/`);
        return origin !== null && normaliseOrigin(origin) === origin;
      }),
    );
  });

  it("refuses userinfo, queries and fragments", () => {
    expect(isServerOrigin("https://user:secret@pki.example.com")).toBe(false);
    expect(isServerOrigin("https://pki.example.com?query=1")).toBe(false);
    expect(isServerOrigin("https://pki.example.com#fragment")).toBe(false);
    expect(isServerOrigin("https://xn--abc.example.com")).toBe(false);
  });
});

describe("codes", () => {
  it("normalises to upper-case letters and digits, and is idempotent", async () => {
    await assert(
      property(string(), (input) => {
        const once = normaliseCode(input);
        return /^[A-Z0-9]*$/.test(once) && normaliseCode(once) === once;
      }),
    );
  });

  it("treats separators and case as the same code", async () => {
    await assert(property(stringMatching(/^[A-Z0-9]{8}$/), (code) => normaliseCode(code.toLowerCase()) === normaliseCode(`${code.slice(0, 4)}-${code.slice(4)}`)));
  });
});

