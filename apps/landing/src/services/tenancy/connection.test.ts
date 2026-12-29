import { describe, expect, it } from "vite-plus/test";
import { bytesToBase64 } from "../trust/apple";
import type { ConnectionSocket, Handled, SocketContext, SocketState } from "./connection";
import { CLOSE_LOST, CLOSE_PROTOCOL_ERROR, ConnectionCore, LOST_AFTER_MS, expiredNonces } from "./connection";
import type { CloudRequest } from "./protocol";
import type { JsonObject } from "../trust/json";
import { connectMessage, CONNECT_SKEW_SECONDS, KEY_HEADER, keyFingerprint, NONCE_HEADER, SIGNATURE_HEADER, TIMESTAMP_HEADER } from "../trust/signing";

const AUDIENCE = "https://mattrax.app";
const START = 1_767_225_600_000;

class FakeSocket implements ConnectionSocket {
  readonly sent: JsonObject[] = [];
  closed: { code?: number; reason?: string } | null = null;
  private attachment: SocketState | null = null;

  send(message: string) {
    if (this.closed) throw new Error("closed");
    this.sent.push(JSON.parse(message) as JsonObject);
  }

  close(code?: number, reason?: string) {
    this.closed = { code, reason };
  }

  serializeAttachment(value: SocketState) {
    this.attachment = structuredClone(value);
  }

  deserializeAttachment() {
    return this.attachment;
  }

  last() {
    return this.sent.at(-1) ?? {};
  }
}

interface ServerKey {
  readonly pair: CryptoKeyPair;
  readonly publicKey: string;
  readonly keyId: string;
}

const serverKey = async (): Promise<ServerKey> => {
  const pair = (await crypto.subtle.generateKey({ name: "ML-DSA-65" }, true, ["sign", "verify"])) as CryptoKeyPair;
  const raw = new Uint8Array(await crypto.subtle.exportKey("raw-public" as "raw", pair.publicKey));
  return { pair, publicKey: bytesToBase64(raw), keyId: await keyFingerprint(raw) };
};

let nonces = 0;

const upgrade = async (key: ServerKey, options: { readonly signer?: ServerKey; readonly audience?: string; readonly at?: number; readonly nonce?: string } = {}) => {
  const timestamp = Math.floor((options.at ?? START) / 1000);
  nonces += 1;
  const nonce = options.nonce ?? bytesToBase64(new Uint8Array(32).fill(nonces));
  const signer = options.signer ?? key;
  const signature = new Uint8Array(await crypto.subtle.sign({ name: "ML-DSA-65" }, signer.pair.privateKey, connectMessage(options.audience ?? AUDIENCE, timestamp, nonce)));
  return new Headers({ [KEY_HEADER]: key.publicKey, [TIMESTAMP_HEADER]: String(timestamp), [NONCE_HEADER]: nonce, [SIGNATURE_HEADER]: bytesToBase64(signature) });
};

const ACCESS: CloudRequest = { type: "access", body: { account: { sub: "usr_1", email: "ada@acme.com", email_verified: true, name: "Ada" } } };

const harness = (handle: (keyId: string, type: string, body: unknown, context: SocketContext) => Promise<Handled> = async () => ({ reply: { ok: {} } })) => {
  const sockets: FakeSocket[] = [];
  const pongs = new Map<FakeSocket, number>();
  const timers = new Map<number, { readonly at: number; readonly run: () => void }>();
  const seen = new Set<string>();
  let now = START;
  let nextTimer = 0;
  let seed = 0;
  const core = new ConnectionCore<FakeSocket>({
    audience: AUDIENCE,
    sockets: () => sockets,
    now: () => now,
    random: (length) => Uint8Array.from({ length }, () => (seed++ * 37 + 11) & 255),
    timeoutMs: 10_000,
    setTimer: (run, ms) => {
      nextTimer += 1;
      timers.set(nextTimer, { at: now + ms, run });
      const id = nextTimer;
      return { cancel: () => timers.delete(id) };
    },
    pongAt: (socket) => pongs.get(socket) ?? null,
    remember: async (nonce) => {
      if (seen.has(nonce)) return false;
      seen.add(nonce);
      return true;
    },
    handle,
  });
  const advance = (ms: number) => {
    now += ms;
    for (const [id, timer] of [...timers].sort((a, b) => a[1].at - b[1].at)) {
      if (timer.at > now) continue;
      timers.delete(id);
      timer.run();
    }
  };
  const connect = async (key: ServerKey, ip: string | null = null) => {
    const state = await core.accept(await upgrade(key, { at: now }), ip);
    if (!state) throw new Error("the upgrade was refused");
    const socket = new FakeSocket();
    sockets.push(socket);
    core.open(socket, state);
    return socket;
  };
  const close = (socket: FakeSocket) => {
    socket.close(1000, "bye");
    core.closed(socket);
    sockets.splice(sockets.indexOf(socket), 1);
  };
  const pong = (socket: FakeSocket) => pongs.set(socket, now);
  return { core, sockets, advance, connect, close, pong, tick: (ms: number) => (now += ms) };
};

