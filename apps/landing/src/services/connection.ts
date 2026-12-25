import { bytesToBase64 } from "./apple";
import { decodeBase64 } from "./common";
import type { RequestOutcome } from "./connections";
import { DISCONNECTED, NOT_CONNECTED, TIMED_OUT } from "./connections";
import type { CloudRequest, ErrorBody } from "./protocol";
import { challengeFrame, errorFrame, okFrame, parseFrame, requestFrame } from "./protocol";
import { CONNECT_NONCE_BYTES, connectMessage, keyFingerprint, verifyMlDsa65 } from "./signing";

export const CLOSE_AUTH_FAILED = 4001;
export const CLOSE_PROTOCOL_ERROR = 4002;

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
  readonly nonce: string;
  readonly publicKey: string | null;
  readonly activeAt: number;
}

export interface Handled {
  readonly reply: RequestOutcome;
  readonly followUps: readonly CloudRequest[];
}

export interface ConnectionDeps<S extends ConnectionSocket> {
  readonly sockets: () => readonly S[];
  readonly now: () => number;
  readonly random: (length: number) => Uint8Array<ArrayBuffer>;
  readonly timeoutMs: number;
  readonly setTimer: (run: () => void, ms: number) => Timer;
  readonly connected: (keyId: string, publicKey: string) => Promise<void>;
  readonly disconnected: (keyId: string) => Promise<void>;
  readonly handle: (keyId: string, type: string, body: unknown) => Promise<Handled>;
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

  private write(socket: S, state: SocketState) {
    socket.serializeAttachment(state);
  }

  private authenticated(except?: S): S[] {
    return this.deps.sockets().filter((socket) => socket !== except && typeof this.state(socket)?.publicKey === "string");
  }

  open(socket: S, keyId: string) {
    const nonce = bytesToBase64(this.deps.random(CONNECT_NONCE_BYTES));
    this.write(socket, { keyId, nonce, publicKey: null, activeAt: this.deps.now() });
    socket.send(JSON.stringify(challengeFrame(nonce)));
    this.deps.setTimer(() => {
      if (this.state(socket)?.publicKey === null) socket.close(CLOSE_AUTH_FAILED, "authentication timed out");
    }, this.deps.timeoutMs);
  }

  async message(socket: S, data: string | ArrayBuffer) {
    const state = this.state(socket);
    const frame = typeof data === "string" ? parseFrame(data) : null;
    if (!state || !frame) {
      socket.close(CLOSE_PROTOCOL_ERROR, "invalid frame");
      return;
    }
    if (state.publicKey === null) {
      if (frame.kind !== "auth" || !(await this.verify(state, frame.public_key, frame.signature))) {
        socket.close(CLOSE_AUTH_FAILED, "authentication failed");
        return;
      }
      this.write(socket, { ...state, publicKey: frame.public_key, activeAt: this.deps.now() });
      await this.deps.connected(state.keyId, frame.public_key);
      return;
    }
    this.write(socket, { ...state, activeAt: this.deps.now() });
    switch (frame.kind) {
      case "auth":
        socket.close(CLOSE_PROTOCOL_ERROR, "already authenticated");
        return;
      case "request": {
        const handled = await this.deps.handle(state.keyId, frame.type, frame.body);
        socket.send(JSON.stringify("ok" in handled.reply ? okFrame(frame.id, handled.reply.ok) : errorFrame(frame.id, handled.reply.error)));
        for (const followUp of handled.followUps) void this.request(followUp);
        return;
      }
      case "ok":
      case "error": {
        const pending = this.pending.get(frame.id);
        if (!pending || pending.socket !== socket) return;
        this.pending.delete(frame.id);
        pending.timer.cancel();
        pending.resolve(frame.kind === "ok" ? { ok: frame.ok } : { error: frame.error });
        return;
      }
    }
  }

  private async verify(state: SocketState, publicKey: string, signature: string) {
    const key = decodeBase64(publicKey);
    const signed = decodeBase64(signature);
    const nonce = decodeBase64(state.nonce);
    if (!key || !signed || !nonce) return false;
    if ((await keyFingerprint(key)) !== state.keyId) return false;
    return verifyMlDsa65(key, signed, connectMessage(nonce));
  }

  async closed(socket: S) {
    const state = this.state(socket);
    for (const [id, pending] of this.pending) {
      if (pending.socket !== socket) continue;
      this.pending.delete(id);
      pending.timer.cancel();
      pending.resolve(failure(DISCONNECTED, "The server disconnected before it answered."));
    }
    if (typeof state?.publicKey !== "string") return;
    if (this.authenticated(socket).length === 0) await this.deps.disconnected(state.keyId);
  }

  private target(): S | null {
    let best: S | null = null;
    let bestAt = Number.NEGATIVE_INFINITY;
    for (const socket of this.authenticated()) {
      const at = this.state(socket)?.activeAt ?? 0;
      if (at >= bestAt) {
        best = socket;
        bestAt = at;
      }
    }
    return best;
  }

  request(request: CloudRequest): Promise<RequestOutcome> {
    const socket = this.target();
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
