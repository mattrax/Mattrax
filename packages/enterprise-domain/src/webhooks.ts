import { WebhookDeliveryId, WebhookEventId, WebhookId } from "@mattrax/crypto";
import { Schema } from "effect";

/**
 * Outbound webhook definitions shared by the API, dashboard and delivery
 * worker.
 *
 * An endpoint subscribes to a list of event names. Event filters are a JSON
 * array; an empty array means "all events" so an endpoint created before a new
 * event existed keeps receiving it.
 */

export const WEBHOOK_EVENT_TYPES = [
  "device.enrolled",
  "device.unenrolled",
  "device.command_failed",
  "device.declaration_invalid",
  "device.push_invalid_token",
  "device.compliance_changed",
  "device.entra_compliance_changed",
  "policy.deployment_failed",
  "enrollment.attempt_failed",
  "restricted_software.violation",
  "security.threat_detected",
  "security.agent_unhealthy",
  "software.licence_over_allocated",
  "software.licence_unused",
] as const;

export type WebhookEventType = (typeof WEBHOOK_EVENT_TYPES)[number];

/** Test-only event sent by `POST .../webhooks/:id/test`. Never filterable. */
export const WEBHOOK_TEST_EVENT = "webhook.test" as const;

export const WEBHOOK_EVENT_LABELS: Record<WebhookEventType, string> = {
  "device.enrolled": "Device enrolled",
  "device.unenrolled": "Device unenrolled",
  "device.command_failed": "Device command failed",
  "device.declaration_invalid": "Declaration invalid",
  "device.push_invalid_token": "Push token invalid",
  "device.compliance_changed": "Compliance changed",
  "device.entra_compliance_changed": "Entra compliance changed",
  "policy.deployment_failed": "Policy deployment failed",
  "enrollment.attempt_failed": "Enrollment attempt failed",
  "restricted_software.violation": "Restricted software violation",
  "security.threat_detected": "Malware detected",
  "security.agent_unhealthy": "Endpoint agent unhealthy",
  "software.licence_over_allocated": "Software licence over-allocated",
  "software.licence_unused": "Software licence unused",
};

/**
 * Header names used by every delivery. The signature header is
 * `t=<unix-seconds>,v1=<hex HMAC-SHA256(secret, "<t>." + rawBody)>`
 * (Stripe-compatible shape). See docs/admin/operations.md.
 */
export const WEBHOOK_SIGNATURE_HEADER = "X-Mattrax-Signature";

export const WEBHOOK_TIMESTAMP_HEADER = "X-Mattrax-Timestamp";

export const WEBHOOK_EVENT_HEADER = "X-Mattrax-Event";

export const WEBHOOK_DELIVERY_HEADER = "X-Mattrax-Delivery";

export const WEBHOOK_SECRET_PREFIX = "whsec_";

/** Reject deliveries whose timestamp is more than five minutes old. */
export const WEBHOOK_SIGNATURE_TOLERANCE_SECONDS = 5 * 60;

export const webhookSignatureMessage = (timestamp: number | string, body: string) =>
  `${timestamp}.${body}`;

export type ParsedWebhookSignature = {
  readonly timestamp: number | null;
  readonly signatures: ReadonlyArray<string>;
};

/** Parse a `t=...,v1=...` signature header. Unknown scheme parts are ignored. */
export const parseWebhookSignatureHeader = (value: string): ParsedWebhookSignature => {
  let timestamp: number | null = null;
  const signatures: string[] = [];

  for (const part of value.split(",")) {
    const [scheme, ...rest] = part.trim().split("=");
    const payload = rest.join("=");

    if (!scheme || !payload) continue;

    if (scheme === "t") {
      const parsed = Number(payload);

      if (Number.isSafeInteger(parsed) && parsed > 0) timestamp = parsed;
    } else if (scheme === "v1") signatures.push(payload.trim());
  }

  return { timestamp, signatures };
};

const IPV4 = /^(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)$/;

const BLOCKED_HOST_SUFFIXES = [
  ".localhost",
  ".local",
  ".internal",
  ".localdomain",
  ".home.arpa",
  ".lan",
  ".test",
  ".invalid",
];

const BLOCKED_HOSTS = new Set(["localhost", "localhost.localdomain", "ip6-localhost"]);

const ipv4Parts = (value: string) => value.split(".").map(Number);

/**
 * RFC 1918 plus loopback, link-local, CGNAT, documentation, benchmarking and
 * multicast ranges. Anything this deployment cannot deliver to on the public
 * internet is rejected, so the answer is deliberately conservative.
 */
