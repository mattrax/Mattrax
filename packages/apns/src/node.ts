import http2 from "node:http2";
import { Effect } from "effect";
import { ApnsServiceLayer } from "./service.js";
import {
  APNS_PRODUCTION_ENDPOINT,
  APNS_REQUEST_TIMEOUT_MS,
  ApnsError,
  buildApnsRequest,
} from "./transport.js";
import type { ApnsPushTransport } from "./transport.js";

const rejected = (status: number, text: string) =>
  `APNs rejected push (HTTP ${status})${text ? `: ${text}` : ""}`;

/**
 * Direct HTTP/2 delivery using the tenant's APNs client certificate.
 *
 * Node-only: this module imports `node:http2` and is exported from the
 * `@mattrax/apns/node` subpath so the Worker entry never pulls it in.
 *
 * The whole connect + request lifecycle is bounded by `timeoutMs` (default
 * {@link APNS_REQUEST_TIMEOUT_MS}); on expiry or error the HTTP/2 session is
 * destroyed so a hung Apple gateway cannot pin the request open.
 */
export function NodePushTransport(defaults?: {
  readonly certPem?: string;
  readonly privateKeyPem?: string;
  readonly timeoutMs?: number;
  /** Override the Apple endpoint (tests, or an APNs proxy). */
  readonly endpoint?: string;
  /** Injectable connect seam; defaults to node:http2.connect. */
  readonly connect?: typeof http2.connect;
}): ApnsPushTransport {
  const timeoutMs = defaults?.timeoutMs ?? APNS_REQUEST_TIMEOUT_MS;
  const endpoint = defaults?.endpoint ?? APNS_PRODUCTION_ENDPOINT;
  const connect = defaults?.connect ?? http2.connect;

  return {
    name: "node",
    available: true,
    push: (input) => {
      const certPem = input.certPem ?? defaults?.certPem;
      const privateKeyPem = input.privateKeyPem ?? defaults?.privateKeyPem;

      if (!certPem || !privateKeyPem)
        return Effect.fail(
          new ApnsError({
            message: "APNs push requires a certificate and private key for this transport",
            reason: "certificate",
          }),
        );

      return Effect.scoped(
        Effect.gen(function* () {
          const request = buildApnsRequest(input, endpoint);
          const url = new URL(request.url);
          const body = Buffer.from(request.body);

          const client = yield* Effect.acquireRelease(
            Effect.try({
              try: () =>
                connect(url.origin, {
                  cert: certPem,
                  key: privateKeyPem,
                }),
              catch: (cause) =>
                new ApnsError({ message: "APNs connection failed", cause, reason: "connect" }),
            }),
            (client) =>
              Effect.sync(() => {
                // `close` only waits for existing streams; `destroy`
                // guarantees the socket (and any in-flight TLS handshake) is
                // released when the request succeeds, fails or is interrupted.
                try {
                  client.close();
                } catch {
                  // The socket may already be closed; destroy still releases it.
                }

                try {
                  client.destroy();
                } catch {
                  // Already destroyed by a concurrent failure path.
                }
              }),
          );

          const timeoutError = () =>
            new ApnsError({
              message: `APNs request timed out after ${timeoutMs}ms`,
              reason: "timeout",
            });

          return yield* Effect.callback<void, ApnsError>((resume) => {
            let status = 0;
            const chunks: Buffer[] = [];

            const fail = (cause: unknown) => {
              resume(
                Effect.fail(
                  cause instanceof ApnsError
                    ? cause
                    : new ApnsError({ message: "APNs request failed", cause, reason: "request" }),
                ),
              );
            };

            const onClientError = (cause: unknown) => fail(cause);
            const onRequestError = (cause: unknown) => fail(cause);
            const onResponse = (headers: http2.IncomingHttpHeaders) => {
              status = Number(headers[":status"] ?? 0);
            };
            const onData = (chunk: Buffer) => chunks.push(Buffer.from(chunk));
            const onEnd = () => {
              if (status === 200) {
                resume(Effect.void);

                return;
              }

              const text = Buffer.concat(chunks).toString("utf8");

              resume(
                Effect.fail(new ApnsError({ message: rejected(status, text), reason: "rejected" })),
              );
            };

            try {
              // Covers a stalled TCP/TLS connect as well as an idle socket.
              client.setTimeout(timeoutMs, () => fail(timeoutError()));
              client.on("error", onClientError);

              const req = client.request({
                ":method": request.method,
                ":path": url.pathname + url.search,
                ...request.headers,
              });

              req.on("response", onResponse);
              req.on("data", onData);
              req.on("error", onRequestError);
              req.on("end", onEnd);
              req.end(body);

              return Effect.sync(() => {
                client.off("error", onClientError);
                req.off("response", onResponse);
                req.off("data", onData);
                req.off("error", onRequestError);
                req.off("end", onEnd);
              });
            } catch (error) {
              fail(error);

              return Effect.void;
            }
          }).pipe(
            Effect.timeoutOrElse({
              duration: timeoutMs,
              orElse: () => Effect.fail(timeoutError()),
            }),
          );
        }),
      );
    },
  };
}

/**
 * Backwards-compatible constructor: a Node HTTP/2 transport preconfigured with
 * one certificate/key pair. Used by single-certificate whitelabel deployments.
 */
export const ApnsServiceLive = (certPem: string, keyPem: string) =>
  ApnsServiceLayer(NodePushTransport({ certPem, privateKeyPem: keyPem }));

/** Direct delivery for Node hosts using each tenant's certificate. */
export const ApnsServiceNode = ApnsServiceLayer(NodePushTransport());
