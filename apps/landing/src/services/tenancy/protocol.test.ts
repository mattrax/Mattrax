import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";
import type { CloudRequest } from "./protocol";
import type { Json } from "../trust/json";
import { KEY_HEADER, NONCE_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER, verifyConnect } from "../trust/signing";
import { accessAccount } from "./tenants";
import {
  errorFrame,
  allowanceBody,
  helloReplyBody,
  okFrame,
  parseApnsSign,
  parseCloudReply,
  parseFrame,
  parseHello,
  parsePurged,
  parseUsage,
  requestFrame,
} from "./protocol";

const FIXTURES = fileURLToPath(new URL("../../../../../crates/server/services-sdk/fixtures/", import.meta.url));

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

const usageReply = (name: string) => () => {
  const frame = reply(name);
  const ok = frame.ok as { allowed_devices: number | null; free_devices: number; valid_until: number };
  expect(okFrame(frame.id, allowanceBody({ allowed_devices: ok.allowed_devices, free_devices: ok.free_devices, valid_until: ok.valid_until }))).toEqual(fixture(name));
};

const checks: Record<string, () => void | Promise<void>> = {
  "hello.request.json": () => {
    const frame = request("hello.request.json");
    expect(frame.type).toBe("hello");
    expect(parseHello(frame.body)).toEqual(frame.body);
  },
  "hello.response.json": () => {
    const frame = reply("hello.response.json");
    expect(okFrame(frame.id, helloReplyBody(frame.ok as { hosted: boolean; client_secret: string }))).toEqual(fixture("hello.response.json"));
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
  "usage.request.json": () => {
    const frame = request("usage.request.json");
    expect(frame.type).toBe("usage");
    expect(parseUsage(frame.body)).toEqual(frame.body);
  },
  "usage.response.json": usageReply("usage.response.json"),
  "usage.subscribed.response.json": usageReply("usage.subscribed.response.json"),
  "access.request.json": cloudRequest("access.request.json", (body) => {
    const account = (body as { account: { sub: string; email: string; email_verified: boolean; name: string } }).account;
    return { type: "access", body: { account: accessAccount({ id: account.sub, email: account.email, emailVerified: account.email_verified, name: account.name }) } };
  }),
  "access.response.json": cloudReply("access.response.json", "access"),
  "connect.json": async () => {
    const vector = fixture("connect.json") as {
      key_id: string;
      audience: string;
      connect: { public_key: string; timestamp: number; nonce: string; signature: string };
    };
    const { connect } = vector;
    const headers = new Headers({
      [KEY_HEADER]: connect.public_key,
      [TIMESTAMP_HEADER]: String(connect.timestamp),
      [NONCE_HEADER]: connect.nonce,
      [SIGNATURE_HEADER]: connect.signature,
    });
    expect(await verifyConnect(headers, vector.audience, connect.timestamp)).toEqual({ keyId: vector.key_id, timestamp: connect.timestamp, nonce: connect.nonce });
  },
};

describe("connection message fixtures", () => {
  it("covers every fixture the Rust types write", () => {
    expect(readdirSync(FIXTURES).filter((name) => name.endsWith(".json")).sort()).toEqual(Object.keys(checks).sort());
  });

  for (const [name, check] of Object.entries(checks)) {
    it(`parses and produces ${name} exactly`, check);
  }

  it("writes no allowance for a self-hosted tenant, and refuses a usage body that is not one tenant's count", () => {
    expect(allowanceBody(null)).toEqual({});
    for (const body of [{}, { tenant_id: "contoso", active_devices: 1 }, { tenant_id: "tnt_01JH6Z3Q8YV7M2K4D9R5T0W1XC", active_devices: -1 }, { tenant_id: "tnt_01JH6Z3Q8YV7M2K4D9R5T0W1XC", active_devices: 2 ** 32 }]) {
      expect(parseUsage(body)).toBeNull();
    }
  });

  it("refuses frames that are not one of the shapes", () => {
    for (const frame of ["", "[]", "{}", '{"id":"1"}', '{"id":"1","type":"hello"}', '{"id":"1","ok":{},"type":"x"}']) {
      expect(parseFrame(frame)).toBeNull();
    }
  });
});
