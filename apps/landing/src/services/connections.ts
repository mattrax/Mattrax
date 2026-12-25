import { Context, Data, Effect, Layer } from "effect";
import type { CloudReplies, CloudRequest, ErrorBody } from "./protocol";
import { parseCloudReply } from "./protocol";

export type RequestOutcome = { readonly ok: unknown } | { readonly error: ErrorBody };

export const NOT_CONNECTED = "not_connected";
export const TIMED_OUT = "timeout";
export const DISCONNECTED = "disconnected";

export class ServerRequestFailed extends Data.TaggedError("ServerRequestFailed")<{ readonly keyId: string; readonly error: ErrorBody }> {
  get notConnected() {
    return this.error.code === NOT_CONNECTED;
  }
}

export interface ServerConnectionStub {
  readonly request: (request: CloudRequest) => Promise<RequestOutcome>;
}

export class Connections extends Context.Service<
  Connections,
  {
    readonly request: <R extends CloudRequest>(keyId: string, request: R) => Effect.Effect<CloudReplies[R["type"]], ServerRequestFailed>;
  }
>()("mattrax/services/Connections") {
  static readonly layer = (stub: (keyId: string) => ServerConnectionStub) =>
    Layer.succeed(Connections, {
      request: <R extends CloudRequest>(keyId: string, request: R) =>
        Effect.tryPromise({
          try: () => stub(keyId).request(request),
          catch: (cause) => new ServerRequestFailed({ keyId, error: { code: "unavailable", message: String(cause) } }),
        }).pipe(
          Effect.flatMap((outcome) => {
            if ("error" in outcome) return Effect.fail(new ServerRequestFailed({ keyId, error: outcome.error }));
            const reply = parseCloudReply(request.type, outcome.ok) as CloudReplies[R["type"]] | null;
            return reply === null
              ? Effect.fail(new ServerRequestFailed({ keyId, error: { code: "invalid_reply", message: `The server's ${request.type} reply is malformed.` } }))
              : Effect.succeed(reply);
          }),
        ),
    });
}
