import type { RequestOutcome } from "./connections";
import { DISCONNECTED, NOT_CONNECTED, TIMED_OUT } from "./connections";
import type { CloudRequest, ErrorBody, ErrorFrame, OkFrame } from "./protocol";
import { errorFrame, okFrame, parseFrame, requestFrame } from "./protocol";
import { verifyConnect } from "../trust/signing";

export const CLOSE_PROTOCOL_ERROR = 4002;
export const CLOSE_LOST = 4004;
export const LOST_AFTER_MS = 75_000;

export const expiredNonces = (seen: ReadonlyMap<string, number>, staleBefore: number): string[] =>
  [...seen].flatMap(([key, at]) => (at < staleBefore ? [key] : []));

export interface ConnectionSocket {
  send(message: string): void;
  close(code?: number, reason?: string): void;
  serializeAttachment(value: SocketState): void;
  deserializeAttachment(): SocketState | null;
}

export interface Timer {
  readonly cancel: () => void;
}

export interface SocketState {
  readonly keyId: string;
  readonly openedAt: number;
  readonly ip: string | null;
  readonly origin: string | null;
}

export interface Handled {
  readonly reply: RequestOutcome;
  readonly origin?: string;
}

export interface SocketContext {
  readonly ip: string | null;
}

export interface ConnectionDeps<S extends ConnectionSocket> {
  readonly audience: string;
  readonly sockets: () => readonly S[];
  readonly now: () => number;
  readonly random: (length: number) => Uint8Array<ArrayBuffer>;
  readonly timeoutMs: number;
  readonly setTimer: (run: () => void, ms: number) => Timer;
  readonly pongAt: (socket: S) => number | null;
  /** Records an upgrade's nonce until its timestamp is stale; false when it was seen before. */
  readonly remember: (nonce: string, timestamp: number) => Promise<boolean>;
  readonly handle: (keyId: string, type: string, body: unknown, context: SocketContext) => Promise<Handled>;
}

interface Pending<S> {
  readonly socket: S;
  readonly timer: Timer;
  readonly resolve: (outcome: RequestOutcome) => void;
}

const hex = (bytes: Uint8Array) => Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");

const failure = (code: string, message: string): { readonly error: ErrorBody } => ({ error: { code, message } });

export class ConnectionCore<S extends ConnectionSocket> {
  private readonly pending = new Map<string, Pending<S>>();

  constructor(private readonly deps: ConnectionDeps<S>) {}

  state(socket: S): SocketState | null {
    return socket.deserializeAttachment() ?? null;
  }

  /** The socket an upgrade may open: one whose signature proves its key, once. */
  async accept(headers: Headers, ip: string | null): Promise<SocketState | null> {
    const now = this.deps.now();
    const connect = await verifyConnect(headers, this.deps.audience, Math.floor(now / 1000));
    if (!connect || !(await this.deps.remember(connect.nonce, connect.timestamp))) return null;
    return { keyId: connect.keyId, openedAt: now, ip, origin: null };
  }

  open(socket: S, state: SocketState) {
    socket.serializeAttachment(state);
  }

  async message(socket: S, data: string | ArrayBuffer) {
    const frame = typeof data === "string" ? parseFrame(data) : null;
    const state = this.state(socket);
    if (!state || !frame) {
      socket.close(CLOSE_PROTOCOL_ERROR, "invalid frame");
      return;
    }
    if (frame.kind !== "request") {
      this.settle(socket, frame);
      return;
    }
    const handled = await this.deps.handle(state.keyId, frame.type, frame.body, { ip: state.ip });
    const current = this.state(socket);
    if (handled.origin !== undefined && current) socket.serializeAttachment({ ...current, origin: handled.origin });
    socket.send(JSON.stringify("ok" in handled.reply ? okFrame(frame.id, handled.reply.ok) : errorFrame(frame.id, handled.reply.error)));
  }

  private settle(socket: S, frame: OkFrame | ErrorFrame) {
    const pending = this.pending.get(frame.id);
    if (!pending || pending.socket !== socket) return;
    this.pending.delete(frame.id);
    pending.timer.cancel();
    pending.resolve(frame.kind === "ok" ? { ok: frame.ok } : { error: frame.error });
  }

  closed(socket: S) {
    for (const [id, pending] of this.pending) {
      if (pending.socket !== socket) continue;
      this.pending.delete(id);
      pending.timer.cancel();
      pending.resolve(failure(DISCONNECTED, "The server disconnected before it answered."));
    }
  }

  /** Open sockets, most recently active first. A socket silent too long is closed instead. */
  private live(): S[] {
    const now = this.deps.now();
    const live: { socket: S; at: number; index: number }[] = [];
    for (const [index, socket] of this.deps.sockets().entries()) {
      const state = this.state(socket);
      if (!state) continue;
      const at = Math.max(state.openedAt, this.deps.pongAt(socket) ?? 0);
      if (now - at <= LOST_AFTER_MS) {
        live.push({ socket, at, index });
        continue;
      }
      socket.close(CLOSE_LOST, "no frames");
      this.closed(socket);
    }
    return live.sort((a, b) => b.at - a.at || b.index - a.index).map((entry) => entry.socket);
  }

  origin(): string | null {
    const [first] = this.live();
    return first ? (this.state(first)?.origin ?? null) : null;
  }

  request(request: CloudRequest): Promise<RequestOutcome> {
    const [socket] = this.live();
    if (!socket) return Promise.resolve(failure(NOT_CONNECTED, "The server is not connected."));
    const id = `c_${hex(this.deps.random(8))}`;
    return new Promise<RequestOutcome>((resolve) => {
      const timer = this.deps.setTimer(() => {
        if (!this.pending.delete(id)) return;
        resolve(failure(TIMED_OUT, "The server did not answer in time."));
      }, this.deps.timeoutMs);
      this.pending.set(id, { socket, timer, resolve });
      try {
        socket.send(JSON.stringify(requestFrame(id, request)));
      } catch {
        this.pending.delete(id);
        timer.cancel();
        resolve(failure(DISCONNECTED, "The server disconnected before it answered."));
      }
    });
  }
}
