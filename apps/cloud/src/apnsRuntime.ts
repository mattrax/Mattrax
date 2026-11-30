import { makeApnsService, NoopPushTransport, RelayPushTransport } from "@mattrax/apns";
import type { ApnsService } from "@mattrax/apns";

export type HostedRelayApnsOptions = {
  /** Hosted services APNs relay endpoint. */
  readonly relayUrl: string;
  /** Hosted Cloud service token; signs the relay request with HMAC-SHA256. */
  readonly servicesToken?: string;
  /** Self-hosted licence key used as the relay bearer token. */
  readonly licenseKey?: string;
};

/**
 * The Cloudflare Worker cannot attach a different tenant client certificate to
 * a single `fetch`, so its APNs delivery stays on the hosted relay. A
 * self-hosted or Node host supplies a direct transport instead (see
 * `@mattrax/docker`), which lets this helper remain the Worker default.
 */
export const hostedRelayApns = ({
  relayUrl,
  servicesToken,
  licenseKey,
}: HostedRelayApnsOptions): ApnsService.Service =>
  makeApnsService(
    servicesToken
      ? RelayPushTransport({ url: relayUrl, secret: servicesToken })
      : licenseKey
        ? RelayPushTransport({ url: relayUrl, token: licenseKey })
        : NoopPushTransport(
            "APNs push relay is not configured; devices will poll for changes instead",
          ),
  );
