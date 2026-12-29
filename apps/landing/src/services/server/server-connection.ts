import { DurableObject } from "cloudflare:workers";
import { ConnectionCore, expiredNonces } from "../tenancy/connection";
import type { RequestOutcome } from "../tenancy/connections";
import { CONNECT_PATH } from "../core/paths";
import type { CloudRequest } from "../tenancy/protocol";
import { REQUEST_TIMEOUT_MS } from "../tenancy/protocol";
import { apnsQuota, apnsQuotaKey } from "./server-messages";
import { claimedKeyId, CONNECT_SKEW_SECONDS, KEY_HEADER } from "../trust/signing";

const services = () => import("../edge/worker").then((module) => module.servicesApp());

const NONCE_PREFIX = "nonce:";

export class ServerConnection extends DurableObject<Env> {
  private readonly core: ConnectionCore<WebSocket>;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
    this.core = new ConnectionCore<WebSocket>({
      audience: new URL(env.PUBLIC_URL).origin,
      sockets: () => ctx.getWebSockets(),
      now: () => Date.now(),
      random: (length) => crypto.getRandomValues(new Uint8Array(length)),
      timeoutMs: REQUEST_TIMEOUT_MS,
      setTimer: (run, ms) => {
        const timer = setTimeout(run, ms);
        return { cancel: () => clearTimeout(timer) };
      },
      pongAt: (socket) => ctx.getWebSocketAutoResponseTimestamp(socket)?.getTime() ?? null,
      remember: (nonce, timestamp) => this.remember(nonce, timestamp),
      handle: async (keyId, type, body, context) => (await services()).server.handle(keyId, type, body, { ...context, reserveApns: () => this.reserveApns() }),
    });
  }

  private async remember(nonce: string, timestamp: number): Promise<boolean> {
    const stale = Math.floor(Date.now() / 1000) - CONNECT_SKEW_SECONDS;
    const seen = await this.ctx.storage.list<number>({ prefix: NONCE_PREFIX });
    const expired = expiredNonces(seen, stale);
    if (expired.length > 0) await this.ctx.storage.delete(expired);
    if (seen.has(NONCE_PREFIX + nonce)) return false;
    await this.ctx.storage.put(NONCE_PREFIX + nonce, timestamp);
    return true;
  }

  private async reserveApns(): Promise<boolean> {
    const now = Date.now();
    const used = (await this.ctx.storage.get<number>(apnsQuotaKey(now))) ?? 0;
    const decision = apnsQuota(used, now);
    if (!decision.allowed) return false;
    await this.ctx.storage.put(decision.key, decision.nextUsed);
    return true;
  }

  override async fetch(request: Request): Promise<Response> {
    const state = await this.core.accept(request.headers, request.headers.get("cf-connecting-ip")?.trim() || null);
    if (!state) return Response.json({ code: "unauthorized", message: "The upgrade's signature, time or nonce is not valid." }, { status: 401 });
    const pair = new WebSocketPair();
    const [client, server] = [pair[0], pair[1]];
    this.ctx.acceptWebSocket(server);
    this.core.open(server, state);
    return new Response(null, { status: 101, webSocket: client });
  }

  override async webSocketMessage(socket: WebSocket, message: string | ArrayBuffer) {
    await this.core.message(socket, message);
  }

  override webSocketClose(socket: WebSocket) {
    this.core.closed(socket);
  }

  override webSocketError(socket: WebSocket) {
    this.core.closed(socket);
  }

  async request(request: CloudRequest): Promise<RequestOutcome> {
    return this.core.request(request);
  }

  origin(): string | null {
    return this.core.origin();
  }
}

export const isConnectRequest = (request: Request) => new URL(request.url).pathname === CONNECT_PATH;

export async function connect(request: Request, exports: Cloudflare.Exports): Promise<Response> {
  if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
    return Response.json({ code: "upgrade_required", message: "Connect with a WebSocket." }, { status: 426 });
  }
  const keyId = await claimedKeyId(request.headers);
  if (!keyId) {
    return Response.json({ code: "invalid_request", message: `Send the server's ML-DSA-65 public key in ${KEY_HEADER}.` }, { status: 400 });
  }
  return exports.ServerConnection.getByName(keyId).fetch(request);
}