const isBlockedIpv4 = (value: string): boolean => {
  if (!IPV4.test(value)) return false;
  const [a = 0, b = 0] = ipv4Parts(value);

  if (a === 0 || a === 10 || a === 127) return true;

  if (a === 169 && b === 254) return true;

  if (a === 172 && b >= 16 && b <= 31) return true;

  if (a === 192 && b === 168) return true;

  if (a === 100 && b >= 64 && b <= 127) return true;

  // 192.0.0.0/24 IETF protocol assignments, 192.0.2.0/24 TEST-NET-1,
  // 192.88.99.0/24 6to4 relay anycast.
  if (a === 192 && (b === 0 || b === 88)) return true;

  if (a === 198 && (b === 18 || b === 19)) return true;

  if (a === 198 && b === 51) return true;

  if (a === 203 && b === 0) return true;

  if (a >= 224) return true;

  return false;
};

const embeddedIpv4Blocked = (high: number, low: number): boolean =>
  isBlockedIpv4(`${high >> 8}.${high & 0xff}.${low >> 8}.${low & 0xff}`);

/**
 * Parse an IPv6 address into its eight hextets without relying on a URL parser,
 * because DNS answers may use any valid spelling (compressed, uppercase,
 * dotted-quad tail). Returns null for anything that is not exactly one address.
 */
export const parseIpv6Hextets = (input: string): ReadonlyArray<number> | null => {
  let value = input.trim().toLowerCase();

  if (value.startsWith("[") && value.endsWith("]")) value = value.slice(1, -1);

  // A zone id is scoped to a link, not a global address, and never belongs in
  // a customer delivery target.
  if (!value.includes(":") || value.includes("%")) return null;

  const lastColon = value.lastIndexOf(":");
  const tail = value.slice(lastColon + 1);

  if (tail.includes(".")) {
    if (!IPV4.test(tail)) return null;
    const [a = 0, b = 0, c = 0, d = 0] = ipv4Parts(tail);
    value = `${value.slice(0, lastColon + 1)}${(((a << 8) | b) >>> 0).toString(16)}:${(((c << 8) | d) >>> 0).toString(16)}`;
  }

  const compression = value.indexOf("::");

  if (compression !== -1 && value.indexOf("::", compression + 1) !== -1) return null;

  const left = compression === -1 ? value : value.slice(0, compression);
  const right = compression === -1 ? "" : value.slice(compression + 2);
  const split = (part: string) => (part === "" ? [] : part.split(":"));
  const leftGroups = split(left);
  const rightGroups = split(right);
  const supplied = leftGroups.length + rightGroups.length;

  if (compression === -1 ? supplied !== 8 : supplied > 7) return null;

  const groups =
    compression === -1
      ? leftGroups
      : [...leftGroups, ...Array.from({ length: 8 - supplied }, () => "0"), ...rightGroups];

  if (groups.length !== 8) return null;

  const hextets: number[] = [];

  for (const group of groups) {
    if (!/^[0-9a-f]{1,4}$/.test(group)) return null;

    hextets.push(Number.parseInt(group, 16));
  }

  return hextets;
};

/**
 * Loopback, unspecified, link-local, ULA, multicast, documentation and the
 * special-use prefixes an outbound delivery must never reach. IPv4-mapped,
 * IPv4-compatible, NAT64 and IPv4-translated forms are classified by the
 * address they embed rather than blocked wholesale.
 */
const isBlockedIpv6Hextets = (hextets: ReadonlyArray<number>): boolean => {
  const [a = 0, b = 0, c = 0, d = 0, e = 0, f = 0, g = 0, h = 0] = hextets;
  const zeroPrefix = (length: number) => hextets.slice(0, length).every((value) => value === 0);

  if (hextets.every((value) => value === 0)) return true;

  // ::ffff:a.b.c.d IPv4-mapped.
  if (zeroPrefix(5) && f === 0xffff) return embeddedIpv4Blocked(g, h);

  // ::ffff:0:a.b.c.d IPv4-translated (RFC 2765).
  if (zeroPrefix(4) && e === 0xffff && f === 0) return embeddedIpv4Blocked(g, h);

  // ::/96 IPv4-compatible (deprecated) and ::1 loopback.
  if (zeroPrefix(6)) return embeddedIpv4Blocked(g, h);

  // 64:ff9b::/96 NAT64 and 64:ff9b:1::/48 local-use NAT64.
  if (a === 0x0064 && b === 0xff9b && c === 0 && d === 0 && e === 0 && f === 0)
    return embeddedIpv4Blocked(g, h);

  if (a === 0x0064 && b === 0xff9b && c === 1) return true;

  // 100::/64 discard-only.
  if (a === 0x0100 && b === 0 && c === 0 && d === 0) return true;

  // 2001::/23 IETF protocol assignments (Teredo, ORCHID, benchmarking).
  // Public allocations start at 2001:200::/23.
  if (a === 0x2001 && b <= 0x01ff) return true;

  // 2001:db8::/32 documentation.
  if (a === 0x2001 && b === 0x0db8) return true;

  // 2002::/16 6to4 embeds an IPv4 address this guard cannot pin.
  if (a === 0x2002) return true;

  // 3fff::/20 documentation.
  if (a === 0x3fff && b <= 0x0fff) return true;

  // fc00::/7 unique local addresses.
  if ((a & 0xfe00) === 0xfc00) return true;

  // fe80::/10 link-local and fec0::/10 deprecated site-local.
  if ((a & 0xffc0) === 0xfe80 || (a & 0xffc0) === 0xfec0) return true;

  // ff00::/8 multicast.
  if ((a & 0xff00) === 0xff00) return true;

  return false;
};

