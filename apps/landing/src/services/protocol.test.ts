import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";
import type { CloudRequest, Json, Limits } from "./protocol";
import { decodeBase64 } from "./common";
import { connectMessage, keyFingerprint, verifyMlDsa65 } from "./signing";
import { accessAccount } from "./tenants";
import {
  challengeFrame,
  errorFrame,
  helloReplyBody,
  okFrame,
  parseApnsSign,
  parseCloudReply,
  parseFrame,
  parseHello,
  parsePurged,
  parseSignedIn,
  requestFrame,
} from "./protocol";

const FIXTURES = fileURLToPath(new URL("../../../../crates/services-sdk/fixtures/", import.meta.url));

const fixture = (name: string): Json => JSON.parse(readFileSync(`${FIXTURES}${name}`, "utf8")) as Json;
const text = (name: string) => readFileSync(`${FIXTURES}${name}`, "utf8");

const request = (name: string) => {
  const frame = parseFrame(text(name));
  if (frame?.kind !== "request") throw new Error(`${name} is not a request frame`);
  return frame;
};

const reply = (name: string) => {
  const frame = parseFrame(text(name));
  if (frame?.kind !== "ok") throw new Error(`${name} is not an ok frame`);
  return frame;
};

const cloudRequest = (name: string, build: (body: unknown) => CloudRequest | null) => () => {
  const frame = request(name);
  const parsed = build(frame.body);
  expect(parsed).not.toBeNull();
  expect(requestFrame(frame.id, parsed as CloudRequest)).toEqual(fixture(name));
};

const cloudReply = (name: string, type: CloudRequest["type"]) => () => {
  const frame = reply(name);
  const parsed = parseCloudReply(type, frame.ok);
  expect(parsed).not.toBeNull();
  expect(okFrame(frame.id, parsed)).toEqual(fixture(name));
};

const checks: Record<string, () => void | Promise<void>> = {
  "challenge.json": () => {
    const value = fixture("challenge.json") as { nonce: string };
    expect(challengeFrame(value.nonce)).toEqual(value);
  },
  "auth.json": () => {
    expect(parseFrame(text("auth.json"))).toMatchObject({ kind: "auth", ...(fixture("auth.json") as object) });
  },
  "hello.request.json": () => {
    const frame = request("hello.request.json");
    expect(frame.type).toBe("hello");
    expect(parseHello(frame.body)).toEqual(frame.body);
  },
  "hello.response.json": () => {
    const frame = reply("hello.response.json");
    expect(okFrame(frame.id, helloReplyBody(frame.ok as never))).toEqual(fixture("hello.response.json"));
  },
  "signed_in.request.json": () => {
    const frame = request("signed_in.request.json");
    expect(frame.type).toBe("signed_in");
    expect(parseSignedIn(frame.body)).toEqual(frame.body);
  },
  "signed_in.response.json": () => {
    const frame = reply("signed_in.response.json");
    expect(okFrame(frame.id, {})).toEqual(fixture("signed_in.response.json"));
  },
  "purged.request.json": () => {
    const frame = request("purged.request.json");
    expect(frame.type).toBe("purged");
    expect(parsePurged(frame.body)).toEqual(frame.body);
  },
  "purged.response.json": () => {
    const frame = reply("purged.response.json");
    expect(okFrame(frame.id, {})).toEqual(fixture("purged.response.json"));
  },
  "apns_sign.request.json": () => {
    const frame = request("apns_sign.request.json");
    expect(frame.type).toBe("apns_sign");
    expect(parseApnsSign(frame.body)).toEqual(frame.body);
  },
  "apns_sign.response.json": () => {
    const frame = reply("apns_sign.response.json");
    expect(okFrame(frame.id, { plist: (frame.ok as { plist: string }).plist })).toEqual(fixture("apns_sign.response.json"));
  },
  "error.response.json": () => {
    const frame = parseFrame(text("error.response.json"));
    if (frame?.kind !== "error") throw new Error("error.response.json is not an error frame");
    expect(errorFrame(frame.id, frame.error)).toEqual(fixture("error.response.json"));
  },
  "limits.request.json": cloudRequest("limits.request.json", (body) => ({ type: "limits", body: body as Limits })),
  "limits.response.json": cloudReply("limits.response.json", "limits"),
  "usage.request.json": cloudRequest("usage.request.json", () => ({ type: "usage", body: {} })),
  "usage.response.json": cloudReply("usage.response.json", "usage"),
  "access.request.json": cloudRequest("access.request.json", (body) => {
    const account = (body as { account: { sub: string; email: string; email_verified: boolean; name: string } }).account;
    return { type: "access", body: { account: accessAccount({ id: account.sub, email: account.email, emailVerified: account.email_verified, name: account.name }) } };
  }),
  "access.response.json": cloudReply("access.response.json", "access"),
  "connect.json": async () => {
    const connect = fixture("connect.json") as { key_id: string };
    const auth = fixture("auth.json") as { public_key: string; signature: string };
    const challenge = fixture("challenge.json") as { nonce: string };
    const publicKey = decodeBase64(auth.public_key);
    const signature = decodeBase64(auth.signature);
    const nonce = decodeBase64(challenge.nonce);
    if (!publicKey || !signature || !nonce) throw new Error("auth.json or challenge.json is not base64");
    expect(await keyFingerprint(publicKey)).toBe(connect.key_id);
    expect(await verifyMlDsa65(publicKey, signature, connectMessage(nonce))).toBe(true);
  },
};

describe("connection message fixtures", () => {
  it("covers every fixture the Rust types write", () => {
    expect(readdirSync(FIXTURES).filter((name) => name.endsWith(".json")).sort()).toEqual(Object.keys(checks).sort());
  });

  for (const [name, check] of Object.entries(checks)) {
    it(`parses and produces ${name} exactly`, check);
  }

  it("refuses frames that are not one of the shapes", () => {
    for (const frame of ["", "[]", "{}", '{"id":"1"}', '{"id":"1","type":"hello"}', '{"type":"auth","public_key":"a"}', '{"id":"1","ok":{},"type":"x"}']) {
      expect(parseFrame(frame)).toBeNull();
    }
  });
});