describe("server connection", () => {
  it("opens a socket for the key the upgrade proves, answers its requests and keeps the origin hello announced", async () => {
    const key = await serverKey();
    const handled: string[] = [];
    const world = harness(async (keyId, type, body) => {
      handled.push(`${keyId === key.keyId} ${type} ${JSON.stringify(body)}`);
      return { reply: { ok: { hosted: false } }, origin: "https://mdm.acme.com" };
    });
    const socket = await world.connect(key);
    expect(socket.sent).toEqual([]);
    expect(world.core.origin()).toBeNull();
    await world.core.message(socket, JSON.stringify({ id: "1", type: "hello", body: { origin: "https://mdm.acme.com", version: "0.1.0" } }));
    expect(handled).toEqual(['true hello {"origin":"https://mdm.acme.com","version":"0.1.0"}']);
    expect(socket.last()).toEqual({ id: "1", ok: { hosted: false } });
    expect(world.core.origin()).toBe("https://mdm.acme.com");
  });

  it("refuses an upgrade signed by another key, for another audience, outside the skew, replayed or unsigned", async () => {
    const key = await serverKey();
    const other = await serverKey();
    const world = harness();
    const skew = CONNECT_SKEW_SECONDS * 1000;
    expect(await world.core.accept(await upgrade(key, { signer: other }), null)).toBeNull();
    expect(await world.core.accept(await upgrade(key, { audience: "https://staging.mattrax.app" }), null)).toBeNull();
    expect(await world.core.accept(await upgrade(key, { at: START - skew - 1000 }), null)).toBeNull();
    expect(await world.core.accept(await upgrade(key, { at: START + skew + 1000 }), null)).toBeNull();
    expect(await world.core.accept(new Headers({ [KEY_HEADER]: key.publicKey }), null)).toBeNull();
    const once = await upgrade(key, { at: START + skew });
    expect(await world.core.accept(once, null)).toMatchObject({ keyId: key.keyId });
    expect(await world.core.accept(once, null)).toBeNull();
  });

  it("closes a socket that sends something that is not a frame", async () => {
    const world = harness();
    const socket = await world.connect(await serverKey());
    await world.core.message(socket, "not json");
    expect(socket.closed?.code).toBe(CLOSE_PROTOCOL_ERROR);
  });

  it("matches each reply to its request, whatever order the server answers in", async () => {
    const world = harness();
    const socket = await world.connect(await serverKey());
    const first = world.core.request(ACCESS);
    const second = world.core.request(ACCESS);
    const [firstFrame, secondFrame] = socket.sent.slice(-2);
    expect(firstFrame).toMatchObject(ACCESS);
    expect(firstFrame?.id).not.toBe(secondFrame?.id);
    await world.core.message(socket, JSON.stringify({ id: secondFrame?.id, ok: {} }));
    await world.core.message(socket, JSON.stringify({ id: firstFrame?.id, error: { code: "unknown_tenant", message: "No such tenant" } }));
    expect(await second).toEqual({ ok: {} });
    expect(await first).toEqual({ error: { code: "unknown_tenant", message: "No such tenant" } });
  });

  it("gives up on a request after 10 seconds and ignores the late reply", async () => {
    const world = harness();
    const socket = await world.connect(await serverKey());
    const pending = world.core.request(ACCESS);
    const frame = socket.last();
    world.advance(10_000);
    expect(await pending).toMatchObject({ error: { code: "timeout" } });
    await world.core.message(socket, JSON.stringify({ id: frame.id, ok: {} }));
    expect(socket.closed).toBeNull();
  });

  it("sends to the most recently active socket and fails its pending requests when it closes", async () => {
    const key = await serverKey();
    const world = harness();
    const a = await world.connect(key);
    world.tick(5);
    const b = await world.connect(key);
    world.tick(5);
    world.pong(a);
    void world.core.request(ACCESS);
    expect(a.last()).toMatchObject({ type: "access" });
    expect(b.sent).toEqual([]);

    const pending = world.core.request(ACCESS);
    world.close(a);
    expect(await pending).toMatchObject({ error: { code: "disconnected" } });
    void world.core.request(ACCESS);
    expect(b.last()).toMatchObject({ type: "access" });
    world.close(b);
    expect(await world.core.request(ACCESS)).toMatchObject({ error: { code: "not_connected" } });
  });

  it("passes each socket's own connecting IP to handlers", async () => {
    const key = await serverKey();
    const seen: SocketContext[] = [];
    const world = harness(async (_keyId, _type, _body, context) => {
      seen.push(context);
      return { reply: { ok: {} } };
    });
    const a = await world.connect(key, "203.0.113.7");
    const b = await world.connect(key, "198.51.100.9");
    await world.core.message(a, JSON.stringify({ id: "1", type: "purged", body: {} }));
    await world.core.message(b, JSON.stringify({ id: "2", type: "purged", body: {} }));
    expect(seen).toEqual([{ ip: "203.0.113.7" }, { ip: "198.51.100.9" }]);
  });

  it("counts auto-responded pings and closes sockets silent for 75 seconds instead of sending to them", async () => {
    const key = await serverKey();
    const world = harness();
    const quiet = await world.connect(key);
    const pinging = await world.connect(key);
    world.tick(LOST_AFTER_MS - 1000);
    world.pong(pinging);
    world.tick(2000);
    void world.core.request(ACCESS);
    expect(quiet.closed?.code).toBe(CLOSE_LOST);
    expect(pinging.last()).toMatchObject({ type: "access" });
    world.tick(LOST_AFTER_MS);
    expect(await world.core.request(ACCESS)).toMatchObject({ error: { code: "not_connected" } });
    expect(pinging.closed?.code).toBe(CLOSE_LOST);
  });

  it("prunes only nonces older than the stale threshold", () => {
    const seen = new Map([
      ["nonce:a", 99],
      ["nonce:b", 100],
      ["nonce:c", 101],
    ]);
    expect(expiredNonces(seen, 100)).toEqual(["nonce:a"]);
    expect(expiredNonces(new Map(), 100)).toEqual([]);
  });
});
