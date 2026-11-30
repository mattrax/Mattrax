import { makeApnsService } from "@mattrax/apns";
import { NodePushTransport } from "@mattrax/apns/node";
import type { ApnsService } from "@mattrax/apns";

export type DirectApnsOptions = {
  /** Backstop for one APNs exchange. Defaults to the shared request timeout. */
  readonly timeoutMs?: number;
  /** Override Apple's endpoint for tests or an APNs proxy. */
  readonly endpoint?: string;
};

/**
 * Direct APNs delivery for the self-hosted Node process.
 *
 * The transport is deliberately built without default credentials: the push
 * path attaches the target tenant's certificate and decrypted private key to
 * each request, so nothing is cached at module scope and two tenants can never
 * share a credential. Each push opens its own HTTP/2 session to Apple.
 */
export const directApns = (options: DirectApnsOptions = {}): ApnsService.Service =>
  makeApnsService(
    NodePushTransport({
      ...(options.timeoutMs === undefined ? {} : { timeoutMs: options.timeoutMs }),
      ...(options.endpoint === undefined ? {} : { endpoint: options.endpoint }),
    }),
  );
