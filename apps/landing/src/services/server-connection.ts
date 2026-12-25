import { DurableObject } from "cloudflare:workers";
import { ConnectionCore } from "./connection";
import type { RequestOutcome } from "./connections";
import { CONNECT_PATH } from "./paths";
import type { CloudRequest } from "./protocol";
import { REQUEST_TIMEOUT_MS } from "./protocol";
import { APNS_SIGNS_PER_DAY } from "./server-messages";
import { isKeyId, KEY_ID_HEADER } from "./signing";

const services = () => import("./worker").then((module) => module.servicesApp());

const today = () => new Date().toISOString().slice(0, 10);

const SWEEP_EVERY_MS = 60_000;

export class ServerConnection extends DurableObject<Env> {
  private readonly core: ConnectionCore<WebSocket>;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
    this.core = new ConnectionCore<WebSocket>({
      sockets: () => ctx.getWebSockets(),
      now: () => Date.now(),
      random: (length) => crypto.getRandomValues(new Uint8Array(length)),
      timeoutMs: REQUEST_TIMEOUT_MS,
      setTimer: (run, ms) => {
        const timer = setTimeout(run, ms);
        return { cancel: () => clearTimeout(timer) };
      },
      pongAt: (socket) => ctx.getWebSocketAutoResponseTimestamp(socket)?.getTime() ?? null,
      connected: async (keyId, publicKey, ip) => (await services()).server.connected(keyId, publicKey, ip),
      disconnected: async (keyId) => (await services()).server.disconnected(keyId),
      seen: async (keyId) => (await services()).server.seen(keyId),
      handle: async (keyId, type, body, ip) => (await services()).server.handle(keyId, type, body, { reserveApns: () => this.reserveApns(), ip }),
    });
  }

  private async reserveApns(): Promise<boolean> {
    const key = `apns:${today()}`;
    const used = (await this.ctx.storage.get<number>(key)) ?? 0;
    if (used >= APNS_SIGNS_PER_DAY) return false;
    await this.ctx.storage.put(key, used + 1);
    return true;
  }

  override async fetch(request: Request): Promise<Response> {
    const keyId = request.headers.get(KEY_ID_HEADER) ?? "";
    const pair = new WebSocketPair();
    const [client, server] = [pair[0], pair[1]];
    this.ctx.acceptWebSocket(server);
    this.core.open(server, keyId, request.headers.get("cf-connecting-ip")?.trim() || null);
    if ((await this.ctx.storage.getAlarm()) === null) await this.ctx.storage.setAlarm(Date.now() + SWEEP_EVERY_MS);
    return new Response(null, { status: 101, webSocket: client });
  }

  override async alarm() {
    if (await this.core.sweep()) await this.ctx.storage.setAlarm(Date.now() + SWEEP_EVERY_MS);
  }

  override async webSocketMessage(socket: WebSocket, message: string | ArrayBuffer) {
    await this.core.message(socket, message);
  }

  override async webSocketClose(socket: WebSocket) {
    await this.core.closed(socket);
  }

  override async webSocketError(socket: WebSocket) {
    await this.core.closed(socket);
  }

  async request(request: CloudRequest): Promise<RequestOutcome> {
    return this.core.request(request);
  }
}

export const isConnectRequest = (request: Request) => new URL(request.url).pathname === CONNECT_PATH;

export function connect(request: Request, exports: Cloudflare.Exports): Promise<Response> | Response {
  if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
    return Response.json({ code: "upgrade_required", message: "Connect with a WebSocket." }, { status: 426 });
  }
  const keyId = request.headers.get(KEY_ID_HEADER) ?? "";
  if (!isKeyId(keyId)) {
    return Response.json({ code: "invalid_request", message: `Send the server key ID in ${KEY_ID_HEADER}.` }, { status: 400 });
  }
  return exports.ServerConnection.getByName(keyId).fetch(request);
}
