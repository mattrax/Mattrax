import { Option, Schema } from "effect";
import {
  boundedClientAddress,
  EDGE_VERIFIED_HEADER,
  EDGE_VERIFIED_VALUE,
  isValidClientAddress,
} from "@mattrax/cloud-services";
import { parseSubjectDn } from "@mattrax/dm-apple";
import { isTrustedPeerAddress } from "./trustedPeer.js";

/** Set only by the Node HTTP adapter from the connected socket, then removed here. */
export const NODE_PEER_ADDRESS_HEADER = "x-mattrax-peer-address";

const identityHeaderNames = [
  "x-device-identity-certificate",
  "x-device-identity-certificate-serial",
  "x-device-identity-certificate-sha256",
  "x-device-identity-certificate-der-base64",
] as const;

const TlsClientAuth = Schema.Struct({
  certVerified: Schema.optional(Schema.String),
  certRevoked: Schema.optional(Schema.Union([Schema.String, Schema.Boolean])),
  certSubjectDN: Schema.optional(Schema.String),
  certSerial: Schema.optional(Schema.String),
  certFingerprintSHA256: Schema.optional(Schema.String),
  certRFC9440: Schema.optional(Schema.String),
  certRFC9440TooLarge: Schema.optional(Schema.Boolean),
});

const RequestCfProperties = Schema.Struct({
  tlsClientAuth: Schema.optional(TlsClientAuth),
});

const decodeSubjectHeader = (value: string): string => {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
};

/** Cloudflare exposes the verified leaf as RFC 9440; Windows expects plain base64 DER. */
const derBase64FromRfc9440 = (value: string | undefined): string | undefined => {
  const prefix = ":base64-DER:";

  if (!value?.startsWith(prefix) || !value.endsWith(":")) return undefined;

  const encoded = value.slice(prefix.length, -1);

  return encoded.length > 0 ? encoded : undefined;
};

export type EdgeIdentityOptions = {
  readonly mode: "cloudfront";
};

export type DeviceIdentityOptions = {
  readonly trustIdentityHeaders: boolean;
  readonly trustedPeers: ReadonlySet<string>;
  readonly trustForwarded: boolean;
  /**
   * Opt in to the CloudFront adapter. The Node boundary verifies the origin
   * secret, removes caller-supplied identity and marks the request before it
   * reaches this runtime. Off when omitted, preserving the Worker and
   * self-hosted proxy paths exactly.
   */
  readonly edge?: EdgeIdentityOptions;
};

/**
 * In edge mode the Node boundary has already proved the origin secret and
 * translated CloudFront's verified fields. Remove every alternative
 * identity/address source so a later handler cannot fall back to a forged one.
 */
const stripEdgeInput = (headers: Headers): void => {
  const names = Array.from(headers.keys());

  for (const name of names)
    if (
      name.startsWith("cloudfront-") ||
      name.startsWith("x-forwarded-") ||
      name.startsWith("x-mattrax-") ||
      name === "cf-connecting-ip" ||
      name === "x-real-ip" ||
      name === "forwarded"
    )
      headers.delete(name);
};

/**
 * Device identity must come from a verified mTLS handshake, never directly from
 * a caller. Cloudflare exposes the certificate subject on `request.cf`; a
 * self-hosted proxy terminates mTLS itself and forwards verified fields,
 * including the leaf DER, only when its actual socket peer was explicitly
 * configured as trusted.
 */