/**
 * Classify one address as returned by DNS or written as a URL literal.
 * Returns null when the address is public, a message when it is not, and a
 * message for input that is not an IP address at all (fail closed: a resolver
 * answer that does not parse must never be treated as public).
 */
export const webhookAddressProblem = (value: string): string | null => {
  const trimmed = value.trim();
  const bare = trimmed.startsWith("[") && trimmed.endsWith("]") ? trimmed.slice(1, -1) : trimmed;

  if (bare.includes(":")) {
    const hextets = parseIpv6Hextets(bare);

    if (!hextets) return "Webhook URLs must not target an invalid address";

    return isBlockedIpv6Hextets(hextets) ? "Webhook URLs must not target a private address" : null;
  }

  if (!IPV4.test(bare)) return "Webhook URLs must not target an invalid address";

  return isBlockedIpv4(bare) ? "Webhook URLs must not target a private address" : null;
};

/**
 * Every answer must be public. A hostname that returns both a public and a
 * private address is rejected: the runtime's connector picks an answer, and a
 * mixed response is exactly how a rebinding record slips through.
 */
export const webhookResolvedAddressProblem = (addresses: ReadonlyArray<string>): string | null => {
  if (addresses.length === 0) return "Webhook URL hostname did not resolve to an address";

  for (const address of addresses) {
    const problem = webhookAddressProblem(address);

    if (problem) return problem;
  }

  return null;
};

export const isWebhookIpLiteral = (hostname: string): boolean => {
  const bare =
    hostname.startsWith("[") && hostname.endsWith("]") ? hostname.slice(1, -1) : hostname;

  return IPV4.test(bare) || bare.includes(":");
};

/**
 * Syntax-level SSRF guard for a customer-supplied delivery URL.
 *
 * It rejects non-HTTPS URLs, credentials in the URL, hostnames that are
 * obviously internal, and IP literals in loopback/private/reserved ranges.
 * A hostname is only checked once it is resolved: callers must also run the
 * resolved-address policy in `@mattrax/mdm-core` before persisting or
 * delivering a URL. This function stays pure and synchronous because the
 * dashboard also uses it for instant form feedback.
 */
export const webhookUrlProblem = (input: string): string | null => {
  const trimmed = input.trim();

  if (!trimmed) return "Enter a webhook URL";

  if (trimmed.length > 2048) return "Webhook URL must be 2048 characters or fewer";
  let url: URL;

  try {
    url = new URL(trimmed);
  } catch {
    return "Enter a valid URL";
  }

  if (url.protocol !== "https:") return "Webhook URLs must use https";

  if (url.username || url.password) return "Webhook URLs must not include credentials";
  const hostname = url.hostname.toLowerCase().replace(/\.$/, "");

  if (!hostname) return "Enter a valid URL";

  if (BLOCKED_HOSTS.has(hostname)) return "Webhook URLs must not target localhost";

  if (BLOCKED_HOST_SUFFIXES.some((suffix) => hostname.endsWith(suffix)))
    return "Webhook URLs must not target an internal hostname";

  const bare =
    hostname.startsWith("[") && hostname.endsWith("]") ? hostname.slice(1, -1) : hostname;

  if (bare.includes(":")) {
    if (bare.includes("%")) return "Webhook URLs must not include an IPv6 zone id";

    const problem = webhookAddressProblem(bare);

    // A URL parser only yields a syntactically valid IPv6 host here, but an
    // unparseable literal is still rejected rather than passed to the runtime.
    return problem;
  }

  if (IPV4.test(bare)) return webhookAddressProblem(bare);

  // A single-label hostname can only resolve on an internal search domain.
  if (!bare.includes(".")) return "Webhook URLs must use a fully-qualified hostname";

  return null;
};

export const isWebhookUrlAllowed = (url: string): boolean => webhookUrlProblem(url) === null;

export const WebhookEventTypeSchema = Schema.Literals([...WEBHOOK_EVENT_TYPES]);

