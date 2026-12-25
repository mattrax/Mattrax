import { describe, expect, it } from "vite-plus/test";
import { bytesToBase64 } from "./apple";
import { decodeBase64 } from "./common";
import type { ConnectionSocket, Handled, SocketState } from "./connection";
import { CLOSE_AUTH_FAILED, CLOSE_PROTOCOL_ERROR, ConnectionCore } from "./connection";
import type { JsonObject } from "./protocol";
import { connectMessage, keyFingerprint } from "./signing";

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

const sign = async (key: ServerKey, nonce: string) => {
  const bytes = decodeBase64(nonce);
  if (!bytes) throw new Error("bad nonce");
  return bytesToBase64(new Uint8Array(await crypto.subtle.sign({ name: "ML-DSA-65" }, key.pair.privateKey, connectMessage(bytes))));
};

const harness = (handle: (keyId: string, type: string, body: unknown) => Promise<Handled> = async () => ({ reply: { ok: {} }, followUps: [] })) => {
  const sockets: FakeSocket[] = [];
  const timers = new Map<number, { readonly at: number; readonly run: () => void }>();
  const events: string[] = [];
  let now = 1000;
  let nextTimer = 0;
  let seed = 0;
  const core = new ConnectionCore<FakeSocket>({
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
    connected: async (keyId) => {
      events.push(`connected ${keyId.slice(0, 12)}`);
    },
    disconnected: async (keyId) => {
      events.push(`disconnected ${keyId.slice(0, 12)}`);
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
  const open = (keyId: string) => {
    const socket = new FakeSocket();
    sockets.push(socket);
    core.open(socket, keyId);
    return socket;
  };
  const connect = async (key: ServerKey) => {
    const socket = open(key.keyId);
    const nonce = String(socket.last().nonce);
    await core.message(socket, JSON.stringify({ type: "auth", public_key: key.publicKey, signature: await sign(key, nonce) }));
    return socket;
  };
  const close = async (socket: FakeSocket) => {
    socket.close(1000, "bye");
    await core.closed(socket);
    sockets.splice(sockets.indexOf(socket), 1);
  };
  return { core, sockets, events, advance, open, connect, close, tick: (ms: number) => (now += ms) };
};

describe("server connection", () => {
  it("challenges, verifies the server key's signature over the nonce, then answers requests with their IDs", async () => {
    const key = await serverKey();
    const handled: string[] = [];
    const world = harness(async (keyId, type, body) => {
      handled.push(`${keyId === key.keyId} ${type} ${JSON.stringify(body)}`);
      return { reply: { ok: { hosted: false, claimed: true, limits: [] } }, followUps: [] };
    });
    const socket = world.open(key.keyId);
    expect(socket.sent).toEqual([{ type: "challenge", nonce: expect.any(String) }]);
    expect(decodeBase64(String(socket.last().nonce))?.length).toBe(32);
    await world.core.message(socket, JSON.stringify({ type: "auth", public_key: key.publicKey, signature: await sign(key, String(socket.last().nonce)) }));
    expect(socket.closed).toBeNull();
    expect(world.events).toEqual([`connected ${key.keyId.slice(0, 12)}`]);
    await world.core.message(socket, JSON.stringify({ id: "1", type: "hello", body: { origin: "https://mdm.acme.com", version: "0.1.0" } }));
    expect(handled).toEqual(['true hello {"origin":"https://mdm.acme.com","version":"0.1.0"}']);
    expect(socket.last()).toEqual({ id: "1", ok: { hosted: false, claimed: true, limits: [] } });
  });

  it("refuses a signature over another nonce, a key whose ID is not the socket's, and requests before auth", async () => {
    const key = await serverKey();
    const other = await serverKey();
    const world = harness();

    const replayed = world.open(key.keyId);
    await world.core.message(replayed, JSON.stringify({ type: "auth", public_key: key.publicKey, signature: await sign(key, bytesToBase64(new Uint8Array(32))) }));
    expect(replayed.closed?.code).toBe(CLOSE_AUTH_FAILED);

    const impostor = world.open(key.keyId);
    await world.core.message(impostor, JSON.stringify({ type: "auth", public_key: other.publicKey, signature: await sign(other, String(impostor.last().nonce)) }));
    expect(impostor.closed?.code).toBe(CLOSE_AUTH_FAILED);

    const early = world.open(key.keyId);
    await world.core.message(early, JSON.stringify({ id: "1", type: "hello", body: {} }));
    expect(early.closed?.code).toBe(CLOSE_AUTH_FAILED);

    const garbage = world.open(key.keyId);
    await world.core.message(garbage, "not json");
    expect(garbage.closed?.code).toBe(CLOSE_PROTOCOL_ERROR);

    expect(world.events).toEqual([]);
    expect(await world.core.request({ type: "usage", body: {} })).toMatchObject({ error: { code: "not_connected" } });
  });

  it("closes a socket that never authenticates", async () => {
    const key = await serverKey();
    const world = harness();
    const socket = world.open(key.keyId);
    world.advance(10_000);
    expect(socket.closed?.code).toBe(CLOSE_AUTH_FAILED);
  });

  it("matches each reply to its request, whatever order the server answers in", async () => {
    const key = await serverKey();
    const world = harness();
    const socket = await world.connect(key);
    const first = world.core.request({ type: "set_limit", body: { tenant_id: "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV", limit: 5 } });
    const second = world.core.request({ type: "usage", body: {} });
    const [firstFrame, secondFrame] = socket.sent.slice(-2);
    expect(firstFrame).toMatchObject({ type: "set_limit", body: { tenant_id: "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV", limit: 5 } });
    expect(secondFrame).toMatchObject({ type: "usage", body: {} });
    expect(firstFrame?.id).not.toBe(secondFrame?.id);
    await world.core.message(socket, JSON.stringify({ id: secondFrame?.id, ok: { tenants: [] } }));
    await world.core.message(socket, JSON.stringify({ id: firstFrame?.id, error: { code: "unknown_tenant", message: "No such tenant" } }));
    expect(await second).toEqual({ ok: { tenants: [] } });
    expect(await first).toEqual({ error: { code: "unknown_tenant", message: "No such tenant" } });
  });

  it("gives up on a request after 10 seconds and ignores the late reply", async () => {
    const key = await serverKey();
    const world = harness();
    const socket = await world.connect(key);
    const pending = world.core.request({ type: "usage", body: {} });
    const frame = socket.last();
    world.advance(9999);
    let settled = false;
    void pending.then(() => (settled = true));
    await Promise.resolve();
    expect(settled).toBe(false);
    world.advance(1);
    expect(await pending).toMatchObject({ error: { code: "timeout" } });
    await world.core.message(socket, JSON.stringify({ id: frame.id, ok: { tenants: [] } }));
    expect(socket.closed).toBeNull();
  });

  it("sends to the most recently active socket and tracks connected across sockets", async () => {
    const key = await serverKey();
    const world = harness();
    const a = await world.connect(key);
    world.tick(5);
    const b = await world.connect(key);
    world.tick(5);
    await world.core.message(a, JSON.stringify({ id: "9", type: "tenants", body: { tenants: [] } }));
    void world.core.request({ type: "usage", body: {} });
    expect(a.last()).toMatchObject({ type: "usage" });
    expect(b.sent.some((frame) => frame.type === "usage")).toBe(false);

    const pending = world.core.request({ type: "usage", body: {} });
    await world.close(a);
    expect(await pending).toMatchObject({ error: { code: "disconnected" } });
    expect(world.events.filter((event) => event.startsWith("disconnected"))).toEqual([]);
    void world.core.request({ type: "usage", body: {} });
    expect(b.last()).toMatchObject({ type: "usage" });
    await world.close(b);
    expect(world.events.filter((event) => event.startsWith("disconnected"))).toEqual([`disconnected ${key.keyId.slice(0, 12)}`]);
  });

  it("sends a handler's follow-up requests after its reply", async () => {
    const key = await serverKey();
    const world = harness(async () => ({
      reply: { ok: {} },
      followUps: [{ type: "set_limit", body: { tenant_id: "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV", limit: 5 } }],
    }));
    const socket = await world.connect(key);
    await world.core.message(socket, JSON.stringify({ id: "2", type: "tenants", body: { tenants: [] } }));
    expect(socket.sent.slice(-2)).toEqual([
      { id: "2", ok: {} },
      { id: expect.any(String), type: "set_limit", body: { tenant_id: "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV", limit: 5 } },
    ]);
  });
});