export const deviceIdentityHeaders = (
  request: Request,
  { trustIdentityHeaders, trustedPeers, trustForwarded, edge }: DeviceIdentityOptions,
): Headers => {
  const headers = new Headers(request.headers);
  const peerAddress = headers.get(NODE_PEER_ADDRESS_HEADER)?.trim();
  const certificate = headers.get("x-device-identity-certificate")?.trim();
  const serial = headers.get("x-device-identity-certificate-serial")?.trim();
  const fingerprint = headers.get("x-device-identity-certificate-sha256")?.trim();
  const certificateDerBase64 = headers.get("x-device-identity-certificate-der-base64")?.trim();

  if (edge) {
    // The Node boundary read CloudFront's verified fields only after checking
    // the origin secret, then wrote this marker and the canonical headers. Any
    // request without the marker contributes nothing: a caller cannot reach
    // the boundary with it, and the boundary removes one that arrives.
    //
    // A Worker request carries CloudFront's `cf` object. It must never trust
    // this marker even if someone accidentally enables MATTRAX_EDGE there.
    const requestCf = (request as { cf?: unknown }).cf;
    const trusted =
      requestCf === undefined && headers.get(EDGE_VERIFIED_HEADER) === EDGE_VERIFIED_VALUE;
    const edgeCertificate = headers.get("x-device-identity-certificate")?.trim();
    const edgeSerial = headers.get("x-device-identity-certificate-serial")?.trim();
    const edgeFingerprint = headers.get("x-device-identity-certificate-sha256")?.trim();
    const edgeDer = headers.get("x-device-identity-certificate-der-base64")?.trim();
    const edgeAddress = headers.get("x-mattrax-client-address")?.trim();

    stripEdgeInput(headers);
    for (const name of identityHeaderNames) headers.delete(name);

    if (
      trusted &&
      edgeCertificate &&
      edgeSerial &&
      parseSubjectDn(edgeCertificate).some(
        (attribute) => attribute.type === "CN" && attribute.value.trim().length > 0,
      )
    ) {
      headers.set("x-device-identity-certificate", edgeCertificate);
      headers.set("x-device-identity-certificate-serial", edgeSerial);
      if (edgeFingerprint) headers.set("x-device-identity-certificate-sha256", edgeFingerprint);
      if (edgeDer) headers.set("x-device-identity-certificate-der-base64", edgeDer);
    }

    if (trusted && edgeAddress !== undefined && isValidClientAddress(edgeAddress))
      headers.set("x-mattrax-client-address", edgeAddress);

    return headers;
  }

  // Every value in this group is untrusted until the branch below rebuilds it.
  // In particular, never leave a caller's certificate behind when its serial or
  // common name is missing: the Windows backend can otherwise route by OU.
  headers.delete(NODE_PEER_ADDRESS_HEADER);
  headers.delete("x-mattrax-client-address");
  for (const name of identityHeaderNames) headers.delete(name);

  // The client address keeps the existing deployment-wide forwarded-header
  // policy. The internal peer header is separate and is never caller-controlled.
  // SAFETY: Workers requests expose the platform's `cf` object; Node requests do not.
  const requestCf = (request as { cf?: unknown }).cf;
  const cloudflare = requestCf !== undefined;
  const address = boundedClientAddress(request.headers, { trustForwarded, cloudflare });

  if (address) headers.set("x-mattrax-client-address", address);

  if (
    trustIdentityHeaders &&
    !cloudflare &&
    isTrustedPeerAddress(peerAddress, trustedPeers) &&
    certificate &&
    serial &&
    parseSubjectDn(decodeSubjectHeader(certificate)).some(
      (attribute) => attribute.type === "CN" && attribute.value.trim().length > 0,
    )
  ) {
    headers.set("x-device-identity-certificate", certificate);
    headers.set("x-device-identity-certificate-serial", serial);
    if (fingerprint) headers.set("x-device-identity-certificate-sha256", fingerprint);
    if (certificateDerBase64)
      headers.set("x-device-identity-certificate-der-base64", certificateDerBase64);

    return headers;
  }

  const cf = Option.getOrUndefined(Schema.decodeUnknownOption(RequestCfProperties)(requestCf));
  const tls = cf?.tlsClientAuth;

  if (tls?.certVerified === "SUCCESS" && tls.certRevoked !== "1" && tls.certRevoked !== true) {
    if (tls.certSubjectDN) headers.set("x-device-identity-certificate", tls.certSubjectDN);
    if (tls.certSerial) headers.set("x-device-identity-certificate-serial", tls.certSerial);
    if (tls.certFingerprintSHA256)
      headers.set("x-device-identity-certificate-sha256", tls.certFingerprintSHA256);
    if (!tls.certRFC9440TooLarge) {
      const certificateDerBase64 = derBase64FromRfc9440(tls.certRFC9440);

      if (certificateDerBase64)
        headers.set("x-device-identity-certificate-der-base64", certificateDerBase64);
    }
  }

  return headers;
};