export const WebhookDeliveryStatus = Schema.Literals(["succeeded", "failed"]);

export type WebhookDeliveryStatus = typeof WebhookDeliveryStatus.Type;

const NullableString = Schema.NullOr(Schema.String);

export const WebhookEndpointInfo = Schema.Struct({
  id: WebhookId.schema,
  url: Schema.String,
  description: Schema.optional(NullableString),
  /** Subscribed events. Empty means every event. */
  events: Schema.Array(WebhookEventTypeSchema),
  enabled: Schema.Boolean,
  /** Last four characters of the signing secret, for display only. */
  secretPrefix: Schema.optional(NullableString),
  lastDeliveryAt: Schema.optional(NullableString),
  lastDeliveryStatus: Schema.optional(Schema.NullOr(WebhookDeliveryStatus)),
  consecutiveFailures: Schema.Number,
  createdAt: Schema.String,
  updatedAt: Schema.String,
});

export type WebhookEndpointInfo = typeof WebhookEndpointInfo.Type;

export const WebhookEndpointsResponse = Schema.Struct({
  endpoints: Schema.Array(WebhookEndpointInfo),
});

export type WebhookEndpointsResponse = typeof WebhookEndpointsResponse.Type;

export const CreateWebhookEndpointRequest = Schema.Struct({
  url: Schema.String,
  description: Schema.optional(NullableString),
  events: Schema.Array(WebhookEventTypeSchema),
  enabled: Schema.optional(Schema.Boolean),
});

export type CreateWebhookEndpointRequest = typeof CreateWebhookEndpointRequest.Type;

export const PatchWebhookEndpointRequest = Schema.Struct({
  url: Schema.optional(Schema.String),
  description: Schema.optional(NullableString),
  events: Schema.optional(Schema.Array(WebhookEventTypeSchema)),
  enabled: Schema.optional(Schema.Boolean),
});

export type PatchWebhookEndpointRequest = typeof PatchWebhookEndpointRequest.Type;

/** The plaintext signing secret is only returned by create and rotate. */
export const CreateWebhookEndpointResponse = Schema.Struct({
  endpoint: WebhookEndpointInfo,
  secret: Schema.String,
});

export type CreateWebhookEndpointResponse = typeof CreateWebhookEndpointResponse.Type;

export const RotateWebhookSecretResponse = Schema.Struct({ secret: Schema.String });

export type RotateWebhookSecretResponse = typeof RotateWebhookSecretResponse.Type;

export const WebhookTestResponse = Schema.Struct({
  status: WebhookDeliveryStatus,
  responseStatus: Schema.optional(Schema.NullOr(Schema.Number)),
  error: Schema.optional(NullableString),
  durationMs: Schema.Number,
});

export type WebhookTestResponse = typeof WebhookTestResponse.Type;

/** A bounded, secret-free delivery record shown in support tooling/tests. */
const webhookDeliveryFields = {
  id: WebhookDeliveryId.schema,
  endpointId: WebhookId.schema,
  event: Schema.String,
  /** Event id sent as `X-Mattrax-Delivery`; shared by retries and replays. */
  eventId: Schema.optional(Schema.NullOr(WebhookEventId.schema)),
  status: WebhookDeliveryStatus,
  attempt: Schema.Number,
  responseStatus: Schema.optional(Schema.NullOr(Schema.Number)),
  error: Schema.optional(NullableString),
  createdAt: Schema.String,
} as const;

export const WebhookDeliveryInfo = Schema.Struct(webhookDeliveryFields);

export type WebhookDeliveryInfo = typeof WebhookDeliveryInfo.Type;

/**
 * A delivery with the signed payload it carried, returned only by the
 * single-delivery endpoint. The list omits it so a page stays small.
 */
export const WebhookDeliveryDetail = Schema.Struct({
  ...webhookDeliveryFields,
  payload: Schema.Json,
});

export type WebhookDeliveryDetail = typeof WebhookDeliveryDetail.Type;

export const WebhookDeliveriesResponse = Schema.Struct({
  deliveries: Schema.Array(WebhookDeliveryInfo),
  /** Keyset cursor for the next (older) page; null on the last page. */
  nextCursor: Schema.NullOr(Schema.String),
});

export type WebhookDeliveriesResponse = typeof WebhookDeliveriesResponse.Type;

/**
 * Delivery rows only exist for the retention window, so a replay can only
 * target a row that is still stored. The new row keeps the original
 * `X-Mattrax-Delivery` id because receivers dedupe on it.
 */
export const WebhookDeliveryReplayResponse = Schema.Struct({
  delivery: WebhookDeliveryInfo,
  replayedFrom: Schema.String,
});

export type WebhookDeliveryReplayResponse = typeof WebhookDeliveryReplayResponse.Type;
