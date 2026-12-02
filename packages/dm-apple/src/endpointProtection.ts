import { PlistValue, serializePlist } from "@mattrax/plist";
import { Effect } from "effect";

/**
 * Collector configuration delivered to a Mac.
 *
 * mattraxd falls back to the credentials of any installed Mattrax payload, but
 * a dedicated profile makes the cadence explicit and works for a fleet with no
 * scripts. The agent embeds a frozen catalogue, so this profile carries only
 * the server URL, device token and cadence.
 */
export const MATTRAX_ENDPOINT_PROTECTION_PAYLOAD_TYPE = "com.mattrax.endpoint-protection";

export const ENDPOINT_PROTECTION_PROFILE_IDENTIFIER = "com.mattrax.endpoint-protection";

export type EndpointProtectionProfileInput = {
  readonly serverUrl: string;
  readonly deviceToken: string;
  readonly intervalSeconds: number;
};

const encoder = new TextEncoder();

const digest = async (value: string): Promise<ArrayBuffer> =>
  crypto.subtle.digest("SHA-256", encoder.encode(value));

const stableUuid = async (value: string): Promise<string> => {
  const bytes = new Uint8Array(await digest(value));
  bytes[6] = (bytes[6]! & 0x0f) | 0x50;
  bytes[8] = (bytes[8]! & 0x3f) | 0x80;
  const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");

  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20, 32)}`;
};

export const endpointProtectionPayload = async (
  input: EndpointProtectionProfileInput,
): Promise<Record<string, PlistValue>> => ({
  PayloadType: MATTRAX_ENDPOINT_PROTECTION_PAYLOAD_TYPE,
  PayloadIdentifier: ENDPOINT_PROTECTION_PROFILE_IDENTIFIER,
  PayloadUUID: await stableUuid("mattrax:endpoint-protection"),
  PayloadDisplayName: "Mattrax endpoint protection",
  PayloadDescription: "Collector configuration for mattraxd endpoint-protection reporting.",
  PayloadVersion: 1,
  Enabled: true,
  IntervalSeconds: Math.max(60, Math.trunc(input.intervalSeconds)),
  ServerURL: input.serverUrl,
  DeviceToken: input.deviceToken,
});

/** Encode the .mobileconfig installed on the Mac. */
export const buildEndpointProtectionProfile = async (
  input: EndpointProtectionProfileInput,
): Promise<Uint8Array> => {
  const profile: PlistValue = {
    PayloadContent: [await endpointProtectionPayload(input)],
    PayloadDisplayName: "Mattrax endpoint protection",
    PayloadIdentifier: ENDPOINT_PROTECTION_PROFILE_IDENTIFIER,
    PayloadOrganization: "Mattrax",
    PayloadType: "Configuration",
    PayloadUUID: await stableUuid("mattrax:endpoint-protection-profile"),
    PayloadVersion: 1,
  };

  const plist = await Effect.runPromise(serializePlist(profile));

  return encoder.encode(plist);
};
